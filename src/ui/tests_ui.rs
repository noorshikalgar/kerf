//! Headless UI integration tests: real Kerf windows on gpui's test platform, driven with
//! real keystrokes through the app keymap, against real git repositories in temp dirs.

use super::app::{CommitRow, DiffState, Input, Kerf, ListRow, Pane, Which};
use super::view_list::Part;
use super::Launch;
use crate::diff::{Layout, Row};
use crate::git::work::{HEAD, WORK};
use crate::git::{DiffBody, RangeMode};
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use tempfile::TempDir;

/// Tests never touch the user's real state file.
fn isolate_state() {
    static DIR: OnceLock<TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| TempDir::new().unwrap());
    // SAFETY-free on edition 2021; set once, same value for every test.
    std::env::set_var("KERF_STATE_DIR", dir.path());
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn write(dir: &Path, path: &str, content: &str) {
    let p = dir.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

/// main:    A ── B (README edited)
/// feature: A ── C (lib.rs edited, new.rs added, util.rs deleted) ── D (docs/guide.md added)
fn fixture() -> TempDir {
    let t = TempDir::new().unwrap();
    let d = t.path();
    git(d, &["init", "-q", "-b", "main"]);
    write(d, "README.md", "# demo\n");
    write(d, "src/lib.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    write(d, "src/util.rs", "pub fn util() {}\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "A: init"]);
    git(d, &["checkout", "-qb", "feature"]);
    write(d, "src/lib.rs", "fn a() {}\nfn b2() {}\nfn c() {}\n");
    write(d, "src/new.rs", "pub fn new() {}\n");
    std::fs::remove_file(d.join("src/util.rs")).unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "C: rework lib"]);
    write(d, "docs/guide.md", "hello\n");
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "D: add guide"]);
    git(d, &["checkout", "-q", "main"]);
    write(d, "README.md", "# demo on main\n");
    git(d, &["commit", "-qam", "B: readme"]);
    git(d, &["checkout", "-q", "feature"]);
    t
}

fn boot(cx: &mut TestAppContext, launch: Launch) -> (Entity<Kerf>, &mut VisualTestContext) {
    isolate_state();
    cx.update(super::init);
    let (view, cx) = cx.add_window_view(|window, cx| Kerf::new(launch, window, cx));
    cx.run_until_parked();
    (view, cx)
}

fn open<'a>(cx: &'a mut TestAppContext, path: &Path) -> (Entity<Kerf>, &'a mut VisualTestContext) {
    boot(cx, Launch::Repo(path.to_path_buf()))
}

fn file_paths(k: &Kerf) -> Vec<String> {
    let Some(d) = k.range_data() else { return vec![] };
    k.rows
        .iter()
        .filter_map(|r| match r {
            ListRow::File { change, .. } => Some(d.changes[*change].path.clone()),
            _ => None,
        })
        .collect()
}

fn active_path(k: &Kerf) -> Option<String> {
    k.current_target().map(|t| t.change.path.clone())
}

fn ready(k: &Kerf) -> bool {
    matches!(k.diff, DiffState::Ready(_))
}

// ───────────────────────────── repository & range ─────────────────────────────

#[gpui::test]
fn opening_a_repo_picks_default_range_and_shows_first_file(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    view.update(cx, |k, _| {
        assert!(k.repo_path.is_some());
        assert_eq!(k.base.as_deref(), Some("main"));
        assert_eq!(k.compare.as_deref(), Some("feature"));
        // PR Merge View: README (changed only on main) is not part of the range.
        assert_eq!(file_paths(k), ["docs/guide.md", "src/lib.rs", "src/new.rs", "src/util.rs"]);
        let d = k.range_data().unwrap();
        assert_eq!((d.cmp.ahead.len(), d.cmp.behind.len()), (2, 1));
        assert!(ready(k), "first file's diff is loaded");
        assert_eq!(active_path(k).as_deref(), Some("docs/guide.md"));
    });
}

#[gpui::test]
fn not_a_repository_shows_an_error_and_the_start_page(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let (view, cx) = open(cx, dir.path());
    view.update(cx, |k, _| {
        assert!(k.repo_path.is_none());
        assert!(k.repo_error.as_deref().unwrap_or("").contains("Not a Git repository"));
    });
}

#[gpui::test]
fn compare_view_includes_base_side_changes(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("secondary-shift-m");
    view.update(cx, |k, _| {
        assert_eq!(k.mode, RangeMode::Compare);
        assert!(file_paths(k).contains(&"README.md".to_string()));
    });
    cx.simulate_keystrokes("secondary-shift-m");
    view.update(cx, |k, _| assert_eq!(k.mode, RangeMode::PrMerge));
}

#[gpui::test]
fn swap_flips_base_and_compare(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("secondary-shift-s");
    view.update(cx, |k, _| {
        assert_eq!((k.base.as_deref(), k.compare.as_deref()), (Some("feature"), Some("main")));
        let d = k.range_data().unwrap();
        assert_eq!((d.cmp.ahead.len(), d.cmp.behind.len()), (1, 2));
    });
}

#[gpui::test]
fn refresh_picks_up_new_commits(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    write(repo.path(), "src/extra.rs", "x\n");
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "E: extra"]);
    cx.simulate_keystrokes("secondary-r");
    view.update(cx, |k, _| {
        assert!(file_paths(k).contains(&"src/extra.rs".to_string()));
        assert_eq!(k.range_data().unwrap().cmp.ahead.len(), 3);
    });
}

// ───────────────────────────── navigation & diff views ─────────────────────────────

#[gpui::test]
fn arrow_keys_walk_files_and_the_diff_follows(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("."); // flat list: every row is a file
    cx.simulate_keystrokes("down");
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("src/lib.rs")));
    cx.simulate_keystrokes("j j");
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("src/util.rs")));
    cx.simulate_keystrokes("k");
    view.update(cx, |k, _| {
        assert_eq!(active_path(k).as_deref(), Some("src/new.rs"));
        let DiffState::Ready(l) = &k.diff else { panic!("diff not ready") };
        assert!(l.fd.lines.iter().all(|l| l.kind == crate::git::LineKind::Added));
    });
}

#[gpui::test]
fn split_and_whitespace_toggles(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes(". down"); // src/lib.rs: one changed line
    cx.simulate_keystrokes("s");
    view.update(cx, |k, _| {
        assert_eq!(k.layout, Layout::Split);
        let DiffState::Ready(l) = &k.diff else { panic!() };
        assert!(l.rows.rows.iter().any(|r| matches!(r, Row::Pair { .. })));
    });
    cx.simulate_keystrokes("s w");
    view.update(cx, |k, _| {
        assert_eq!(k.layout, Layout::Unified);
        assert!(k.ignore_ws);
        assert!(ready(k));
    });
}

#[gpui::test]
fn preview_tab_is_replaced_and_enter_pins_it(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes(". down down");
    view.update(cx, |k, _| assert_eq!(k.tabs.len(), 1, "preview tab reused"));
    cx.simulate_keystrokes("enter down");
    view.update(cx, |k, _| {
        assert_eq!(k.tabs.len(), 2, "pinned tab kept, new preview opened");
        assert!(k.tabs[0].pinned);
        assert_eq!(active_path(k).as_deref(), Some("src/util.rs"));
    });
    cx.simulate_keystrokes("secondary-shift-[");
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("src/new.rs")));
    cx.simulate_keystrokes("secondary-w");
    view.update(cx, |k, _| {
        assert_eq!(k.tabs.len(), 1);
        assert_eq!(active_path(k).as_deref(), Some("src/util.rs"));
    });
}

#[gpui::test]
fn filter_narrows_the_file_list(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("f");
    cx.simulate_input("new");
    view.update(cx, |k, _| assert_eq!(file_paths(k), ["src/new.rs"]));
    cx.simulate_keystrokes("escape escape");
    view.update(cx, |k, _| assert_eq!(file_paths(k).len(), 4));
}

// ───────────────────────────── commits ─────────────────────────────

