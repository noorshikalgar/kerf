//! Behaviour tests for the git facade. Each test builds a real repository with the git CLI.

use super::*;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let f = Self { dir: TempDir::new().unwrap() };
        f.git(&["init", "-q", "-b", "main"]);
        f
    }
    fn path(&self) -> &Path {
        self.dir.path()
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.path())
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
    fn write(&self, path: &str, content: &str) {
        let p = self.path().join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }
    fn repo(&self) -> Repo {
        Repo::open(self.path()).unwrap()
    }
}

fn spec(base: &str, compare: &str) -> RangeSpec {
    RangeSpec { base: base.into(), compare: compare.into(), mode: RangeMode::PrMerge, ..Default::default() }
}

/// main: A ─ B(main)        feature: A ─ C ─ D(feature)
fn diverged() -> Fixture {
    let f = Fixture::new();
    f.write("README.md", "hello\n");
    f.write("src/lib.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    f.commit("A: init");
    f.git(&["checkout", "-q", "-b", "feature"]);
    f.write("src/lib.rs", "fn a() {}\nfn b2() {}\nfn c() {}\n");
    f.commit("C: rename b");
    f.write("src/new.rs", "pub fn n() {}\n");
    f.commit("D: add new");
    f.git(&["checkout", "-q", "main"]);
    f.write("README.md", "hello main\n");
    f.commit("B: main readme");
    f.git(&["checkout", "-q", "feature"]);
    f
}

#[test]
fn open_rejects_non_repo() {
    let dir = TempDir::new().unwrap();
    let err = Repo::open(dir.path()).err().unwrap().to_string();
    assert!(err.contains("Not a Git repository"), "{err}");
}

#[test]
fn open_discovers_root_from_subdir() {
    let f = diverged();
    let r = Repo::open(f.path().join("src")).unwrap();
    assert_eq!(r.root(), f.path().canonicalize().unwrap());
}

#[test]
fn empty_repo_with_non_default_branch_name_is_detected() {
    // Regression: libgit2's is_empty() depends on init.defaultBranch; ours must not.
    for branch in ["main", "master", "trunk", "develop"] {
        let f = Fixture::new();
        f.git(&["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")]);
        assert!(f.repo().is_empty(), "unborn {branch}");
    }
}

#[test]
fn empty_repo_is_detected() {
    let f = Fixture::new();
    let r = f.repo();
    assert!(r.is_empty());
    assert!(r.refs().unwrap().is_empty());
    assert!(r.default_range(&[]).is_none());
}

#[test]
fn refs_lists_branches_and_tags_with_head() {
    let f = diverged();
    f.git(&["tag", "v1", "main"]);
    let refs = f.repo().refs().unwrap();
    let names: Vec<_> = refs.iter().map(|r| (r.name.as_str(), r.kind)).collect();
    assert!(names.contains(&("main", RefKind::Local)));
    assert!(names.contains(&("feature", RefKind::Local)));
    assert!(names.contains(&("v1", RefKind::Tag)));
    assert!(refs.iter().find(|r| r.name == "feature").unwrap().is_head);
    // locals sort before tags
    assert_eq!(refs.last().unwrap().kind, RefKind::Tag);
}

#[test]
fn default_range_is_main_vs_current() {
    let f = diverged();
    let r = f.repo();
    let refs = r.refs().unwrap();
    assert_eq!(r.default_range(&refs), Some(("main".into(), "feature".into())));
}

#[test]
fn three_dot_shows_only_compare_changes() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&spec("main", "feature")).unwrap();
    assert_eq!(cmp.mode, RangeMode::PrMerge);
    assert!(cmp.merge_base.is_some());
    assert_eq!(cmp.ahead.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(), ["D: add new", "C: rename b"]);
    assert_eq!(cmp.behind.iter().map(|c| c.summary.as_str()).collect::<Vec<_>>(), ["B: main readme"]);

    let changes = r.changes(cmp.source).unwrap();
    let paths: Vec<_> = changes.iter().map(|c| (c.path.as_str(), c.status)).collect();
    // README change on main is NOT part of a three-dot diff.
    assert_eq!(paths, [("src/lib.rs", ChangeStatus::Modified), ("src/new.rs", ChangeStatus::Added)]);
    let lib = &changes[0];
    assert_eq!((lib.additions, lib.deletions), (Some(1), Some(1)));
}

