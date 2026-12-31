//! What is not committed yet, and keeping the screen true: Kerf looks at the repository every
//! moment and reads again what changed, without moving what the user is reading.

use super::app::{
    row_line, CommitRow, DiffState, DiffTab, Kerf, ListRow, Loaded, RangeData, RangeState, Target, Which,
};
use super::one_line::one;
use super::widgets::{self, el};
use super::*;
use crate::git::work::{is_work, work_folder, Folder, Part, Why, Work, HEAD, WORK};
use crate::git::{Change, RangeSpec, Repo};
use crate::theme;
use git2::Oid;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Pause between two looks. A look that takes long makes the pause longer, so a huge repository
/// costs a tenth of one processor at most.
pub const PULSE: Duration = Duration::from_millis(1500);

/// Where `U` and Esc go back to.
#[derive(Clone)]
pub struct Home {
    pub base: String,
    pub compare: String,
    pub path: Option<String>,
}

pub struct Job {
    repo: Option<(PathBuf, Vec<String>)>,
    recents: Vec<PathBuf>,
}

/// Path, state of its branches, and its folders each with their state.
type RepoSeen = (PathBuf, u64, Vec<(Folder, u64)>);

pub struct Seen {
    repo: Option<RepoSeen>,
    counts: HashMap<PathBuf, usize>,
}

impl Job {
    fn run(self) -> Seen {
        let repo = self.repo.and_then(|(path, opened)| {
            let r = Repo::open(&path).ok()?;
            Some((path, r.refs_state(), r.folders(&opened)))
        });
        let count = |p: &PathBuf| Repo::open(p).ok()?.work_state(&[]).ok().map(|s| s.0 + s.1);
        let counts = self.recents.into_iter().filter_map(|p| count(&p).map(|n| (p, n))).collect();
        Seen { repo, counts }
    }
}

pub fn part_label(p: Part) -> &'static str {
    match p {
        Part::All => "everything",
        Part::Staged => "only staged",
        Part::Unstaged => "not staged yet",
    }
}

pub fn work_size(f: &Folder) -> String {
    match (f.files, f.closed) {
        (0, 0) => "nothing".into(),
        (n, 0) => widgets::plural(n, "file"),
        (0, c) => widgets::plural(c, "folder"),
        (n, c) => format!("{}, {}", widgets::plural(n, "file"), widgets::plural(c, "folder")),
    }
}

pub fn aside_note(a: &crate::git::work::Aside) -> String {
    match a.why {
        Why::Many => format!("new folder, {} files", a.files),
        Why::Big => "too large to read".into(),
        Why::Unreadable => "could not be read".into(),
        Why::Repository => "a repository of its own".into(),
    }
}