fn subjects(k: &Kerf) -> Vec<String> {
    k.commit_rows
        .iter()
        .filter_map(|r| match r {
            CommitRow::Commit { group, idx } => k.commit(*group, *idx).map(|c| c.summary.clone()),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_commits_box_opens_a_commits_own_files_and_escape_goes_back(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    view.update(cx, |k, _| assert_eq!(subjects(k), ["C: rework lib", "D: add guide", "B: readme"]));
    cx.simulate_keystrokes("secondary-shift-c");
    view.update(cx, |k, _| assert_eq!(k.pane, Pane::Commits));
    view.update(cx, |k, cx| k.select_commit_row(1, cx));
    cx.run_until_parked();
    view.update(cx, |k, _| {
        let t = k.current_target().expect("commit file shown");
        assert_eq!(t.commit.as_ref().map(|c| c.summary.as_str()), Some("D: add guide"));
        assert_eq!(t.change.path, "docs/guide.md");
        assert_eq!(k.view_changes().unwrap().1.len(), 1, "the files box lists that commit's files");
    });
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| {
        assert!(k.view_commit.is_none());
        assert_eq!(file_paths(k).len(), 4);
        assert!(k.current_target().unwrap().commit.is_none());
    });
    cx.simulate_keystrokes("o");
    view.update(cx, |k, _| assert_eq!(subjects(k)[0], "D: add guide", "newest first"));
}

#[gpui::test]
fn a_commit_can_become_the_base(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    // Choose C and make it the base: range is now just D.
    view.update(cx, |k, cx| {
        k.pane = Pane::Commits;
        k.select_commit_row(0, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("b");
    view.update(cx, |k, _| {
        let base = k.base.clone().unwrap();
        assert_eq!(base.len(), 40, "base is a commit sha");
        assert_eq!(k.describe(&base).subject.as_deref(), Some("C: rework lib"));
        let d = k.range_data().unwrap();
        assert_eq!(d.cmp.ahead.len(), 1);
        assert_eq!(d.changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["docs/guide.md"]);
    });
}

// ───────────────────────────── reviewing ─────────────────────────────

#[gpui::test]
fn opening_a_file_does_not_mark_it_and_x_does(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("] ] ]");
    view.update(cx, |k, _| assert_eq!(k.progress(), (0, 4), "looking is not reviewing"));
    cx.simulate_keystrokes("[ [ [ x");
    view.update(cx, |k, _| {
        assert_eq!(k.progress(), (1, 4));
        assert!(k.is_read("docs/guide.md"));
        assert_eq!(active_path(k).as_deref(), Some("src/lib.rs"), "goes on to the next one");
    });
    cx.simulate_keystrokes("secondary-r");
    view.update(cx, |k, _| assert_eq!(k.progress(), (1, 4), "a refresh keeps the marks"));
    cx.simulate_keystrokes("u");
    view.update(cx, |k, _| assert_eq!(k.progress(), (0, 4)));
}

#[gpui::test]
fn a_reviewed_file_that_changes_asks_again(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("] x");
    view.update(cx, |k, _| assert!(k.is_read("src/lib.rs")));
    write(repo.path(), "src/lib.rs", "fn a() {}\nfn b2() {}\nfn c3() {}\n");
    git(repo.path(), &["commit", "-qam", "E: more lib"]);
    cx.simulate_keystrokes("secondary-r");
    view.update(cx, |k, cx| {
        assert!(!k.is_read("src/lib.rs"));
        assert!(k.read_before("src/lib.rs").is_some());
        k.open_path("src/lib.rs", cx);
    });
    cx.run_until_parked();
    let added = |k: &Kerf| k.loaded().unwrap().fd.additions();
    view.update(cx, |k, _| assert_eq!(added(k), 2));
    cx.simulate_keystrokes("v");
    view.update(cx, |k, _| assert_eq!(added(k), 1, "only what is new since it was read"));
}

#[gpui::test]
fn hidden_reviewed_files_leave_the_list_only(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("x shift-h");
    view.update(cx, |k, _| {
        assert_eq!(file_paths(k).len(), 3);
        assert_eq!(k.progress(), (1, 4));
    });
    cx.simulate_keystrokes("shift-h");
    view.update(cx, |k, _| assert_eq!(file_paths(k).len(), 4));
}

#[gpui::test]
fn n_goes_on_into_the_next_file(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    let mut seen = vec![view.update(cx, |k, _| active_path(k).unwrap())];
    for _ in 0..12 {
        cx.simulate_keystrokes("n");
        let p = view.update(cx, |k, _| active_path(k).unwrap());
        if seen.last() != Some(&p) {
            seen.push(p);
        }
    }
    assert_eq!(seen[..4], ["docs/guide.md", "src/lib.rs", "src/new.rs", "src/util.rs"]);
}

// ───────────────────────────── only what is needed on screen ─────────────────────────────

#[gpui::test]
fn focus_shows_only_the_code_and_escape_leaves_it(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    view.update(cx, |k, _| assert!(k.side_px > 0. && !k.focused));
    cx.simulate_keystrokes("shift-f");
    view.update(cx, |k, _| assert!(k.focused && k.side_px == 0.));
    // Reading and marking work the same without the lists.
    cx.simulate_keystrokes("x");
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("src/lib.rs")));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| assert!(!k.focused && k.side_px > 0.));
}

#[gpui::test]
fn every_part_can_be_switched_off_and_on(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    let parts = [
        Part::Side,
        Part::Files,
        Part::Commits,
        Part::Reviewed,
        Part::Message,
        Part::Map,
        Part::Numbers,
        Part::Keys,
        Part::Split,
        Part::Wrap,
        Part::Whitespace,
        Part::Tree,
    ];
    for p in parts {
        let was = view.update(cx, |k, _| k.part_on(p));
        view.update(cx, |k, cx| k.toggle_part(p, cx));
        cx.run_until_parked();
        view.update(cx, |k, _| assert_eq!(k.part_on(p), !was, "{p:?}"));
    }
    view.update(cx, |k, _| assert_eq!(k.side_px, 0.));
    for p in parts {
        let was = view.update(cx, |k, _| k.part_on(p));
        view.update(cx, |k, cx| k.toggle_part(p, cx));
        cx.run_until_parked();
        view.update(cx, |k, _| assert_eq!(k.part_on(p), !was, "{p:?}"));
    }
}

#[gpui::test]
fn the_view_list_switches_by_letter_and_by_arrow(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes(",");
    view.update(cx, |k, _| assert!(k.view_open));
    cx.simulate_keystrokes("s");
    view.update(cx, |k, _| assert!(k.view_open && k.layout == Layout::Split, "stays open to change more"));
    cx.simulate_keystrokes("down");
    let sel = view.update(cx, |k, _| k.view_sel);
    cx.simulate_keystrokes("up down enter escape");
    view.update(cx, |k, _| {
        assert!(!k.view_open);
        assert_eq!(k.view_sel, sel);
    });
}

#[gpui::test]
fn escape_closes_one_layer_at_a_time(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-f ,");
    view.update(cx, |k, _| assert!(k.view_open && k.focus_mode));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| assert!(!k.view_open && k.focus_mode));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| assert!(!k.focus_mode));
}

// ───────────────────────────── find and commands ─────────────────────────────

#[gpui::test]
fn find_looks_in_every_changed_file(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("/");
    cx.simulate_input("pub fn");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!(k.input, Input::Find);
        assert_eq!(k.find.hits.len(), 2, "one in new.rs, one in the deleted util.rs");
    });
    cx.simulate_keystrokes("enter");
    let first = view.update(cx, |k, _| active_path(k).unwrap());
    cx.simulate_keystrokes("enter");
    let second = view.update(cx, |k, _| active_path(k).unwrap());
    assert_ne!(first, second);
    cx.simulate_keystrokes("escape escape");
    view.update(cx, |k, _| assert!(!k.finding()));
}

#[gpui::test]
fn the_command_line_runs_commands_and_opens_files(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes(":");
    cx.simulate_input("util");
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("src/util.rs")));
    cx.simulate_keystrokes(":");
    cx.simulate_input("focus");
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| assert!(k.focus_mode && k.input == Input::None));
}

#[gpui::test]
fn the_start_page_comes_and_goes_without_losing_the_review(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("] q");
    view.update(cx, |k, _| assert!(k.start_visible()));
    cx.simulate_keystrokes("5"); // digits count the recents, so 5 is nothing
    view.update(cx, |k, _| assert!(k.start_visible()));
    cx.simulate_keystrokes("1");
    view.update(cx, |k, _| {
        assert!(!k.start_visible());
        assert_eq!(active_path(k).as_deref(), Some("src/lib.rs"));
    });
}

#[gpui::test]
fn picker_sets_compare_from_a_typed_query(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("secondary-2");
    cx.simulate_input("mai");
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| {
        assert!(k.picker.is_none());
        assert_eq!(k.compare.as_deref(), Some("main"));
        let d = k.range_data().unwrap();
        assert!(d.cmp.identical(), "main vs main");
    });
}

// ───────────────────────────── large files ─────────────────────────────