#[test]
fn two_dot_includes_base_side_changes() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&RangeSpec { mode: RangeMode::Compare, ..spec("main", "feature") }).unwrap();
    let paths: Vec<_> = r.changes(cmp.source).unwrap().into_iter().map(|c| c.path).collect();
    assert_eq!(paths, ["README.md", "src/lib.rs", "src/new.rs"]);
}

#[test]
fn identical_refs_have_no_changes() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&spec("feature", "feature")).unwrap();
    assert!(cmp.identical());
    assert!(cmp.ahead.is_empty() && cmp.behind.is_empty());
    assert!(r.changes(cmp.source).unwrap().is_empty());
}

#[test]
fn unrelated_histories_fall_back_to_two_dot() {
    let f = diverged();
    f.git(&["checkout", "-q", "--orphan", "pages"]);
    f.git(&["rm", "-rfq", "."]);
    f.write("index.html", "<h1>hi</h1>\n");
    f.commit("pages");
    let cmp = f.repo().compare(&spec("main", "pages")).unwrap();
    assert!(cmp.unrelated());
    assert_eq!(cmp.mode, RangeMode::Compare);
}

#[test]
fn unknown_ref_is_a_readable_error() {
    let f = diverged();
    let err = f.repo().compare(&spec("main", "nope")).err().unwrap().to_string();
    assert!(err.contains("Unknown ref: nope"), "{err}");
}

#[test]
fn file_diff_lines_and_hunks() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&spec("main", "feature")).unwrap();
    let changes = r.changes(cmp.source).unwrap();
    let d = r.file_diff(&changes[0], DiffOptions::default()).unwrap();
    assert!(matches!(d.body, DiffBody::Text));
    assert_eq!(d.hunks.len(), 1);
    let rendered: Vec<String> = d
        .lines
        .iter()
        .map(|l| {
            let sign = match l.kind {
                LineKind::Context => ' ',
                LineKind::Added => '+',
                LineKind::Removed => '-',
            };
            format!("{sign}{}", d.line_text(l))
        })
        .collect();
    assert_eq!(rendered, [" fn a() {}", "-fn b() {}", "+fn b2() {}", " fn c() {}"]);
    assert_eq!(d.lines[1].old_no, Some(2));
    assert_eq!(d.lines[2].new_no, Some(2));
    assert_eq!((d.additions(), d.deletions()), (1, 1));
}

#[test]
fn added_file_is_all_additions() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&spec("main", "feature")).unwrap();
    let changes = r.changes(cmp.source).unwrap();
    let d = r.file_diff(&changes[1], DiffOptions::default()).unwrap();
    assert!(d.lines.iter().all(|l| l.kind == LineKind::Added && l.old_no.is_none()));
}

#[test]
fn rename_is_detected_with_similarity() {
    let f = Fixture::new();
    let body: String = (0..40).map(|i| format!("line {i}\n")).collect();
    f.write("old.rs", &body);
    f.commit("init");
    f.git(&["checkout", "-q", "-b", "mv"]);
    f.git(&["mv", "old.rs", "new.rs"]);
    f.write("new.rs", &body.replace("line 5\n", "line five\n"));
    f.commit("move");
    let r = f.repo();
    let cmp = r.compare(&spec("main", "mv")).unwrap();
    let changes = r.changes(cmp.source).unwrap();
    assert_eq!(changes.len(), 1);
    let c = &changes[0];
    assert_eq!(c.status, ChangeStatus::Renamed);
    assert_eq!(c.old_path.as_deref(), Some("old.rs"));
    assert_eq!(c.path, "new.rs");
    assert!(c.similarity.unwrap() >= 90, "{:?}", c.similarity);
    let d = r.file_diff(c, DiffOptions::default()).unwrap();
    assert_eq!((d.additions(), d.deletions()), (1, 1));
}