impl Kerf {
    pub fn start_pulse(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut wait = PULSE;
            loop {
                cx.background_executor().timer(wait).await;
                let Ok(job) = this.update(cx, |k, _| k.pulse_job()) else { return };
                let began = Instant::now();
                let seen = cx.background_executor().spawn(async move { job.run() }).await;
                // Test clocks stand still while real time goes on.
                wait = if cfg!(test) { PULSE } else { PULSE.max(began.elapsed() * 10).min(Duration::from_secs(60)) };
                if this.update(cx, |k, cx| k.pulsed(seen, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn pulse_job(&self) -> Job {
        let start = self.start_visible();
        let repo = self.repo_path.clone().filter(|_| !start && !self.repo_loading);
        Job {
            repo: repo.map(|p| (p, self.opened.clone())),
            recents: if start { self.persisted.recents.clone() } else { Vec::new() },
        }
    }

    fn pulsed(&mut self, seen: Seen, cx: &mut Context<Self>) {
        if !seen.counts.is_empty() && self.unsaved != seen.counts {
            self.unsaved = seen.counts;
            cx.notify();
        }
        let Some((path, refs, folders)) = seen.repo.filter(|r| Some(&r.0) == self.repo_path.as_ref()) else { return };
        debug_assert!(path.is_absolute());
        let stamp = folders.iter().find(|(f, _)| Some(&f.name) == self.compare.as_ref()).map(|f| f.1);
        let folders: Vec<Folder> = folders.into_iter().map(|f| f.0).collect();
        if *self.folders != folders {
            self.folders = Arc::new(folders);
            cx.notify();
        }
        // A comparison is being read: look again when it is there.
        if self.reading || matches!(self.range, RangeState::Loading) {
            return;
        }
        if self.refs_seen != Some(refs) {
            self.refs_seen = Some(refs);
            if self.base.is_none() {
                // The first commit of a new repository.
                return self.open_repo(path, cx);
            }
            return self.read_refs(true, cx);
        }
        let shown = self.range_data().and_then(|d| d.cmp.work.as_ref()).map(|w| w.stamp);
        if shown.is_some() && stamp.is_some() && shown != stamp {
            self.load_range_with(true, cx);
        }
    }

    // ───────────────────────────── which two sides ─────────────────────────────

    pub fn on_work(&self) -> bool {
        self.compare.as_deref().is_some_and(is_work)
    }

    /// The last commit against the folder: here staged and not staged can be told apart.
    pub fn since_commit(&self) -> bool {
        self.on_work() && self.base.as_deref() == Some(HEAD)
    }

    pub fn work(&self) -> Option<&Work> {
        self.range_data()?.cmp.work.as_ref()
    }

    pub fn spec_of(&self, base: String, compare: String) -> RangeSpec {
        RangeSpec {
            base,
            compare,
            mode: self.mode,
            part: self.part,
            since: self.home.as_ref().map(|h| h.base.clone()),
            opened: self.opened.clone(),
        }
    }

    /// The two sides after `value` is chosen for one of them.
    pub fn sides_with(&self, which: Which, value: String) -> (Option<String>, Option<String>) {
        match which {
            Which::Base => (Some(value), self.compare.clone()),
            // "Last commit" only makes sense beside a folder.
            Which::Compare if self.since_commit() && !is_work(&value) => {
                let base = self.home.as_ref().map(|h| h.base.clone());
                (base.or_else(|| self.base.clone()), Some(value))
            }
            Which::Compare => (self.base.clone(), Some(value)),
        }
    }

    pub fn work_label(&self, name: &str) -> Option<String> {
        let staged = |p: Part| self.since_commit() && self.part == p;
        if name == HEAD && staged(Part::Unstaged) {
            return Some("staged".into());
        }
        if Some(name) == self.compare.as_deref() && is_work(name) && staged(Part::Staged) {
            return Some("staged".into());
        }
        match work_folder(name) {
            Some(p) => {
                let dir = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                Some(format!("not committed in {dir}"))
            }
            None if name == WORK => Some("not committed".into()),
            None if name == HEAD && self.on_work() => Some("last commit".into()),
            None => None,
        }
    }

    /// `U`: from the branch to what is not committed, and back.
    pub fn toggle_work(&mut self, cx: &mut Context<Self>) {
        if self.repo_path.is_none() || self.folders.is_empty() {
            return self.flash("This repository has no folder with files", cx);
        }
        self.close_overlays();
        self.start_open = false;
        if self.view_commit.is_some() && self.since_commit() {
            return self.leave_commit(cx);
        }
        if self.since_commit() {
            return self.leave_work(cx);
        }
        self.remember_home();
        self.base = Some(HEAD.into());
        // Already on a folder, only against a branch: stay with that folder.
        if !self.on_work() {
            self.compare = Some(WORK.into());
        }
        self.part = Part::All;
        self.load_range(cx);
    }

    pub fn remember_home(&mut self) {
        if self.on_work() {
            return;
        }
        if let (Some(base), Some(compare)) = (self.base.clone(), self.compare.clone()) {
            self.home = Some(Home { base, compare, path: self.current_range_path() });
        }
    }

    pub fn leave_work(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.home.take() else {
            return self.open_picker(Which::Compare, cx);
        };
        self.base = Some(h.base);
        self.compare = Some(h.compare);
        self.come_back = h.path;
        self.load_range(cx);
    }

    pub fn next_part(&mut self, cx: &mut Context<Self>) {
        self.part = match self.part {
            Part::All => Part::Staged,
            Part::Staged => Part::Unstaged,
            Part::Unstaged => Part::All,
        };
        self.load_range(cx);
        let say = match self.part {
            Part::All => "Everything that is not committed",
            Part::Staged => "Only what is staged: what the next commit would hold",
            Part::Unstaged => "Only what is not staged yet",
        };
        self.flash(say, cx);
    }

    /// Opens a large new folder in the list.
    pub fn open_aside(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(a) = self.work().and_then(|w| w.asides.get(i)).cloned() else { return };
        if a.why != Why::Many {
            return self.flash(format!("{}: {}", a.path, aside_note(&a)), cx);
        }
        self.opened.push(a.path);
        self.load_range_with(true, cx);
    }

    // ───────────────────────────── reading again, quietly ─────────────────────────────

    /// New data for the comparison on screen. The file, the line and the open commit stay.
    pub fn update_range(&mut self, data: RangeData, cx: &mut Context<Self>) {
        let old = self.range_data().cloned();
        let order = self.file_order();
        let commit = self.selected_commit().map(|c| c.oid);
        let news = old.as_ref().and_then(|o| news(&o.changes, &data.changes, data.cmp.work.is_some()));
        let more = old.as_ref().map(|o| data.cmp.ahead.len().saturating_sub(o.cmp.ahead.len())).unwrap_or(0);
        let elsewhere = self.view_commit.is_some() || self.active_scratch().is_some();
        let path = self.current_range_path();
        let line = self.top_line();
        let folder = |r: &ListRow| !matches!(r, ListRow::File { .. });
        let on_folder = self.selected.and_then(|i| self.rows.get(i)).is_some_and(folder);
        self.range = RangeState::Ready(Arc::new(data));
        self.rebind_tabs(true);
        self.index_marks();
        self.rebuild_rows();
        self.commit_sel = commit.and_then(|oid| {
            self.commit_rows.iter().position(|r| match r {
                CommitRow::Commit { group, idx } => self.commit(*group, *idx).is_some_and(|c| c.oid == oid),
                _ => false,
            })
        });
        if !elsewhere {
            let now = self.range_data().map(|d| (d.cmp.source, d.changes.clone()));
            let change = |p: &String| now.as_ref().and_then(|(_, c)| c.iter().find(|c| c.path == *p)).cloned();
            match (path.as_ref().and_then(change), &now) {
                (Some(change), Some((source, _))) => {
                    let target = Target { source: *source, change, commit: None, scratch: None };
                    let row = self.row_for_path(&target.change.path);
                    // Rows moved: the marked one is still the file on screen. A marked folder is left alone.
                    if row.is_some() && !on_folder {
                        self.selected = row;
                    }
                    self.renew_diff(target, line, cx);
                }
                _ => {
                    // The file is no longer changed: go on with the one after it.
                    let new = self.file_order();
                    let at = path.and_then(|p| order.iter().position(|o| *o == p)).unwrap_or(0);
                    let next = order.iter().skip(at).chain(order.iter().take(at).rev()).find(|p| new.contains(p));
                    match next.or_else(|| new.iter().find(|p| !self.is_read(p))).or_else(|| new.first()).cloned() {
                        Some(p) => self.open_path(&p, cx),
                        None => {
                            self.active_tab = None;
                            self.diff = DiffState::Empty;
                        }
                    }
                }
            }
        }
        if self.finding() && self.active_scratch().is_none() {
            self.run_find(cx);
        }
        if self.flash.is_none() {
            if more > 0 {
                self.flash(widgets::plural(more, "new commit"), cx);
            } else if let Some(n) = news {
                self.flash(n, cx);
            }
        }
        cx.notify();
    }

    /// First line on screen, by its number in the old text where it has one: that number stays
    /// when the new text is edited above it.
    fn top_line(&self) -> Option<(Option<u32>, Option<u32>)> {
        let DiffState::Ready(l) = &self.diff else { return None };
        let top = self.to_logical(self.top_visual());
        if top == 0 {
            return None;
        }
        let (old, new) = (top..l.rows.rows.len()).find_map(|r| row_line(l, r))?;
        Some(if old.is_some() { (old, None) } else { (None, new) })
    }

    fn renew_diff(&mut self, target: Target, line: Option<(Option<u32>, Option<u32>)>, cx: &mut Context<Self>) {
        if let DiffState::Ready(l) = &self.diff {
            let (a, b) = (&l.target.change, &target.change);
            if l.target.commit.is_none() && (&a.path, a.old_oid, a.new_oid) == (&b.path, b.old_oid, b.new_oid) {
                self.diff = DiffState::Ready(Arc::new(Loaded {
                    target,
                    fd: l.fd.clone(),
                    rows: l.rows.clone(),
                    hl: l.hl.clone(),
                    widest_row: l.widest_row,
                    widest_chars: l.widest_chars,
                    gutter_digits: l.gutter_digits,
                }));
                return;
            }
        }
        if line.is_some() {
            self.pending_line = line;
            self.pending_air = Some(0);
        }
        self.load_diff(target, false, cx);
    }

    /// Index of the tab that was in front, after the changes behind the tabs were renewed.
    pub fn same_tab(tabs: &[DiffTab], was: &(Option<Oid>, String)) -> Option<usize> {
        tabs.iter().position(|t| {
            t.target.scratch.is_none()
                && t.target.commit.as_ref().map(|c| c.oid) == was.0
                && t.target.change.path == was.1
        })
    }

    // ───────────────────────────── drawing ─────────────────────────────

    /// First line of the commits box: what is not committed yet.
    pub fn render_work_row(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        // Another folder is on screen: then the line is about that one.
        let shown = self.folders.iter().find(|f| Some(&f.name) == self.compare.as_ref());
        let here = shown.or(self.folders.first())?;
        let other = here.name != WORK;
        let on = self.on_work() && self.view_commit.is_none();
        let (text, color) =
            if here.clean() { ("all is committed", theme::mute()) } else { ("not committed", theme::bone()) };
        let text = if other { format!("{text} in {}", here.title) } else { text.to_string() };
        Some(
            div()
                .flex_none()
                .mt(px(12.))
                .pb(px(4.))
                .border_b_1()
                .border_color(theme::line())
                .child(
                    div()
                        .id("work")
                        .h(theme::ROW_LIST)
                        .px(theme::PAD)
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .when(on, |d| d.bg(theme::slate()))
                        .when(!on, |d| d.hover(|s| s.bg(theme::ash())))
                        .tooltip(|_, cx| {
                            cx.new(|_| widgets::Tip("What you changed since the last commit  U".into())).into()
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.view_commit.is_some() && this.since_commit() {
                                this.leave_commit(cx);
                            } else if !this.since_commit() {
                                this.toggle_work(cx);
                            }
                        }))
                        .child(div().flex_none().size(px(9.)).rounded_full().border_2().border_color(theme::frost()))
                        .child(el().flex_1().text_color(color).font_weight(FontWeight::MEDIUM).child(one(text)))
                        .when(!here.clean(), |d| {
                            d.child(div().flex_none().text_color(theme::mute()).child(work_size(here)))
                        })
                        .child(div().flex_none().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("U")),
                )
                .into_any_element(),
        )
    }
}

/// What to say when a folder was read again.
fn news(old: &[Change], new: &[Change], folder: bool) -> Option<String> {
    if !folder {
        return None;
    }
    let was: HashMap<&str, _> = old.iter().map(|c| (c.path.as_str(), (c.old_oid, c.new_oid))).collect();
    let is: HashMap<&str, _> = new.iter().map(|c| (c.path.as_str(), (c.old_oid, c.new_oid))).collect();
    let saved: Vec<&str> = is.iter().filter(|(p, c)| was.get(*p) != Some(c)).map(|(p, _)| *p).collect();
    let gone: Vec<&str> = was.keys().filter(|p| !is.contains_key(*p)).copied().collect();
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    match (saved.as_slice(), gone.as_slice()) {
        ([], []) => None,
        ([p], []) => Some(format!("{} was saved", name(p))),
        ([], [p]) => Some(format!("{} is no longer changed", name(p))),
        ([], _) => Some(format!("{} files are no longer changed", gone.len())),
        _ => Some(format!("{} files were saved", saved.len())),
    }
}