#[gpui::test]
fn large_file_is_gated_until_loaded(cx: &mut TestAppContext) {
    let repo = fixture();
    let big: String = (0..1_200_000).map(|i| format!("{i}\n")).collect(); // > 8 MB
    let big = big.repeat(3); // > 20 MB
    write(repo.path(), "big.txt", &big);
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "big"]);
    let (view, cx) = open(cx, repo.path());
    view.update(cx, |k, cx| {
        let ix = k.rows.iter().position(|r| matches!(r, ListRow::File { change, .. } if k.range_data().unwrap().changes[*change].path == "big.txt")).unwrap();
        k.select_row(ix, cx);
    });
    cx.run_until_parked();
    view.update(cx, |k, _| {
        let DiffState::Ready(l) = &k.diff else { panic!() };
        assert!(matches!(l.fd.body, DiffBody::TooLarge));
    });
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| {
        let DiffState::Ready(l) = &k.diff else { panic!() };
        assert!(matches!(l.fd.body, DiffBody::Text));
        assert!(l.fd.lines.len() > 3_000_000);
    });
}

// ───────────────────────────── plain diffs ─────────────────────────────

fn scratch_editors(
    view: &Entity<Kerf>,
    cx: &mut VisualTestContext,
) -> (Entity<super::editor::Editor>, Entity<super::editor::Editor>) {
    view.update_in(cx, |k, window, cx| {
        let sc = k.active_scratch().expect("scratch tab active");
        k.ensure_editors(&sc, window, cx);
        let p = k.editors.get(&sc.id).unwrap();
        (p.left.clone(), p.right.clone())
    })
}

#[gpui::test]
fn new_diff_is_live_and_enter_types_a_newline(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    cx.simulate_keystrokes("secondary-n");
    let (left, right) = scratch_editors(&view, cx);
    // Left editor has focus: type two lines, Enter must insert a newline (regression).
    cx.simulate_input("hello");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("world");
    left.update(cx, |e, _| assert_eq!(e.buffer.text(), "hello\nworld"));
    // Right side: same first line, different second → one change pair.
    right.update_in(cx, |e, window, _| e.focus(window));
    cx.simulate_input("hello");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("there");
    view.update(cx, |k, _| {
        let sc = k.active_scratch().unwrap();
        let a = k.editors[&sc.id].aligned.clone().unwrap();
        assert_eq!((a.additions, a.deletions), (1, 1));
        assert_eq!(a.rows(), 2);
    });
    // Undo on the right restores "hello" only; the diff updates live.
    cx.simulate_keystrokes("secondary-z");
    right.update(cx, |e, _| assert_ne!(e.buffer.text(), "hello\nthere"));
}

#[gpui::test]
fn empty_side_starts_at_the_top(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    cx.simulate_keystrokes("secondary-n");
    let (_left, _right) = scratch_editors(&view, cx);
    cx.simulate_input("a");
    cx.simulate_keystrokes("enter enter enter");
    view.update(cx, |k, _| {
        let sc = k.active_scratch().unwrap();
        let a = k.editors[&sc.id].aligned.clone().unwrap();
        assert_eq!(a.right[0].line, Some(0), "right's only line is on the first row");
    });
}

#[gpui::test]
fn two_files_open_as_an_editable_live_diff(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
    std::fs::write(&a, "one\ntwo\nthree\n").unwrap();
    std::fs::write(&b, "one\n2\nthree\n").unwrap();
    let (view, cx) = boot(cx, Launch::Files(a.clone(), b.clone()));
    let (left, _right) = scratch_editors(&view, cx);
    view.update(cx, |k, _| {
        let sc = k.active_scratch().unwrap();
        let al = k.editors[&sc.id].aligned.clone().unwrap();
        assert_eq!((al.additions, al.deletions), (1, 1));
        assert_eq!(k.tabs[0].target.change.path, "a.txt → b.txt");
    });
    // Editing is in memory only: the file on disk is untouched.
    left.update_in(cx, |e, window, _| e.focus(window));
    cx.simulate_keystrokes("secondary-shift-backspace");
    left.update(cx, |e, _| assert!(e.buffer.is_empty()));
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "one\ntwo\nthree\n");
}

#[gpui::test]
fn identical_plain_texts_are_reported_identical(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    cx.simulate_keystrokes("secondary-n");
    let (left, right) = scratch_editors(&view, cx);
    left.update(cx, |e, cx| e.set_text("same\ntext", cx));
    right.update(cx, |e, cx| e.set_text("same\ntext", cx));
    cx.run_until_parked();
    view.update(cx, |k, _| {
        let sc = k.active_scratch().unwrap();
        assert!(k.editors[&sc.id].aligned.clone().unwrap().identical());
    });
}

// ───────────────────────────── windows & modes ─────────────────────────────

#[gpui::test]
fn closing_the_repo_keeps_plain_diff_tabs(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("enter"); // pin the git tab
    cx.simulate_keystrokes("secondary-n");
    view.update(cx, |k, cx| {
        assert_eq!(k.tabs.len(), 2);
        k.close_repo(cx);
    });
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert!(k.repo_path.is_none());
        assert_eq!(k.tabs.len(), 1);
        assert!(k.tabs[0].target.scratch.is_some());
        assert!(k.base.is_none() && k.compare.is_none());
    });
}

#[gpui::test]
fn start_page_when_launched_empty(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    view.update(cx, |k, _| {
        assert!(k.repo_path.is_none());
        assert!(k.tabs.is_empty());
        assert!(matches!(k.diff, DiffState::Empty));
    });
}

#[gpui::test]
fn picker_opens_for_base_and_closes_with_escape(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("secondary-1");
    view.update(cx, |k, _| assert_eq!(k.picker.as_ref().map(|p| p.which), Some(Which::Base)));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| assert!(k.picker.is_none()));
}

#[gpui::test]
fn repo_switcher_filters_and_opens_by_keyboard(cx: &mut TestAppContext) {
    let (a, b) = (fixture(), fixture());
    let (view, cx) = open(cx, a.path());
    let b_path = super::state::clean_path(&b.path().canonicalize().unwrap());
    view.update(cx, |k, cx| {
        k.persisted.recents = vec![k.repo_path.clone().unwrap(), b_path.clone()];
        k.open_repo_menu(cx);
        // Preselects the first repo that isn't the current one.
        assert_eq!(k.repo_menu_items()[k.repo_sel], super::welcome::RepoItem::Recent(b_path.clone()));
    });
    let b_name = b_path.file_name().unwrap().to_string_lossy().to_string();
    cx.simulate_input(&b_name);
    view.update(cx, |k, _| {
        let recents =
            k.repo_menu_items().into_iter().filter(|i| matches!(i, super::welcome::RepoItem::Recent(_))).count();
        assert_eq!(recents, 1, "typing filters the list");
    });
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| {
        assert!(!k.repo_menu_open);
        assert_eq!(k.repo_path.as_deref(), Some(b_path.as_path()));
    });
    // Escape closes without changing anything.
    view.update(cx, |k, cx| k.open_repo_menu(cx));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| assert!(!k.repo_menu_open));
}

/// Wheel over a modal must not scroll the diff behind it.
#[gpui::test]
fn popups_block_scrolling_the_view_behind(cx: &mut TestAppContext) {
    let repo = fixture();
    let long: String = (0..600).map(|i| format!("line {i}\n")).collect();
    write(repo.path(), "long.txt", &long);
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "long"]);
    let (view, cx) = open(cx, repo.path());
    view.update(cx, |k, cx| {
        let ix = k
            .rows
            .iter()
            .position(|r| matches!(r, ListRow::File { change, .. } if k.range_data().unwrap().changes[*change].path == "long.txt"))
            .unwrap();
        k.select_row(ix, cx);
    });
    cx.run_until_parked();
    let offset = |view: &Entity<Kerf>, cx: &mut VisualTestContext| {
        view.update(cx, |k, _| f32::from(k.diff_scroll.0.borrow().base_handle.offset().y))
    };
    let wheel = |cx: &mut VisualTestContext| {
        let area = cx.update(|window, _| window.bounds().center());
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: area,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-400.))),
            ..Default::default()
        });
        cx.run_until_parked();
    };
    // Control: without a popup, the wheel scrolls the diff.
    let before = offset(&view, cx);
    wheel(cx);
    let scrolled = offset(&view, cx);
    assert!(scrolled < before, "diff scrolls normally ({before} -> {scrolled})");
    // With the shortcuts popup open, the same wheel must not move it.
    view.update(cx, |k, cx| {
        k.shortcuts_open = true;
        cx.notify();
    });
    cx.run_until_parked();
    wheel(cx);
    assert_eq!(offset(&view, cx), scrolled, "diff behind the popup must not scroll");
}