#[test]
fn binary_files_are_flagged_not_diffed() {
    let f = Fixture::new();
    fs::write(f.path().join("img.bin"), [0u8, 1, 2, 0, 255, 0]).unwrap();
    f.commit("bin");
    f.git(&["checkout", "-q", "-b", "b"]);
    fs::write(f.path().join("img.bin"), [0u8, 9, 9, 0, 255, 0, 7]).unwrap();
    f.commit("bin2");
    let r = f.repo();
    let changes = r.changes(r.compare(&spec("main", "b")).unwrap().source).unwrap();
    assert!(changes[0].binary);
    assert_eq!(changes[0].additions, None);
    let d = r.file_diff(&changes[0], DiffOptions::default()).unwrap();
    assert!(matches!(d.body, DiffBody::Binary));
    assert_eq!((d.old_size, d.new_size), (6, 7));
}

#[test]
fn large_file_is_gated_until_forced() {
    let f = Fixture::new();
    f.write("big.txt", "a\n");
    f.commit("init");
    f.git(&["checkout", "-q", "-b", "big"]);
    let body: String = (0..100_000).map(|i| format!("row {i}\n")).collect();
    f.write("big.txt", &body);
    f.commit("big");
    let r = f.repo();
    let changes = r.changes(r.compare(&spec("main", "big")).unwrap().source).unwrap();
    let opts = DiffOptions { max_bytes: 64 * 1024, ..Default::default() };
    let gated = r.file_diff(&changes[0], opts).unwrap();
    assert!(matches!(gated.body, DiffBody::TooLarge));
    assert!(gated.lines.is_empty());
    let full = r.file_diff(&changes[0], DiffOptions { force: true, ..opts }).unwrap();
    assert_eq!(full.additions(), 100_000);
    assert_eq!(full.lines.last().map(|l| full.line_text(l)), Some("row 99999"));
}

#[test]
fn ignore_whitespace_hides_reindent() {
    let f = Fixture::new();
    f.write("a.py", "def f():\n    return 1\n");
    f.commit("init");
    f.git(&["checkout", "-q", "-b", "ws"]);
    f.write("a.py", "def f():\n        return 1\n");
    f.commit("indent");
    let r = f.repo();
    let changes = r.changes(r.compare(&spec("main", "ws")).unwrap().source).unwrap();
    let normal = r.file_diff(&changes[0], DiffOptions::default()).unwrap();
    assert_eq!(normal.additions(), 1);
    let ws = r.file_diff(&changes[0], DiffOptions { ignore_whitespace: true, ..Default::default() }).unwrap();
    assert_eq!(ws.additions(), 0);
    // Still shows the file, flagged as whitespace-only.
    assert_eq!(ws.unchanged, Some(Unchanged::WhitespaceOnly));
    assert_eq!(ws.lines.len(), 2);
}

#[test]
fn commit_changes_use_first_parent_and_root_commit_works() {
    let f = diverged();
    let r = f.repo();
    let cmp = r.compare(&spec("main", "feature")).unwrap();
    let (_, changes) = r.commit_changes(cmp.ahead[0].oid).unwrap();
    assert_eq!(changes.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["src/new.rs"]);
    let root = r.resolve("main~1").unwrap();
    let (src, root_changes) = r.commit_changes(root).unwrap();
    assert!(src.old.is_none());
    assert_eq!(root_changes.len(), 2);
}