/// The sidebar highlights the file on screen — and nothing when no file is on screen.
#[gpui::test]
fn sidebar_selection_follows_the_open_file(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    let selected_file = |k: &Kerf| match k.selected.and_then(|i| k.rows.get(i)) {
        Some(ListRow::File { change, .. }) => Some(k.range_data().unwrap().changes[*change].path.clone()),
        _ => None,
    };
    view.update(cx, |k, _| assert_eq!(selected_file(k).as_deref(), Some("docs/guide.md")));
    // Closing the only tab: nothing on screen, nothing highlighted.
    cx.simulate_keystrokes("secondary-w");
    view.update(cx, |k, _| {
        assert!(k.tabs.is_empty());
        assert_eq!(selected_file(k), None);
    });
    // Open a file again, then a plain diff on top: the git file is no longer on screen.
    cx.simulate_keystrokes(". down");
    view.update(cx, |k, _| assert!(selected_file(k).is_some()));
    cx.simulate_keystrokes("enter secondary-n");
    view.update(cx, |k, _| assert_eq!(selected_file(k), None));
    // Going back to the review highlights its file again.
    cx.simulate_keystrokes("escape escape");
    view.update(cx, |k, _| assert_eq!(selected_file(k).as_deref(), active_path(k).as_deref()));
}

#[gpui::test]
fn switching_theme_applies_and_is_remembered(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    view.update(cx, |k, cx| k.set_theme(crate::theme::ThemeId::GruvboxLight, cx));
    view.update(cx, |k, _| {
        assert_eq!(crate::theme::current(), crate::theme::ThemeId::GruvboxLight);
        assert_eq!(k.persisted.theme.as_deref(), Some("gruvbox-light"));
        assert!(!k.view_open);
    });
    view.update(cx, |k, cx| k.set_theme(crate::theme::ThemeId::Amber, cx));
}

/// Two texts opened from the start page are on screen and take the typing at once.
#[gpui::test]
fn two_texts_from_the_start_page_take_the_typing(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("q");
    view.update(cx, |k, _| assert!(k.start_visible()));
    cx.simulate_keystrokes("t");
    view.update(cx, |k, _| assert!(!k.start_visible() && k.active_scratch().is_some()));
    cx.simulate_input("hold");
    let (left, _) = scratch_editors(&view, cx);
    left.update(cx, |e, _| assert_eq!(e.buffer.text(), "hold"));
    // Escape leaves the text first, then goes back to the review.
    cx.simulate_keystrokes("escape escape");
    view.update(cx, |k, _| assert!(k.active_scratch().is_none() && k.current_target().is_some()));
}

#[gpui::test]
fn folding_both_boxes_gives_the_room_to_the_code(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("1");
    view.update(cx, |k, _| assert!(!k.part_on(Part::Files) && k.side_px > 0.));
    cx.simulate_keystrokes("2 2");
    view.update(cx, |k, _| assert_eq!(k.side_px, 0.));
    // The number brings back its own box, the backslash both.
    cx.simulate_keystrokes("2");
    view.update(cx, |k, _| assert!(k.side_px > 0. && k.part_on(Part::Commits) && !k.part_on(Part::Files)));
    cx.simulate_keystrokes("2 \\");
    view.update(cx, |k, _| assert!(k.side_px > 0. && k.part_on(Part::Commits) && k.part_on(Part::Files)));
}

/// Windows sends the space bar without a character; it must still be typed.
#[gpui::test]
fn the_space_bar_types_in_every_field(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("/");
    cx.simulate_input("pub");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke { key: "space".into(), key_char: None, ..Default::default() },
        is_held: false,
    });
    cx.simulate_input("fn");
    view.update(cx, |k, _| assert_eq!(k.find.query, "pub fn"));
}

/// The same in the two texts.
#[gpui::test]
fn the_space_bar_types_in_a_text(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("t");
    cx.simulate_input("two");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke { key: "space".into(), key_char: None, ..Default::default() },
        is_held: false,
    });
    cx.simulate_input("words");
    let (left, _) = scratch_editors(&view, cx);
    left.update(cx, |e, _| assert_eq!(e.buffer.text(), "two words"));
}

/// gpui picks text colours before it knows what is hovered. A hover that fills the background and
/// counts on a new text colour makes the text vanish, so no hover may set one.
#[test]
fn no_hover_changes_the_text_colour() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        let code = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        for part in code.split("hover(").skip(1) {
            let style = part.split_once(")\n").map_or(part, |(a, _)| a);
            let is_style = style.starts_with('|') || style.starts_with("move |");
            assert!(!(is_style && style.contains("text_color")), "{}: {style}", path.display());
        }
    }
}

/// Recents first, then the four buttons; arrows walk both, and nothing falls off either end.
#[gpui::test]
fn arrows_walk_the_start_page(cx: &mut TestAppContext) {
    use super::welcome::StartItem;
    let (view, cx) = boot(cx, Launch::Empty);
    let at = |view: &Entity<Kerf>, cx: &mut VisualTestContext| {
        view.update(cx, |k, _| k.start_items().get(k.start_sel).cloned())
    };
    view.update(cx, |k, _| k.persisted.recents.clear());
    assert_eq!(at(&view, cx), Some(StartItem::Open));
    cx.simulate_keystrokes("right right");
    assert_eq!(at(&view, cx), Some(StartItem::Files));
    cx.simulate_keystrokes("right right left left left left");
    assert_eq!(at(&view, cx), Some(StartItem::Open));

    let (a, b) = (std::path::PathBuf::from("a"), std::path::PathBuf::from("b"));
    view.update(cx, |k, _| k.persisted.recents = vec![a.clone(), b.clone()]);
    assert_eq!(at(&view, cx), Some(StartItem::Repo(a)));
    cx.simulate_keystrokes("down down right");
    assert_eq!(at(&view, cx), Some(StartItem::Texts));
    cx.simulate_keystrokes("up");
    assert_eq!(at(&view, cx), Some(StartItem::Repo(b)));
}

// ───────────────────────────── two files, and "go on" ─────────────────────────────

/// `old.txt` and `new.txt` with three changes between them.
fn two_files() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let root = super::state::clean_path(&dir.path().canonicalize().unwrap());
    write(&root, "old.txt", "a\nb\nc\nd\ne\n");
    write(&root, "new.txt", "A\nb\nC\nd\nE\n");
    let (a, b) = (root.join("old.txt"), root.join("new.txt"));
    (dir, a, b)
}

#[gpui::test]
fn a_compare_has_its_own_keys_and_leaves_the_review_alone(cx: &mut TestAppContext) {
    let repo = fixture();
    let (_dir, a, b) = two_files();
    let (view, cx) = open(cx, repo.path());
    let file = view.update(cx, |k, _| active_path(k));
    let (base, compare) = view.update(cx, |k, _| (k.base.clone(), k.compare.clone()));
    view.update(cx, |k, cx| k.open_files_diff(a.clone(), b.clone(), cx));
    cx.run_until_parked();
    let id = view.update(cx, |k, _| {
        assert!(k.in_compare() && !k.typing, "two files start with the keys, not with typing");
        let id = k.active_scratch_id().unwrap();
        assert_eq!(k.compare_names(id), [Some("old.txt".into()), Some("new.txt".into())]);
        assert_eq!(k.editors[&id].facts.changes.len(), 3);
        id
    });
    cx.simulate_keystrokes("n n");
    view.update(cx, |k, _| assert_eq!(k.editors[&id].at, Some(1)));
    // Keys of the review do nothing here, or act on the two files.
    cx.simulate_keystrokes("x shift-x m f o . shift-f shift-s");
    view.update(cx, |k, _| {
        assert_eq!((k.base.clone(), k.compare.clone()), (base, compare), "the branches are not swapped");
        assert_eq!(k.compare_names(id)[0].as_deref(), Some("new.txt"), "the files are");
        assert!(k.in_compare() && !k.focus_mode && k.input == Input::None);
    });
    // Back to the same file of the review; the compare is still open.
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, _| {
        assert_eq!(active_path(k), file);
        assert!(k.tabs.iter().any(|t| t.target.scratch.is_some()));
    });
}

#[gpui::test]
fn typing_is_a_mode_of_its_own(cx: &mut TestAppContext) {
    let (_dir, a, b) = two_files();
    let (view, cx) = boot(cx, Launch::Files(a, b));
    let (_, right) = scratch_editors(&view, cx);
    cx.simulate_keystrokes("2");
    view.update(cx, |k, _| assert!(k.typing));
    cx.simulate_input("n");
    right.update(cx, |e, _| assert!(e.buffer.text().starts_with('n')));
    cx.simulate_keystrokes("escape n");
    view.update(cx, |k, _| {
        let p = &k.editors[&k.active_scratch_id().unwrap()];
        assert!(!k.typing && p.at == Some(0) && p.facts.edited == [false, true]);
    });
    // The start page over it takes the keyboard away from the text.
    cx.simulate_keystrokes("2");
    view.update(cx, |k, cx| k.toggle_start(cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("q");
    view.update(cx, |k, _| assert!(!k.start_visible() && !k.typing));
}

#[gpui::test]
fn reading_the_files_again_can_be_undone(cx: &mut TestAppContext) {
    let (_dir, a, b) = two_files();
    let (view, cx) = boot(cx, Launch::Files(a.clone(), b));
    let (left, _) = scratch_editors(&view, cx);
    std::fs::write(&a, "from disk\n").unwrap();
    cx.simulate_keystrokes("1");
    cx.simulate_input("mine ");
    cx.simulate_keystrokes("escape r");
    left.update(cx, |e, _| assert_eq!(e.buffer.text(), "from disk\n"));
    view.update(cx, |k, _| assert_eq!(k.editors[&k.active_scratch_id().unwrap()].facts.edited, [false, false]));
    cx.simulate_keystrokes("1 secondary-z");
    left.update(cx, |e, _| assert!(e.buffer.text().starts_with("mine a")));
}

#[gpui::test]
fn the_start_page_lists_everything_latest_first(cx: &mut TestAppContext) {
    use super::welcome::StartItem;
    let repo = fixture();
    let (_dir, a, b) = two_files();
    let (view, cx) = open(cx, repo.path());
    let root = view.update(cx, |k, _| k.repo_path.clone().unwrap());
    view.update(cx, |k, cx| k.open_files_diff(a.clone(), b.clone(), cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("t");
    cx.simulate_input("secret");
    let text = view.update(cx, |k, _| k.active_scratch_id().unwrap());
    let list = |k: &Kerf| k.start_items()[..k.start_len()].to_vec();
    let all = vec![StartItem::Text(text), StartItem::Pair(a.clone(), b.clone()), StartItem::Repo(root)];
    view.update(cx, |k, _| assert_eq!(list(k), all));
    // Nothing typed is ever saved, only where the files are.
    let saved = view.update(cx, |k, _| serde_json::to_string(&k.persisted).unwrap());
    assert!(saved.contains("old.txt") && !saved.contains("secret"));

    // Closing the tab does not lose the text; its number brings it back.
    cx.simulate_keystrokes("secondary-w");
    view.update(cx, |k, _| assert!(k.in_compare(), "on to the other compare"));
    cx.simulate_keystrokes("q");
    let at = view.update(cx, |k, _| list(k).iter().position(|i| *i == StartItem::Text(text)).unwrap());
    cx.simulate_keystrokes(&(at + 1).to_string());
    view.update(cx, |k, _| assert_eq!(k.active_scratch_id(), Some(text)));

    // Thrown away by the cross, and back with u.
    cx.simulate_keystrokes("q");
    view.update(cx, |k, cx| k.drop_text(text, cx));
    view.update(cx, |k, _| assert!(!list(k).contains(&StartItem::Text(text))));
    cx.simulate_keystrokes("u");
    view.update(cx, |k, _| assert!(list(k).contains(&StartItem::Text(text))));
}

#[gpui::test]
fn two_files_come_back_after_a_restart(cx: &mut TestAppContext) {
    let (_dir, a, b) = two_files();
    let (view, cx) = boot(cx, Launch::Empty);
    view.update(cx, |k, _| k.persisted.push_pair(a.clone(), b.clone(), Some(3)));
    cx.simulate_keystrokes("1");
    view.update(cx, |k, _| {
        let id = k.active_scratch_id().expect("open");
        assert_eq!(k.compare_files(id), Some((a.clone(), b.clone())));
    });
    // Closing it leads to the start page, which still lists it.
    cx.simulate_keystrokes("secondary-w");
    view.update(cx, |k, _| assert!(k.start_visible() && k.start_len() == 1 && k.editors.is_empty()));
    // A file that is gone is said, not opened half.
    std::fs::remove_file(&b).unwrap();
    cx.simulate_keystrokes("1");
    view.update(cx, |k, _| assert!(k.start_visible() && k.flash.is_some()));
}

#[gpui::test]
fn opening_another_repository_keeps_the_compares(cx: &mut TestAppContext) {
    let (one, two) = (fixture(), fixture());
    let (view, cx) = open(cx, one.path());
    cx.simulate_keystrokes("t");
    view.update(cx, |k, _| assert!(k.typing, "a new compare is typed into at once, and says so"));
    cx.simulate_input("mine");
    let id = view.update(cx, |k, _| k.active_scratch_id().unwrap());
    let path = two.path().to_path_buf();
    view.update(cx, |k, cx| k.open_repo(path, cx));
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert!(!k.in_compare() && k.current_target().is_some(), "the new repository is on screen");
        assert!(k.editors.contains_key(&id) && !k.typing);
    });
    cx.simulate_keystrokes("j");
    view.update(cx, |k, _| assert!(k.selected.is_some(), "the keys work again"));
}

#[gpui::test]
fn dropped_files_go_where_they_belong(cx: &mut TestAppContext) {
    use super::app::Side;
    let (_dir, a, b) = two_files();
    let (view, cx) = boot(cx, Launch::Empty);
    // One file starts a compare, the next fills its empty side.
    view.update(cx, |k, cx| k.dropped_files(std::slice::from_ref(&a), None, cx));
    cx.run_until_parked();
    view.update(cx, |k, cx| k.dropped_files(std::slice::from_ref(&b), None, cx));
    cx.run_until_parked();
    let id = view.update(cx, |k, _| k.active_scratch_id().unwrap());
    view.update(cx, |k, _| assert_eq!(k.compare_files(id), Some((a.clone(), b.clone()))));
    // Over a side it replaces that side.
    view.update(cx, |k, cx| k.dropped_files(std::slice::from_ref(&b), Some(Side::Left), cx));
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(k.compare_files(id), Some((b.clone(), b.clone()))));
}

// ───────────────────────────── a developer's day with two texts ─────────────────────────────

fn copied(cx: &mut VisualTestContext, text: &str) {
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.into()));
}

/// The compare on screen.
fn pair(k: &Kerf) -> &super::scratch::EditorPair {
    &k.editors[&k.active_scratch_id().expect("a compare is open")]
}

fn both_texts(view: &Entity<Kerf>, cx: &mut VisualTestContext) -> (String, String) {
    view.update(cx, |k, cx| {
        let p = pair(k);
        (p.left.read(cx).buffer.text(), p.right.read(cx).buffer.text())
    })
}

/// 90 lines with changes in line 32 and far to the right in line 71.
fn long_files() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let root = super::state::clean_path(&dir.path().canonicalize().unwrap());
    let text = |new: bool| -> String {
        let line = |i: usize| match i {
            31 => format!("retries: {}\n", if new { 5 } else { 3 }),
            70 => format!("query: {} limit {}\n", "column, ".repeat(60), if new { 500 } else { 50 }),
            _ => format!("key_{i}: {}\n", i * 3),
        };
        (0..90).map(line).collect()
    };
    write(&root, "old.yml", &text(false));
    write(&root, "new.yml", &text(true));
    let (a, b) = (root.join("old.yml"), root.join("new.yml"));
    (dir, a, b)
}

#[gpui::test]
fn two_pastes_fill_two_sides(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    // From the start page, without a click in between.
    copied(cx, "one\ntwo");
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(both_texts(&view, cx), ("one\ntwo".into(), String::new()));
    copied(cx, "one\n2");
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(both_texts(&view, cx), ("one\ntwo".into(), "one\n2".into()));
    cx.simulate_keystrokes("n");
    view.update(cx, |k, _| assert!(!k.typing && pair(k).at == Some(0), "the keys work at once"));
    // A third one never overwrites: it starts its own compare.
    let first = view.update(cx, |k, _| k.active_scratch_id().unwrap());
    copied(cx, "third");
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(both_texts(&view, cx), ("third".into(), String::new()));
    view.update(cx, |k, _| assert!(k.tabs.len() == 2 && k.active_scratch_id() != Some(first)));
    // Over the start page it does not land in a compare that is not on screen.
    cx.simulate_keystrokes("q");
    copied(cx, "fourth");
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(both_texts(&view, cx), ("fourth".into(), String::new()));
}