#[test]
fn no_newline_markers_are_tracked_not_rendered() {
    let f = Fixture::new();
    f.write("x.txt", "a\nb");
    f.commit("init");
    f.git(&["checkout", "-q", "-b", "nl"]);
    f.write("x.txt", "a\nb\n");
    f.commit("nl");
    let r = f.repo();
    let changes = r.changes(r.compare(&spec("main", "nl")).unwrap().source).unwrap();
    let d = r.file_diff(&changes[0], DiffOptions::default()).unwrap();
    assert!(d.old_no_newline);
    assert!(d.lines.iter().all(|l| !d.line_text(l).contains("No newline")));
}

#[test]
fn recent_commits_span_all_local_branches() {
    let f = diverged();
    let r = f.repo();
    let all: Vec<String> = r.recent_commits(10).unwrap().into_iter().map(|c| c.summary).collect();
    for s in ["A: init", "B: main readme", "C: rename b", "D: add new"] {
        assert!(all.iter().any(|x| x == s), "{s} missing from {all:?}");
    }
    assert_eq!(r.recent_commits(2).unwrap().len(), 2);
}

#[test]
fn two_commits_compare_like_branches() {
    let f = diverged();
    let r = f.repo();
    let a = r.resolve("feature~2").unwrap().to_string(); // A
    let d = r.resolve("feature").unwrap().to_string(); // D
    let cmp = r.compare(&spec(&a, &d)).unwrap();
    assert_eq!(cmp.ahead.len(), 2);
    assert!(cmp.behind.is_empty());
    let paths: Vec<_> = r.changes(cmp.source).unwrap().into_iter().map(|c| c.path).collect();
    assert_eq!(paths, ["src/lib.rs", "src/new.rs"]);
    // short SHAs and revspecs resolve too
    assert_eq!(r.resolve(&a[..7]).unwrap().to_string(), a);
    assert!(r.resolve("feature^").is_ok());
}

#[test]
fn diff_buffers_without_repo() {
    let d = diff_buffers(b"a\nb\nc\n", b"a\nB\nc\nd\n", "left.txt", "right.txt", DiffOptions::default()).unwrap();
    assert!(matches!(d.body, DiffBody::Text));
    assert_eq!((d.additions(), d.deletions()), (2, 1));
    assert_eq!(d.path, "right.txt");
    let same = diff_buffers(b"x\ny\n", b"x\ny\n", "l", "r", DiffOptions::default()).unwrap();
    assert_eq!(same.unchanged, Some(Unchanged::Identical));
    assert_eq!(same.lines.len(), 2);
    assert!(same.lines.iter().all(|l| l.kind == LineKind::Context));
    assert_eq!(same.line_text(&same.lines[1]), "y");
    assert_eq!(d.unchanged, None);
}

#[test]
fn diff_buffers_detects_binary_and_size_gate() {
    let bin = diff_buffers(b"a\0b", b"a\0c", "l", "r", DiffOptions::default()).unwrap();
    assert!(matches!(bin.body, DiffBody::Binary));
    let opts = DiffOptions { max_bytes: 4, ..Default::default() };
    assert!(matches!(diff_buffers(b"hello world", b"x", "l", "r", opts).unwrap().body, DiffBody::TooLarge));
    let forced = diff_buffers(b"hello world\n", b"x\n", "l", "r", DiffOptions { force: true, ..opts }).unwrap();
    assert_eq!(forced.additions(), 1);
}

#[test]
fn diff_buffers_one_side_empty() {
    let d = diff_buffers(b"", b"only\nright\n", "l", "r", DiffOptions::default()).unwrap();
    assert_eq!((d.additions(), d.deletions()), (2, 0));
}

#[test]
fn hunk_context_is_extracted() {
    assert_eq!(hunk_context("@@ -1,3 +1,4 @@ fn main() {\n"), "fn main() {");
    assert_eq!(hunk_context("@@ -1 +1 @@\n"), "");
}

#[test]
fn generated_paths() {
    assert!(is_generated_path("Cargo.lock"));
    assert!(is_generated_path("web/pnpm-lock.yaml"));
    assert!(is_generated_path("static/app.min.js"));
    assert!(is_generated_path("pkg/dist/index.js"));
    assert!(!is_generated_path("src/main.rs"));
}

/// Large changes are counted on several threads: every file must keep its own numbers.
#[test]
fn many_files_get_the_same_counts_as_git() {
    let f = Fixture::new();
    f.write("keep.txt", "x\n");
    f.commit("A");
    f.git(&["checkout", "-q", "-b", "work"]);
    for i in 0..(PARALLEL_FILES + 37) {
        f.write(&format!("d{}/f{i:03}.txt", i % 9), &"line\n".repeat(i + 1));
    }
    f.write("bin.dat", "a\0b\0c");
    f.commit("B");
    let repo = f.repo();
    let changes = repo.changes(repo.compare(&spec("main", "work")).unwrap().source).unwrap();
    let ours: Vec<String> = changes
        .iter()
        .map(|c| match (c.additions, c.deletions) {
            (Some(a), Some(d)) => format!("{a}\t{d}\t{}", c.path),
            _ => format!("-\t-\t{}", c.path),
        })
        .collect();
    let mut git: Vec<String> = f.git(&["diff", "--numstat", "main...work"]).lines().map(str::to_string).collect();
    git.sort_by(|a, b| a.rsplit('\t').next().cmp(&b.rsplit('\t').next()));
    assert_eq!(ours, git);
}

// ───────────────────────────── not committed ─────────────────────────────

use super::work::{is_work, Part, Why, HEAD, MANY, WORK};

fn work_spec(base: &str, part: Part) -> RangeSpec {
    RangeSpec { base: base.into(), compare: WORK.into(), part, ..Default::default() }
}

fn names(r: &Repo, s: &RangeSpec) -> Vec<String> {
    let c = r.compare(s).unwrap();
    r.changes(c.source).unwrap().iter().map(|c| format!("{} {}", c.status.glyph(), c.path)).collect()
}

/// Every file below `.git` with its contents.
fn inside(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap().flatten() {
        match e.path() {
            p if p.is_dir() => out.extend(inside(&p)),
            p => out.push((p.clone(), fs::read(&p).unwrap())),
        }
    }
    out.sort();
    out
}

fn dirty() -> Fixture {
    let f = diverged();
    f.git(&["checkout", "-q", "feature"]);
    f.write("README.md", "hello there\n");
    f.git(&["add", "README.md"]);
    f.write("src/lib.rs", "fn a() {}\nfn b3() {}\nfn c() {}\n");
    f.write("notes/today.md", "one\ntwo\n");
    fs::remove_file(f.path().join("src/new.rs")).unwrap();
    f
}

#[test]
fn uncommitted_files_are_compared_and_git_is_left_alone() {
    let f = dirty();
    let before = inside(&f.path().join(".git"));
    let r = f.repo();
    let all = work_spec(HEAD, Part::All);
    assert_eq!(names(&r, &all), ["M README.md", "A notes/today.md", "M src/lib.rs", "D src/new.rs"]);
    assert_eq!(names(&r, &work_spec(HEAD, Part::Staged)), ["M README.md"]);
    assert_eq!(names(&r, &work_spec(HEAD, Part::Unstaged)), ["A notes/today.md", "M src/lib.rs", "D src/new.rs"]);
    let cmp = r.compare(&all).unwrap();
    assert!(!cmp.identical());
    assert!(cmp.work.as_ref().unwrap().staged.contains("README.md"));
    // Another handle, as every task of the app has its own, reads the same.
    let other = f.repo();
    let changes = other.changes(cmp.source).unwrap();
    let lib = changes.iter().find(|c| c.path == "src/lib.rs").unwrap();
    assert_eq!((lib.additions, lib.deletions), (Some(1), Some(1)));
    let fd = f.repo().file_diff(lib, DiffOptions::default()).unwrap();
    assert!(fd.lines.iter().any(|l| fd.line_text(l) == "fn b3() {}"));
    assert_eq!(inside(&f.path().join(".git")), before, "nothing in .git was created or changed");
}