#[gpui::test]
fn two_pastes_while_typing_fill_two_sides(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    cx.simulate_keystrokes("t");
    copied(cx, "one");
    cx.simulate_keystrokes("secondary-v");
    view.update(cx, |k, _| assert!(k.typing, "on to the other side"));
    copied(cx, "two");
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(both_texts(&view, cx), ("one".into(), "two".into()));
    view.update(cx, |k, _| assert!(!k.typing));
    // Into a text that is there, a paste goes where the caret is.
    cx.simulate_keystrokes("1 end secondary-v");
    assert_eq!(both_texts(&view, cx), ("onetwo".into(), "two".into()));
    view.update(cx, |k, _| assert!(k.typing));
}

#[gpui::test]
fn nothing_copied_is_said(cx: &mut TestAppContext) {
    let (view, cx) = boot(cx, Launch::Empty);
    copied(cx, "");
    cx.simulate_keystrokes("secondary-v");
    view.update(cx, |k, _| assert!(k.start_visible() && k.flash.is_some()));
}

#[gpui::test]
fn files_that_only_look_the_same_say_so(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let at = |n: &str| dir.path().join(n);
    std::fs::write(at("lf"), "a\nb\n").unwrap();
    std::fs::write(at("crlf"), "a\r\nb\r\n").unwrap();
    std::fs::write(at("space"), "a\nb  \n").unwrap();
    let wide: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\nb\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
    std::fs::write(at("wide"), wide).unwrap();
    std::fs::write(at("png"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
    let (view, cx) = boot(cx, Launch::Empty);
    let mut open = |b: &str| {
        view.update(cx, |k, cx| k.open_files_diff(at("lf"), at(b), cx));
        cx.run_until_parked();
        view.update(cx, |k, _| {
            let (p, saved) = (pair(k), k.persisted.pairs[0].changes);
            (p.facts.same, p.facts.note.clone(), p.any_not_text(), saved)
        })
    };
    assert_eq!(open("lf"), ("no difference", None, false, Some(0)));
    let (same, note, _, saved) = open("crlf");
    assert_eq!((same, saved), ("same text, other line ends", None));
    assert!(note.unwrap().contains("CRLF"));
    assert_eq!(open("wide").0, "same text, stored in another way");
    let (.., not_text, saved) = open("png");
    assert!(not_text && saved.is_none(), "a picture is not a text without changes");
    // Typing into a picture makes no sense, and is said.
    cx.simulate_keystrokes("2");
    view.update(cx, |k, _| assert!(!k.typing && k.flash.is_some()));
    // White space that is switched off is not "no difference" either.
    view.update(cx, |k, cx| k.open_files_diff(at("lf"), at("space"), cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("w");
    view.update(cx, |k, _| assert_eq!(pair(k).facts.same, "only white space differs"));
}

#[gpui::test]
fn a_missing_file_leaves_its_side_free(cx: &mut TestAppContext) {
    let (_dir, a, b) = two_files();
    let wrong = b.with_file_name("nwe.txt");
    let (view, cx) = boot(cx, super::launch(&[a, wrong]));
    view.update(cx, |k, _| {
        let p = pair(k);
        assert_eq!(p.facts.empty, [false, true]);
        assert_eq!(
            p.missing.as_ref().and_then(|m| m.near.clone()).map(|n| n.file_name().unwrap().to_owned()),
            b.file_name().map(|n| n.to_owned())
        );
    });
    copied(cx, "a\nb");
    cx.simulate_keystrokes("secondary-v");
    view.update(cx, |k, _| assert!(pair(k).missing.is_none() && pair(k).both()));
}

#[gpui::test]
fn only_changes_are_shown_and_the_bars_follow(cx: &mut TestAppContext) {
    let (_dir, a, b) = long_files();
    let (view, cx) = boot(cx, Launch::Files(a, b));
    let rows = |view: &Entity<Kerf>, cx: &mut VisualTestContext| view.update(cx, |k, _| k.live_scroll().unwrap().1);
    let folded = rows(&view, cx);
    assert!(folded < 35, "90 lines with two changes are short: {folded}");
    view.update(cx, |k, _| {
        let (p, live) = (pair(k), pair(k).live.clone().unwrap());
        assert!(live.cols.is_some(), "long lines are wrapped");
        assert!(live.start(70) < live.rows.len() && !live.is_folded(70) && live.is_folded(50));
        assert_eq!(p.facts.changes, vec![31..32, 70..71]);
    });
    // A click on a fold opens that one only.
    let right = view.update(cx, |k, _| pair(k).right.clone());
    right.update(cx, |_, cx| cx.emit(super::editor::EditorEvent::Unfold(50)));
    cx.run_until_parked();
    let opened = rows(&view, cx);
    assert!(opened > folded + 20);
    // It stays open while a line above is typed in.
    cx.simulate_keystrokes("n 2");
    cx.simulate_input("more ");
    assert_eq!(rows(&view, cx), opened);
    cx.simulate_keystrokes("escape e");
    assert!(rows(&view, cx) >= 90);
    cx.simulate_keystrokes("e z");
    view.update(cx, |k, _| {
        assert!(pair(k).live.as_ref().unwrap().cols.is_none());
        assert!(!k.wrap, "the review keeps its own setting");
    });
}

/// The words that changed come on screen, also far inside a long line.
#[gpui::test]
fn n_brings_the_changed_words_into_view(cx: &mut TestAppContext) {
    let (_dir, a, b) = long_files();
    let (view, cx) = boot(cx, Launch::Files(a, b));
    cx.simulate_keystrokes("z n n");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!(pair(k).at, Some(1));
        let x = pair(k).scroll.0.borrow().base_handle.offset().x;
        assert!(x < gpui::px(-1000.), "it moved sideways: {x:?}");
    });
}

#[gpui::test]
fn arrows_walk_through_wrapped_and_folded_text(cx: &mut TestAppContext) {
    let (_dir, a, b) = long_files();
    let (view, cx) = boot(cx, Launch::Files(a, b));
    let caret = |view: &Entity<Kerf>, cx: &mut VisualTestContext| {
        view.update(cx, |k, cx| pair(k).right.read(cx).buffer.caret())
    };
    cx.simulate_keystrokes("n n 2");
    assert_eq!(caret(&view, cx).row, 70, "typing starts at the change stood on");
    let at = caret(&view, cx).col;
    assert!(at > 400, "at the changed words, not at the start of the long line: {at}");
    cx.simulate_keystrokes("up");
    let c = caret(&view, cx);
    assert!(c.row == 70 && c.col > 20 && c.col < at, "one row on screen, not one line: {c:?}");
    cx.simulate_keystrokes("home up");
    assert_eq!(caret(&view, cx).row, 69);
    // Into the fold above: it opens, the caret is never out of sight.
    cx.simulate_keystrokes("up up up up");
    view.update(cx, |k, cx| {
        let p = pair(k);
        assert_eq!(p.right.read(cx).buffer.caret().row, 65);
        assert!(!p.live.as_ref().unwrap().is_folded(65));
    });
}

#[gpui::test]
fn find_looks_in_both_sides_and_opens_folds(cx: &mut TestAppContext) {
    let (_dir, a, b) = long_files();
    let (view, cx) = boot(cx, Launch::Files(a, b));
    cx.simulate_keystrokes("/");
    cx.simulate_input("key_50");
    view.update(cx, |k, _| {
        assert_eq!(k.found(), 1, "an equal line counts once");
        assert!(!pair(k).live.as_ref().unwrap().is_folded(50));
    });
    // "k", "ke", … were found in other folds on the way: those are closed again.
    view.update(cx, |k, _| assert!(pair(k).live.as_ref().unwrap().is_folded(5)));
    for _ in 0..6 {
        cx.simulate_keystrokes("backspace");
    }
    cx.simulate_input("retries");
    view.update(cx, |k, _| assert_eq!(k.found(), 2, "a changed line has two sides"));
    cx.simulate_keystrokes("enter");
    view.update(cx, |k, _| assert_eq!(k.find.at, 1));
    cx.simulate_keystrokes("escape");
    view.update(cx, |k, cx| {
        assert!(!k.finding() && k.in_compare() && pair(k).left.read(cx).find.is_none());
    });
    // Also out of a text that is typed in, and it ends when another compare opens.
    cx.simulate_keystrokes("1 secondary-f");
    cx.simulate_input("key");
    view.update(cx, |k, _| assert!(!k.typing && k.found() > 80));
    view.update(cx, |k, cx| k.new_scratch(cx));
    cx.run_until_parked();
    view.update(cx, |k, _| assert!(!k.finding()));
}

/// Choosing other files in an open compare is still the same compare.
#[gpui::test]
fn other_files_in_a_compare_keep_one_line_on_the_start_page(cx: &mut TestAppContext) {
    let dir = TempDir::new().unwrap();
    let at = |n: &str| dir.path().join(n);
    for n in ["env", "example", "docker", "git"] {
        std::fs::write(at(n), format!("{n}\n")).unwrap();
    }
    let (view, cx) = boot(cx, Launch::Empty);
    let names = |view: &Entity<Kerf>, cx: &mut VisualTestContext| -> Vec<String> {
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().to_string();
        view.update(cx, |k, _| k.persisted.pairs.iter().map(|p| name(&p.left) + ">" + &name(&p.right)).collect())
    };
    let load = |view: &Entity<Kerf>, cx: &mut VisualTestContext, side: super::app::Side, n: &str| {
        view.update(cx, |k, cx| {
            let id = k.active_scratch_id().unwrap();
            k.load_side(id, side, super::scratch::read_side(&at(n)).unwrap(), cx)
        });
        cx.run_until_parked();
    };
    use super::app::Side::{Left, Right};
    view.update(cx, |k, cx| k.open_files_diff(at("env"), at("example"), cx));
    cx.run_until_parked();
    load(&view, cx, Left, "docker");
    load(&view, cx, Right, "git");
    assert_eq!(names(&view, cx), ["docker>git"]);
    cx.simulate_keystrokes("shift-s");
    assert_eq!(names(&view, cx), ["git>docker"]);
    // Opened from the list again and changed: the one that was there stays.
    cx.simulate_keystrokes("secondary-w");
    view.update(cx, |k, cx| k.open_files_diff(at("git"), at("docker"), cx));
    cx.run_until_parked();
    load(&view, cx, Left, "env");
    load(&view, cx, Left, "example");
    assert_eq!(names(&view, cx), ["example>docker", "git>docker"]);
}

/// The wheel over a file that fits moves nothing, and nothing on screen says it did.
#[gpui::test]
fn the_wheel_changes_nothing_when_the_file_fits(cx: &mut TestAppContext) {
    let t = fixture();
    let (view, cx) = open(cx, t.path());
    cx.simulate_keystrokes("n");
    let chg = view.update(cx, |k, _| k.chg);
    assert!(chg.is_some());
    for _ in 0..3 {
        let at = cx.update(|window, _| window.bounds().center());
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: at,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-90.))),
            ..Default::default()
        });
        view.update(cx, |k, _| assert_eq!((k.top_visual(), k.chg), (0, chg)));
    }
}