#[test]
fn a_folder_can_be_compared_with_another_branch() {
    let f = dirty();
    let r = f.repo();
    // Everything since main: what the branch committed and what is not committed yet.
    let c = r.compare(&work_spec("main", Part::All)).unwrap();
    assert_eq!(c.ahead.len(), 2);
    assert_eq!(names(&r, &work_spec("main", Part::All)), ["M README.md", "A notes/today.md", "M src/lib.rs"]);
}

#[test]
fn the_state_changes_with_a_file_and_contents_survive_a_commit() {
    let f = dirty();
    let r = f.repo();
    let (n, _, was) = r.work_state(&[]).unwrap();
    assert_eq!(n, 4);
    assert_eq!(r.work_state(&[]).unwrap().2, was, "nothing changed");
    let blob = |r: &Repo, s: &RangeSpec| {
        let c = r.compare(s).unwrap();
        r.changes(c.source).unwrap().into_iter().find(|c| c.path == "src/lib.rs").unwrap().new_oid
    };
    let saved = blob(&r, &work_spec(HEAD, Part::All));
    let refs = r.refs_state();
    f.commit("E: all of it");
    let r = f.repo();
    assert_ne!(r.refs_state(), refs);
    assert_eq!(r.work_state(&[]).unwrap().0, 0);
    assert!(names(&r, &work_spec(HEAD, Part::All)).is_empty());
    assert_eq!(blob(&r, &spec("main", "feature")), saved, "a mark on it stays");
    f.write("src/lib.rs", "fn a() {}\n");
    assert_ne!(r.work_state(&[]).unwrap().2, was);
}

#[test]
fn windows_line_endings_are_not_a_change() {
    let f = Fixture::new();
    f.write("a.txt", "one\ntwo\n");
    f.commit("A");
    f.git(&["config", "core.autocrlf", "true"]);
    f.write("a.txt", "one\r\nthree\r\n");
    let r = f.repo();
    let c = r.compare(&work_spec(HEAD, Part::All)).unwrap();
    let list = r.changes(c.source).unwrap();
    assert_eq!((list[0].additions, list[0].deletions), (Some(1), Some(1)), "only the line that changed");
}

#[test]
fn a_huge_new_folder_stays_closed_until_it_is_opened() {
    let f = diverged();
    for i in 0..=MANY {
        f.write(&format!("photos/{i}.txt"), "x\n");
    }
    f.write("photo.txt", "x\n");
    f.write(".gitignore", "secret/\n");
    f.write("secret/key.txt", "x\n");
    let r = f.repo();
    let mut s = work_spec(HEAD, Part::All);
    let c = r.compare(&s).unwrap();
    let asides = &c.work.as_ref().unwrap().asides;
    assert_eq!((asides[0].path.as_str(), asides[0].files, asides[0].why), ("photos/", MANY + 1, Why::Many));
    assert_eq!(names(&r, &s), ["A .gitignore", "A photo.txt"]);
    s.opened.push("photos/".into());
    assert_eq!(names(&r, &s).len(), MANY + 3);
}

#[test]
fn a_conflict_shows_the_file_as_it_is_on_disk() {
    let f = Fixture::new();
    f.write("a.txt", "one\n");
    f.commit("A");
    f.git(&["checkout", "-q", "-b", "other"]);
    f.write("a.txt", "two\n");
    f.commit("B");
    f.git(&["checkout", "-q", "main"]);
    f.write("a.txt", "three\n");
    f.commit("C");
    let _ = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com", "merge", "other"])
        .current_dir(f.path())
        .output();
    let r = f.repo();
    assert_eq!(names(&r, &work_spec(HEAD, Part::All)), ["M a.txt"]);
}

#[test]
fn every_worktree_is_a_folder_of_its_own() {
    let f = diverged();
    let other = TempDir::new().unwrap();
    let dir = other.path().join("summer");
    f.git(&["checkout", "-q", "main"]);
    f.git(&["worktree", "add", "-q", dir.to_str().unwrap(), "feature"]);
    fs::write(dir.join("README.md"), "summer\n").unwrap();
    f.write("mine.txt", "x\n");
    let r = f.repo();
    let folders: Vec<_> = r.folders(&[]).into_iter().map(|f| f.0).collect();
    assert_eq!(folders.len(), 2);
    assert_eq!((folders[0].name.as_str(), folders[0].files), (WORK, 1));
    assert_eq!(
        (folders[1].title.as_str(), folders[1].branch.as_deref(), folders[1].files),
        ("summer", Some("feature"), 1)
    );
    assert!(is_work(&folders[1].name));
    let s = RangeSpec { base: HEAD.into(), compare: folders[1].name.clone(), ..Default::default() };
    assert_eq!(names(&r, &s), ["M README.md"], "compared with its own last commit");
    // From inside the worktree the first folder is found too.
    let back: Vec<_> = Repo::open(&dir).unwrap().folders(&[]).into_iter().map(|f| f.0).collect();
    assert_eq!((back.len(), back[0].files, back[1].files), (2, 1, 1));
}

/// What git itself says, with every new file on its own.
fn git_says(dir: &Path) -> Vec<String> {
    let args = ["-c", "core.quotepath=off", "status", "--porcelain", "-uall", "--no-renames", "-z"];
    let out = Command::new("git").env("GIT_OPTIONAL_LOCKS", "0").args(args).current_dir(dir).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let mut v: Vec<String> = text.split('\0').filter(|l| l.len() > 3).map(|l| l[3..].to_string()).collect();
    v.sort();
    v
}

fn we_say(dir: &Path) -> Vec<String> {
    let r = Repo::open(dir).unwrap();
    // Open every closed folder first.
    let mut s = work_spec(HEAD, Part::All);
    let asides = r.compare(&s).unwrap().work.unwrap().asides;
    s.opened = asides.iter().filter(|a| a.why == Why::Many).map(|a| a.path.clone()).collect();
    let mut v = r.work_paths(&s.opened).unwrap();
    v.sort();
    v
}

#[test]
fn a_messy_folder_gives_what_git_status_gives() {
    let f = Fixture::new();
    f.write(".gitignore", "*.log\nbuild/\n!keep.log\n/top.txt\ndocs/*.tmp\n");
    f.write("sub/.gitignore", "secret*\n!secret-ok.txt\n");
    for p in
        ["a.txt", "build/tracked.txt", "Bäcker/Brot 1.txt", "x/y/z/deep.txt", "gone/one.txt", "file-to-dir", "same.txt"]
    {
        f.write(p, "one\n");
    }
    f.git(&["add", "-f", "-A"]);
    f.git(&["commit", "-qm", "A"]);
    for p in [
        "b.log",
        "keep.log",
        "top.txt",
        "sub/top.txt",
        "sub/secret.txt",
        "sub/secret-ok.txt",
        "docs/a.tmp",
        "docs/in/a.tmp",
        "build/new.txt",
        "new dir/deep/ü.txt",
        "new dir/x.log",
        "x/y/new.txt",
        "only/x.log",
    ] {
        f.write(p, "new\n");
    }
    f.write("Bäcker/Brot 1.txt", "two\n");
    f.write("build/tracked.txt", "two\n");
    fs::remove_dir_all(f.path().join("gone")).unwrap();
    fs::remove_file(f.path().join("file-to-dir")).unwrap();
    f.write("file-to-dir/inside.txt", "x\n");
    // Written again as it was: no change.
    f.write("same.txt", "one\n");
    // Staged and then put back on disk.
    f.write("a.txt", "staged\n");
    f.git(&["add", "a.txt"]);
    f.write("a.txt", "one\n");
    assert_eq!(we_say(f.path()), git_says(f.path()));
    // What the ignore files say is remembered, until they change.
    f.write("sub/.gitignore", "# nothing\n");
    assert_eq!(we_say(f.path()), git_says(f.path()));
}