/// A merge that brings one commit holds the same change as that commit.
#[gpui::test]
fn a_merge_and_its_commit_are_not_mixed_up(cx: &mut TestAppContext) {
    let t = fixture();
    let d = t.path();
    git(d, &["checkout", "-qb", "fix"]);
    write(d, "docs/guide.md", "hello there\n");
    git(d, &["commit", "-qam", "E: the fix"]);
    git(d, &["checkout", "-q", "feature"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "F: merge the fix", "fix"]);
    let (view, cx) = open(cx, d);
    let seen = |view: &Entity<Kerf>, cx: &mut VisualTestContext, start: &str| {
        view.update(cx, |k, cx| {
            let row = (0..k.commit_rows.len())
                .find(|&i| match k.commit_rows[i] {
                    CommitRow::Commit { group, idx } => k.commit(group, idx).unwrap().summary.starts_with(start),
                    _ => false,
                })
                .unwrap();
            k.select_commit_row(row, cx);
        });
        cx.run_until_parked();
        view.update(cx, |k, _| {
            let shown = k.current_target().unwrap().commit.as_ref().unwrap().summary.clone();
            assert_eq!(k.view_commit.as_ref().unwrap().info.summary, shown);
            shown
        })
    };
    assert_eq!(seen(&view, cx, "E:"), "E: the fix");
    assert_eq!(seen(&view, cx, "F:"), "F: merge the fix");
}

#[gpui::test]
fn a_big_commit_message_can_be_read_to_its_end(cx: &mut TestAppContext) {
    let t = fixture();
    let d = t.path();
    write(d, "docs/guide.md", "more\n");
    let body: String = (0..80).map(|i| format!("- point {i}\n")).collect();
    git(d, &["commit", "-qam", &format!("G: big\n\n{body}")]);
    let (view, cx) = open(cx, d);
    view.update(cx, |k, cx| {
        let row = (0..k.commit_rows.len())
            .find(|&i| match k.commit_rows[i] {
                CommitRow::Commit { group, idx } => k.commit(group, idx).unwrap().summary == "G: big",
                _ => false,
            })
            .unwrap();
        k.select_commit_row(row, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("i");
    cx.run_until_parked();
    let lines = |view: &Entity<Kerf>, cx: &mut VisualTestContext| view.update(cx, |k, _| k.message.lines());
    let (rows, below) = lines(&view, cx);
    assert_eq!(rows + below, 80);
    assert!(rows >= 4);
    for _ in 0..80 / (rows - 1) + 1 {
        if lines(&view, cx).1 > 0 {
            cx.simulate_keystrokes("shift-i");
        }
    }
    assert_eq!(lines(&view, cx).1, 0, "the end is reached");
    cx.simulate_keystrokes("shift-i");
    assert_eq!(lines(&view, cx), (rows, below), "and the first line again");
}

// ───────────────────────────── not committed ─────────────────────────────

/// Lets Kerf look at the repository once more.
fn look(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(super::work::PULSE);
    cx.run_until_parked();
}

fn say(k: &Kerf) -> String {
    k.flash.as_ref().map(|f| f.0.to_string()).unwrap_or_default()
}

#[gpui::test]
fn u_shows_what_is_not_committed_and_goes_back_to_the_same_file(cx: &mut TestAppContext) {
    let repo = fixture();
    write(repo.path(), "src/lib.rs", "fn a() {}\nfn b3() {}\nfn c() {}\n");
    write(repo.path(), "todo.txt", "x\n");
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("] ]");
    let was = view.update(cx, |k, _| active_path(k));
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!(file_paths(k), ["src/lib.rs", "todo.txt"]);
        assert_eq!(k.display_ref(k.base.as_ref().unwrap()), "last commit");
        assert_eq!(k.display_ref(k.compare.as_ref().unwrap()), "not committed");
        assert_eq!(k.range_data().unwrap().cmp.ahead.len(), 2, "the commits of the branch stay in their box");
        assert!(ready(k));
    });
    cx.simulate_keystrokes("shift-s");
    view.update(cx, |k, _| assert!(k.on_work(), "a folder is always the new side"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!(k.compare.as_deref(), Some("feature"));
        assert_eq!(active_path(k), was, "back on the file that was open");
    });
}

#[gpui::test]
fn a_saved_file_shows_up_by_itself_and_the_place_stays(cx: &mut TestAppContext) {
    let repo = fixture();
    let long = |from: usize| (from..from + 400).map(|i| format!("line {i}\n")).collect::<String>();
    write(repo.path(), "long.txt", &long(0));
    write(repo.path(), "a.txt", "one\n");
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    // Read a.txt, then stand in the middle of long.txt.
    cx.simulate_keystrokes("x");
    cx.run_until_parked();
    cx.simulate_keystrokes("pagedown pagedown");
    cx.run_until_parked();
    let top = |k: &Kerf| {
        let r = k.to_logical(k.top_visual());
        super::app::row_line(k.loaded().unwrap(), r).unwrap().1
    };
    let before = view.update(cx, |k, _| {
        assert_eq!(active_path(k).as_deref(), Some("long.txt"));
        assert!(k.is_read("a.txt"));
        top(k)
    });
    assert!(before > Some(10));
    // The hint to undo the last mark has faded.
    view.update(cx, |k, _| k.flash = None);
    write(repo.path(), "a.txt", "one\ntwo\n");
    write(repo.path(), "0/first.txt", "a row above the others\n");
    look(cx);
    view.update(cx, |k, _| {
        assert_eq!(active_path(k).as_deref(), Some("long.txt"), "the file on screen stays");
        assert_eq!(top(k), before, "and its place");
        assert_eq!(k.selected, k.row_for_path("long.txt"), "and its row in the list");
        assert!(!k.is_read("a.txt"));
        assert!(k.read.contains_key("a.txt"), "changed since it was read");
        assert_eq!(say(k), "2 files were saved");
        assert!(ready(k));
    });
    // `v` still knows the text that was read, though it was never committed.
    view.update(cx, |k, cx| k.open_path("a.txt", cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("v");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        let fd = &k.loaded().unwrap().fd;
        assert_eq!((fd.additions(), fd.deletions()), (1, 0), "only the new line");
    });
}

#[gpui::test]
fn a_file_that_is_undone_leaves_and_the_next_one_opens(cx: &mut TestAppContext) {
    let repo = fixture();
    for f in ["a.txt", "b.txt", "c.txt"] {
        write(repo.path(), f, "x\n");
    }
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    cx.simulate_keystrokes("]");
    cx.run_until_parked();
    std::fs::remove_file(repo.path().join("b.txt")).unwrap();
    look(cx);
    view.update(cx, |k, _| {
        assert_eq!(file_paths(k), ["a.txt", "c.txt"]);
        assert_eq!(active_path(k).as_deref(), Some("c.txt"));
    });
    // Everything committed: the page says so, and the next saved file opens.
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "E"]);
    look(cx);
    view.update(cx, |k, _| {
        assert!(k.range_data().unwrap().changes.is_empty());
        assert!(k.current_target().is_none());
        assert_eq!(k.range_data().unwrap().cmp.ahead.len(), 3);
    });
    write(repo.path(), "d.txt", "x\n");
    look(cx);
    view.update(cx, |k, _| assert_eq!(active_path(k).as_deref(), Some("d.txt")));
}