#[test]
fn rules_for_line_endings_are_kept() {
    let f = Fixture::new();
    f.write(".gitattributes", "*.txt text\n*.bin -text\n");
    f.write("a.txt", "one\n");
    f.write("b.bin", "one\r\n");
    f.commit("A");
    f.write("a.txt", "one\r\n");
    f.write("b.bin", "one\n");
    assert_eq!(we_say(f.path()), ["b.bin"]);
}

/// The same check on real projects: `KERF_REPOS="C:/a;C:/b" cargo test real_projects -- --ignored --nocapture`
#[test]
#[ignore]
fn real_projects_give_what_git_status_gives() {
    let list = std::env::var("KERF_REPOS").unwrap_or_default();
    let mut bad = 0;
    for (n, dir) in list.split(';').filter(|d| !d.is_empty()).enumerate() {
        let Ok(r) = Repo::open(Path::new(dir)) else { continue };
        if r.is_empty() {
            continue;
        }
        let t = std::time::Instant::now();
        let ours = we_say(Path::new(dir));
        let (first, t) = (t.elapsed(), std::time::Instant::now());
        r.work_state(&[]).unwrap();
        let again = t.elapsed();
        let git = git_says(Path::new(dir));
        let more = ours.iter().filter(|p| !git.contains(p)).count();
        // git lists a file by its size alone; when its contents are as committed it is no change.
        let same = |p: &&String| {
            let args = ["diff", "--quiet", "HEAD", "--", p.as_str()];
            Command::new("git").env("GIT_OPTIONAL_LOCKS", "0").args(args).current_dir(dir).status().unwrap().success()
        };
        let new = |p: &&String| {
            Command::new("git")
                .args(["ls-files", "--error-unmatch", p.as_str()])
                .current_dir(dir)
                .output()
                .is_ok_and(|o| !o.status.success())
        };
        let less = git.iter().filter(|p| !ours.contains(p)).filter(|p| new(p) || !same(p)).count();
        bad += more + less;
        println!("#{n}: {} changed, {more} too many, {less} missing, first {first:?}, look again {again:?}", git.len());
    }
    assert_eq!(bad, 0);
}

#[test]
fn a_file_moved_and_edited_but_not_committed_is_a_rename() {
    let f = Fixture::new();
    let text: String = (0..40).map(|i| format!("line {i}\n")).collect();
    f.write("old.txt", &text);
    f.commit("A");
    fs::remove_file(f.path().join("old.txt")).unwrap();
    f.write("new.txt", &text.replace("line 7\n", "line seven\n"));
    let r = f.repo();
    let c = r.compare(&work_spec(HEAD, Part::All)).unwrap();
    // Read by another handle, as the threads of a large comparison do.
    let list = f.repo().changes(c.source).unwrap();
    assert_eq!((list.len(), list[0].status, list[0].old_path.as_deref()), (1, ChangeStatus::Renamed, Some("old.txt")));
    assert_eq!((list[0].additions, list[0].deletions), (Some(1), Some(1)));
}

/// Two folders with the same contents, one of them already committed: what is kept in memory for
/// one must not stand in the way of the other.
#[test]
fn two_folders_with_the_same_contents_do_not_mix() {
    let (a, b) = (dirty(), dirty());
    b.git(&["add", "-A"]);
    let all = work_spec(HEAD, Part::All);
    let first = a.repo().compare(&all).unwrap();
    b.repo().compare(&all).unwrap();
    b.commit("E");
    b.repo().compare(&all).unwrap();
    // Many other looks in between.
    for i in 0..12 {
        b.write("src/lib.rs", &format!("{i}\n"));
        b.repo().compare(&all).unwrap();
    }
    assert_eq!(a.repo().changes(first.source).unwrap().len(), 4);
}