#[gpui::test]
fn a_new_commit_shows_up_in_the_branch_by_itself(cx: &mut TestAppContext) {
    let repo = fixture();
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("]");
    let was = view.update(cx, |k, _| active_path(k));
    write(repo.path(), "zz.txt", "x\n");
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-qm", "E: more"]);
    look(cx);
    view.update(cx, |k, _| {
        assert_eq!(k.range_data().unwrap().cmp.ahead.len(), 3);
        assert!(file_paths(k).contains(&"zz.txt".to_string()));
        assert_eq!(active_path(k), was);
        assert_eq!(say(k), "1 new commit");
    });
}

#[gpui::test]
fn an_open_commit_stays_open_when_something_changes(cx: &mut TestAppContext) {
    let repo = fixture();
    write(repo.path(), "a.txt", "x\n");
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    cx.simulate_keystrokes("2 j");
    cx.run_until_parked();
    let was = view.update(cx, |k, _| {
        assert!(k.view_commit.is_some());
        active_path(k)
    });
    write(repo.path(), "b.txt", "x\n");
    look(cx);
    view.update(cx, |k, _| {
        assert!(k.view_commit.is_some());
        assert_eq!(active_path(k), was);
        assert!(ready(k));
        assert_eq!(k.folders[0].files, 2);
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(file_paths(k), ["a.txt", "b.txt"], "back to all that is not committed"));
}

#[gpui::test]
fn m_goes_through_staged_and_not_staged(cx: &mut TestAppContext) {
    let repo = fixture();
    write(repo.path(), "in.txt", "x\n");
    git(repo.path(), &["add", "in.txt"]);
    write(repo.path(), "out.txt", "x\n");
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    for want in [vec!["in.txt"], vec!["out.txt"], vec!["in.txt", "out.txt"]] {
        cx.simulate_keystrokes("m");
        cx.run_until_parked();
        view.update(cx, |k, _| assert_eq!(file_paths(k), want));
    }
}

#[gpui::test]
fn the_side_list_offers_the_folder_and_a_branch_brings_its_base_back(cx: &mut TestAppContext) {
    let repo = fixture();
    write(repo.path(), "a.txt", "x\n");
    let (view, cx) = open(cx, repo.path());
    // Against main: committed or not.
    cx.simulate_keystrokes("c up up enter");
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!((k.base.as_deref(), k.on_work()), (Some("main"), true));
        assert_eq!(file_paths(k).len(), 5);
    });
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(file_paths(k), ["a.txt"]));
    view.update(cx, |k, cx| k.set_ref(Which::Compare, "feature".into(), cx));
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(k.base.as_deref(), Some("main"), "not “last commit” against a branch"));
    cx.simulate_keystrokes("b");
    view.update(cx, |k, _| {
        let folder = |(i, _): &(super::app::PickItem, Vec<usize>)| matches!(i, super::app::PickItem::Folder(_));
        assert!(!k.picker_matches().iter().any(folder), "never the old side");
    });
}

#[gpui::test]
fn a_repository_with_one_branch_opens_on_what_is_not_committed(cx: &mut TestAppContext) {
    let t = TempDir::new().unwrap();
    git(t.path(), &["init", "-q", "-b", "main"]);
    write(t.path(), "a.txt", "x\n");
    git(t.path(), &["add", "-A"]);
    git(t.path(), &["commit", "-qm", "A"]);
    write(t.path(), "a.txt", "y\n");
    for i in 0..=crate::git::work::MANY {
        write(t.path(), &format!("photos/{i}.txt"), "x\n");
    }
    let (view, cx) = open(cx, t.path());
    view.update(cx, |k, _| {
        assert!(k.since_commit());
        assert_eq!(file_paths(k), ["a.txt"]);
        assert!(matches!(k.rows.last(), Some(ListRow::Aside(0))), "the large folder is one line");
    });
    cx.simulate_keystrokes("j enter");
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(k.range_data().unwrap().changes.len(), crate::git::work::MANY + 2));
}

/// The file on screen stays, the comparison changes: its text must follow.
#[gpui::test]
fn the_diff_follows_when_the_same_file_is_compared_another_way(cx: &mut TestAppContext) {
    let repo = fixture();
    write(repo.path(), "a.txt", "one\n");
    git(repo.path(), &["add", "a.txt"]);
    write(repo.path(), "a.txt", "one\ntwo\nthree\n");
    let (view, cx) = open(cx, repo.path());
    cx.simulate_keystrokes("shift-u");
    cx.run_until_parked();
    let mut seen = Vec::new();
    for _ in 0..3 {
        cx.simulate_keystrokes("m");
        cx.run_until_parked();
        view.update(cx, |k, _| {
            let c = k.range_data().unwrap().changes[0].clone();
            let fd = &k.loaded().unwrap().fd;
            assert_eq!(Some(fd.additions() as u32), c.additions, "the diff is the one in the list");
            seen.push((k.display_ref(HEAD), k.display_ref(WORK), fd.additions()));
        });
    }
    let want = [("last commit", "staged", 1), ("staged", "not committed", 2), ("last commit", "not committed", 3)];
    assert_eq!(seen, want.map(|(a, b, n)| (a.to_string(), b.to_string(), n)));
}

#[gpui::test]
fn since_the_split_and_tip_to_tip_show_their_own_text(cx: &mut TestAppContext) {
    let repo = TempDir::new().unwrap();
    let p = repo.path();
    let commit = |m: &str| {
        git(p, &["add", "-A"]);
        git(p, &["commit", "-qm", m]);
    };
    git(p, &["init", "-q", "-b", "main"]);
    write(p, "a.txt", "one\n");
    commit("A");
    git(p, &["checkout", "-qb", "feature"]);
    write(p, "a.txt", "one\nfeature\n");
    commit("B");
    git(p, &["checkout", "-q", "main"]);
    write(p, "a.txt", "zero\nzero\none\n");
    commit("C");
    git(p, &["checkout", "-q", "feature"]);
    let (view, cx) = open(cx, p);
    let dels = |k: &Kerf| k.loaded().unwrap().fd.deletions();
    view.update(cx, |k, _| assert_eq!(dels(k), 0));
    cx.simulate_keystrokes("m");
    cx.run_until_parked();
    view.update(cx, |k, _| assert_eq!(dels(k), 2));
}

#[gpui::test]
fn another_worktree_is_shown_and_kept_up_to_date(cx: &mut TestAppContext) {
    let repo = fixture();
    let place = TempDir::new().unwrap();
    let dir = place.path().join("summer");
    git(repo.path(), &["worktree", "add", "-q", "-b", "summer", dir.to_str().unwrap(), "main"]);
    write(&dir, "x.txt", "one\n");
    let (view, cx) = open(cx, repo.path());
    let name = view.update(cx, |k, _| k.folders[1].name.clone());
    view.update(cx, |k, cx| {
        k.base = Some(HEAD.into());
        k.set_ref(Which::Compare, name.clone(), cx);
    });
    cx.run_until_parked();
    view.update(cx, |k, _| {
        assert_eq!(file_paths(k), ["x.txt"]);
        assert_eq!(k.display_ref(&name), "not committed in summer");
    });
    write(&dir, "y.txt", "two\n");
    look(cx);
    view.update(cx, |k, _| assert_eq!(file_paths(k), ["x.txt", "y.txt"]));
    // A worktree that was removed says so and does not break anything.
    git(repo.path(), &["worktree", "remove", "--force", dir.to_str().unwrap()]);
    look(cx);
    view.update(cx, |k, _| assert_eq!(k.folders.len(), 1));
}
