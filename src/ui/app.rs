//! Root view: state, background jobs, and action handlers. Rendering lives in
//! frame.rs (top and bottom line) / sidebar.rs / diff_view.rs / sheet.rs.

use super::state::Persisted;
use super::view_list::Part;
use super::*;
use crate::diff::{self, Layout, Rows};
use crate::git::work::{is_work, HEAD, WORK};
use crate::git::{
    short_sha, Change, ChangeStatus, CommitInfo, Comparison, DiffBody, DiffOptions, DiffSource, FileDiff, RangeMode,
    RefInfo, RefKind, Repo,
};
use crate::highlight::{self, LineSpans};
use crate::theme;
use git2::Oid;
use gpui::{
    div, prelude::*, px, ClipboardItem, Context, FocusHandle, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent,
    PathPromptOptions, ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The box the arrow keys work in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Files,
    Commits,
    Diff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Base,
    Compare,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Ahead,
    Behind,
}

pub struct RangeData {
    pub cmp: Comparison,
    pub changes: Arc<Vec<Change>>,
    pub additions: u64,
    pub deletions: u64,
}

pub enum RangeState {
    Idle,
    Loading,
    Ready(Arc<RangeData>),
    Error(String),
}

/// Row of the files box.
#[derive(Debug, Clone)]
pub enum ListRow {
    Dir {
        path: String,
        name: String,
        depth: usize,
        collapsed: bool,
        files: usize,
    },
    File {
        change: usize,
        depth: usize,
    },
    /// Lock files and build output, together at the end.
    Quiet {
        count: usize,
        open: bool,
    },
    /// Changed but not read: a very large new folder, a very large file.
    Aside(usize),
    Notice(SharedString),
}

/// Row of the commits box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitRow {
    Commit {
        group: Group,
        idx: usize,
    },
    /// Heading above the commits that are only in base.
    OnlyInBase,
    Empty,
}

/// One commit's own changes, shown in place of the whole range.
pub struct CommitView {
    pub info: CommitInfo,
    pub source: Option<DiffSource>,
    pub changes: Option<Arc<Vec<Change>>>,
    pub error: Option<String>,
}

/// What the diff pane is showing.
#[derive(Clone)]
pub struct Target {
    pub source: DiffSource,
    pub change: Change,
    pub commit: Option<CommitInfo>,
    pub scratch: Option<Arc<Scratch>>,
}

impl Target {
    pub fn key(&self) -> String {
        if let Some(s) = &self.scratch {
            return format!("scratch:{}", s.id);
        }
        // A merge often holds exactly what the commit it merges holds: two commits, two keys.
        let commit = self.commit.as_ref().map(|c| c.oid.to_string()).unwrap_or_default();
        format!("{:?}:{:?}:{commit}:{}", self.source.old, self.source.new, self.change.path)
    }

    /// A scratch target, i.e. a plain two-buffer diff outside git.
    pub fn scratch(scratch: Scratch) -> Self {
        let change = scratch.change();
        Target {
            source: DiffSource { old: None, new: Oid::ZERO_SHA1 },
            change,
            commit: None,
            scratch: Some(Arc::new(scratch)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// One side of a scratch diff that came from a file.
#[derive(Clone)]
pub struct ScratchSide {
    pub path: PathBuf,
    pub file: Arc<crate::text_file::TextFile>,
}

impl ScratchSide {
    fn short_name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
    }
}

/// Plain diff of two texts (typed, pasted or files), independent of any repository.
/// `left` / `right` are the initial contents; while open, the live editors own the text.
#[derive(Clone)]
pub struct Scratch {
    pub id: u64,
    pub left: Option<ScratchSide>,
    pub right: Option<ScratchSide>,
}

impl Scratch {
    pub fn title(&self) -> String {
        match (&self.left, &self.right) {
            (Some(l), Some(r)) => {
                format!("{} → {}", l.short_name(), r.short_name())
            }
            _ => "new compare".into(),
        }
    }
    fn change(&self) -> Change {
        Change {
            status: ChangeStatus::Modified,
            path: self.title(),
            old_path: None,
            old_oid: None,
            new_oid: None,
            old_mode: 0,
            new_mode: 0,
            similarity: None,
            binary: false,
            additions: None,
            deletions: None,
        }
    }
}

pub struct Loaded {
    pub target: Target,
    pub fd: Arc<FileDiff>,
    pub rows: Arc<Rows>,
    pub hl: Option<Arc<Vec<LineSpans>>>,
    /// Row with the longest text, used for horizontal sizing.
    pub widest_row: Option<usize>,
    /// Longest line on screen, in chars (sizes split halves for horizontal scroll).
    pub widest_chars: usize,
    pub gutter_digits: usize,
}

pub enum DiffState {
    Empty,
    Loading { target: Target, prev: Option<Arc<Loaded>>, since: Instant },
    Ready(Arc<Loaded>),
    Error { target: Target, message: String },
}

/// One entry in the ref picker.
#[derive(Debug, Clone, PartialEq)]
pub enum PickItem {
    /// What is not committed in one of the folders.
    Folder(usize),
    Ref(usize),
    Commit(usize),
    /// Free-form revision typed by the user (SHA, `HEAD~3`, …); validated on load.
    Raw(String),
}

/// What a Base/Compare value points at, for display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefLook {
    Branch,
    Remote,
    Tag,
    Commit,
    Rev,
}

pub struct Described {
    pub look: RefLook,
    /// Branch/tag name, or short SHA for commits.
    pub name: String,
    /// Commit subject when the value is a commit.
    pub subject: Option<String>,
    pub sha: Option<String>,
}

/// An open diff tab. The active tab's live state is `Kerf::diff`; others keep a cached copy.
pub struct DiffTab {
    pub target: Target,
    pub cached: Option<Arc<Loaded>>,
    pub scroll: UniformListScrollHandle,
    /// Preview tabs (italic) are replaced by the next file opened; pinned tabs stay.
    pub pinned: bool,
}

pub struct Picker {
    pub which: Which,
    pub query: String,
    pub selected: usize,
}

/// Where typed letters go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    None,
    Filter,
    Find,
    Picker,
    Command,
    /// Repository list search.
    RepoMenu,
    /// View list: letters switch the part they stand for.
    View,
}

pub struct Kerf {
    pub focus: FocusHandle,
    pub font: SharedString,
    pub persisted: Persisted,

    pub repo_path: Option<PathBuf>,
    pub repo_name: String,
    pub repo_error: Option<String>,
    pub repo_loading: bool,
    pub refs: Arc<Vec<RefInfo>>,
    pub commits: Arc<Vec<CommitInfo>>,
    pub base: Option<String>,
    pub compare: Option<String>,
    pub mode: RangeMode,

    // Not committed yet (work.rs)
    pub part: crate::git::work::Part,
    /// Folders of this repository, the open one first.
    pub folders: Arc<Vec<crate::git::work::Folder>>,
    pub home: Option<super::work::Home>,
    /// File to open when the branch is back on screen.
    pub come_back: Option<String>,
    /// Large new folders the user opened.
    pub opened: Vec<String>,
    pub refs_seen: Option<u64>,
    /// The comparison on screen is being read again.
    pub reading: bool,
    /// Start page: files not committed, per repository.
    pub unsaved: HashMap<PathBuf, usize>,

    pub range: RangeState,
    range_gen: u64,
    range_task: Option<Task<()>>,

    pub pane: Pane,
    pub tree: bool,
    pub filter: String,
    pub input: Input,
    pub collapsed_dirs: HashSet<String>,
    pub rows: Vec<ListRow>,
    pub selected: Option<usize>,
    pub list_scroll: UniformListScrollHandle,
    pub commit_rows: Vec<CommitRow>,
    pub commit_sel: Option<usize>,
    pub commit_scroll: UniformListScrollHandle,
    /// A commit is open: the files box and the diff show only its changes.
    pub view_commit: Option<CommitView>,
    /// File to go back to when the commit closes.
    back_to: Option<String>,
    commit_task: Option<Task<()>>,

    // Review (review.rs)
    pub marks: super::review::Marks,
    pub read: HashMap<String, super::review::Read>,
    pub undo: Vec<super::review::Undo>,
    /// Files shown as "only what is new since I read it".
    pub since: HashSet<String>,

    pub find: super::find::Find,
    /// Only the code of one file.
    pub focus_mode: bool,
    /// The start page is open over a repository (`q`).
    pub start_open: bool,
    pub start_sel: usize,

    pub diff: DiffState,
    diff_gen: u64,
    diff_task: Option<Task<()>>,
    hl_task: Option<Task<()>>,
    pub layout: Layout,
    pub ignore_ws: bool,
    pub forced: HashSet<String>,
    pub shown_generated: HashSet<String>,
    pub full_context: HashSet<String>,
    pub diff_scroll: UniformListScrollHandle,
    pub tabs: Vec<DiffTab>,
    pub active_tab: Option<usize>,
    /// Set by double-click / Enter so the next opened file gets a pinned tab.
    pub pin_next: bool,
    pub info_open: bool,
    /// Soft-wrap long lines in the diff; layout cache keyed by (rows ptr, cols).
    pub wrap: bool,
    pub wrap_cache: Option<(usize, usize, Arc<crate::diff::Wrapped>)>,
    /// Logical row to scroll to once the next layout exists (after toggling wrap).
    pub pending_top_row: Option<usize>,
    /// Line (old number, new number) to bring on screen, and how many rows to leave above it.
    pub pending_line: Option<(Option<u32>, Option<u32>)>,
    pub pending_air: Option<usize>,
    /// Land on the first (`true`) or last change of the file being opened.
    pending_land: Option<bool>,
    /// The change `n` / `p` stand on; forgotten when the user scrolls away.
    pub chg: Option<usize>,
    /// Horizontal text offset in diffs (gutters stay fixed), its max, and bottom bar
    /// geometry `(track, thumb)`; active bar drag grab offset.
    pub hscroll: f32,
    pub hscroll_max: f32,
    pub hbar: (f32, f32),
    pub hbar_drag: Option<f32>,
    /// The open commit message: whose it is, how far it is scrolled, its box and its whole text.
    pub message: super::message::Message,
    /// Split view divider position (0.2–0.8 of the width) and drag state.
    pub split_ratio: f32,
    pub split_drag: bool,
    /// On-screen bounds of the diff rows area.
    pub diff_area: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub shortcuts_open: bool,
    pub scratch_seq: u64,
    /// Editors per plain diff (scratch id).
    pub editors: HashMap<u64, super::scratch::EditorPair>,
    /// Typed texts just taken off the start page; `u` brings them back.
    pub dropped: Option<(u64, super::scratch::EditorPair)>,
    /// For the compare that opens next: its old text, and a file that was not there.
    pub pasted: Option<String>,
    pub missing: Option<super::scratch::Missing>,
    /// This frame: the keyboard goes into one of the two texts.
    pub typing: bool,
    pub typing_in: Option<gpui::EntityId>,
    /// The file of the review last on screen (commit, path), to come back to from a compare.
    last_review: Option<(Option<Oid>, String)>,

    pub picker: Option<Picker>,
    pub preview: Option<super::sheet::Preview>,
    pub preview_task: Option<Task<()>>,
    pub repo_menu_open: bool,
    pub repo_query: String,
    pub repo_sel: usize,
    pub command_query: String,
    pub command_sel: usize,
    /// View list (`,`): switches for every optional part.
    pub view_open: bool,
    pub view_sel: usize,
    pub sheet_scroll: gpui::ScrollHandle,
    pub sidebar_w: f32,
    /// This frame: width of the lists (0 when hidden), and is it focus mode.
    pub side_px: f32,
    pub focused: bool,
    pub win_w: f32,
    /// On-screen bounds of the two lists, to give them whole rows.
    pub files_area: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub commits_area: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    pub resizing: bool,
    pub scroll_drag: Option<super::scrollbar::Drag>,
    /// Message in the bottom line; `true` when `u` takes the last step back.
    pub flash: Option<(SharedString, bool)>,
    flash_task: Option<Task<()>>,
}

impl Kerf {
    pub fn new(launch: super::Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let persisted = Persisted::load();
        let names = window.text_system().all_font_names();
        let font =
            theme::FONT_CANDIDATES.iter().find(|c| names.iter().any(|n| n == *c)).copied().unwrap_or(fallback_font());
        theme::set_font(font);
        let font_id = window.text_system().resolve_font(&gpui::font(font));
        if let Ok(size) = window.text_system().advance(font_id, theme::TEXT_CODE, 'm') {
            theme::set_char_w(size.width.into());
        }
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut this = Self {
            focus,
            font: font.into(),
            layout: if persisted.split { Layout::Split } else { Layout::Unified },
            ignore_ws: persisted.ignore_ws,
            tree: persisted.tree,
            sidebar_w: persisted.sidebar_w.unwrap_or(theme::SIDEBAR_W).max(theme::SIDEBAR_MIN),
            persisted,
            repo_path: None,
            repo_name: String::new(),
            repo_error: None,
            repo_loading: false,
            refs: Arc::new(Vec::new()),
            commits: Arc::new(Vec::new()),
            base: None,
            compare: None,
            mode: RangeMode::PrMerge,
            part: Default::default(),
            folders: Default::default(),
            home: None,
            come_back: None,
            opened: Vec::new(),
            refs_seen: None,
            reading: false,
            unsaved: HashMap::new(),
            range: RangeState::Idle,
            range_gen: 0,
            range_task: None,
            pane: Pane::Files,
            filter: String::new(),
            input: Input::None,
            collapsed_dirs: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            list_scroll: UniformListScrollHandle::new(),
            commit_rows: Vec::new(),
            commit_sel: None,
            commit_scroll: UniformListScrollHandle::new(),
            view_commit: None,
            back_to: None,
            commit_task: None,
            marks: Default::default(),
            read: HashMap::new(),
            undo: Vec::new(),
            since: HashSet::new(),
            find: Default::default(),
            focus_mode: false,
            start_open: false,
            start_sel: 0,
            diff: DiffState::Empty,
            diff_gen: 0,
            diff_task: None,
            hl_task: None,
            forced: HashSet::new(),
            shown_generated: HashSet::new(),
            full_context: HashSet::new(),
            diff_scroll: UniformListScrollHandle::new(),
            tabs: Vec::new(),
            active_tab: None,
            pin_next: false,
            info_open: false,
            wrap: false,
            wrap_cache: None,
            pending_top_row: None,
            pending_line: None,
            pending_air: None,
            pending_land: None,
            chg: None,
            hscroll: 0.,
            hscroll_max: 0.,
            hbar: (0., 0.),
            hbar_drag: None,
            message: Default::default(),
            split_ratio: 0.5,
            split_drag: false,
            diff_area: Default::default(),
            shortcuts_open: false,
            scratch_seq: 0,
            editors: HashMap::new(),
            dropped: None,
            pasted: None,
            missing: None,
            typing: false,
            typing_in: None,
            last_review: None,
            picker: None,
            preview: None,
            preview_task: None,
            repo_menu_open: false,
            repo_query: String::new(),
            repo_sel: 0,
            command_query: String::new(),
            command_sel: 0,
            view_open: false,
            view_sel: 0,
            sheet_scroll: Default::default(),
            side_px: 0.,
            focused: false,
            win_w: 0.,
            files_area: Default::default(),
            commits_area: Default::default(),
            resizing: false,
            scroll_drag: None,
            flash: None,
            flash_task: None,
        };
        this.wrap = this.persisted.wrap;
        Self::start_pulse(cx);
        this.split_ratio = this.persisted.split_ratio.unwrap_or(0.5).clamp(0.2, 0.8);
        match launch {
            super::Launch::Files(a, b) => this.open_files_diff(a, b, cx),
            super::Launch::Repo(p) => this.open_repo(p, cx),
            super::Launch::Named(files, missing) => this.open_named(files, missing, cx),
            super::Launch::Say(text) => this.flash(text, cx),
            super::Launch::Empty => {}
            super::Launch::Default => {
                if let Some(p) = this.persisted.last_repo.clone() {
                    this.open_repo(p, cx);
                }
            }
        }
        this
    }

    // ───────────────────────────── repo ─────────────────────────────

    pub fn prompt_open(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Repository".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    this.update(cx, |this, cx| this.open_repo(p, cx)).ok();
                }
            }
        })
        .detach();
    }

    pub fn open_repo(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.repo_loading = true;
        self.repo_error = None;
        let remembered = self.persisted.ranges.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let repo = Repo::open(&path)?;
                    let refs = repo.refs()?;
                    let commits = repo.recent_commits(RECENT_COMMITS)?;
                    let root = super::state::clean_path(repo.root());
                    let key = root.display().to_string();
                    let range = remembered
                        .get(&key)
                        .filter(|(b, c)| repo.resolve(b).is_ok() && repo.resolve(c).is_ok())
                        .cloned()
                        .or_else(|| repo.default_range(&refs));
                    let folders = repo.folders(&[]).into_iter().map(|f| f.0).collect::<Vec<_>>();
                    let seen = repo.refs_state();
                    // Nothing to compare between branches: show what is not committed instead.
                    let range = range.map(|(b, c)| match folders.first() {
                        Some(f) if b == c && !f.clean() => (HEAD.to_string(), WORK.to_string()),
                        _ => (b, c),
                    });
                    anyhow::Ok((root, repo.name(), refs, commits, range, repo.is_empty(), folders, seen))
                })
                .await;
            this.update(cx, |this, cx| {
                this.repo_loading = false;
                match result {
                    Ok((root, name, refs, commits, range, empty, folders, seen)) => {
                        this.commits = Arc::new(commits);
                        this.persisted.push_recent(root.clone());
                        this.persisted.save();
                        this.start_open = false;
                        this.repo_path = Some(root);
                        this.repo_name = name;
                        this.refs = Arc::new(refs);
                        this.reset_view();
                        this.folders = Arc::new(folders);
                        this.refs_seen = Some(seen);
                        if empty {
                            this.repo_error = Some("No commits yet".into());
                        }
                        if let Some((b, c)) = range {
                            this.base = Some(b);
                            this.compare = Some(c);
                        } else {
                            this.base = None;
                            this.compare = None;
                        }
                        this.load_marks();
                        this.load_range(cx);
                    }
                    Err(e) => this.repo_error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        });
        self.range_task = Some(task);
        cx.notify();
    }

    fn reset_view(&mut self) {
        // Compares belong to no repository: they stay.
        self.tabs.retain(|t| t.target.scratch.is_some());
        self.last_review = None;
        self.active_tab = None;
        self.range = RangeState::Idle;
        self.diff = DiffState::Empty;
        self.view_commit = None;
        self.back_to = None;
        self.part = Default::default();
        self.folders = Default::default();
        self.home = None;
        self.come_back = None;
        self.opened.clear();
        self.marks = Default::default();
        self.read.clear();
        self.undo.clear();
        self.since.clear();
        self.find = Default::default();
        self.collapsed_dirs.clear();
        self.selected = None;
        self.filter.clear();
        self.rows.clear();
        self.commit_rows.clear();
        self.commit_sel = None;
        self.pane = Pane::Files;
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.repo_path.is_some() {
            self.read_refs(false, cx);
            self.flash("Refreshed", cx);
        }
    }

    /// Branches and commits again, then the comparison. `quiet`: what is on screen stays.
    pub fn read_refs(&mut self, quiet: bool, cx: &mut Context<Self>) {
        let Some(path) = self.repo_path.clone() else { return };
        let task = cx.spawn(async move |this, cx| {
            let refs = cx
                .background_executor()
                .spawn(async move {
                    let r = Repo::open(&path)?;
                    anyhow::Ok((r.refs()?, r.recent_commits(RECENT_COMMITS)?))
                })
                .await;
            this.update(cx, |this, cx| {
                if let Ok((refs, commits)) = refs {
                    this.refs = Arc::new(refs);
                    this.commits = Arc::new(commits);
                }
                this.load_range_with(quiet, cx);
            })
            .ok();
        });
        self.range_task = Some(task);
        self.reading = quiet;
    }

    // ───────────────────────────── range ─────────────────────────────

    pub fn load_range(&mut self, cx: &mut Context<Self>) {
        self.load_range_with(false, cx);
    }

    pub fn load_range_with(&mut self, quiet: bool, cx: &mut Context<Self>) {
        // Nothing on screen to keep.
        let quiet = quiet && self.range_data().is_some();
        self.reading = quiet;
        let (Some(path), Some(base), Some(compare)) = (self.repo_path.clone(), self.base.clone(), self.compare.clone())
        else {
            self.range = RangeState::Idle;
            self.rebuild_rows();
            cx.notify();
            return;
        };
        // Opening the repository again starts with its branch.
        if let Some(p) = self.repo_path.as_ref().filter(|_| !is_work(&compare)) {
            self.persisted.ranges.insert(p.display().to_string(), (base.clone(), compare.clone()));
            self.persisted.save();
        }
        self.range_gen += 1;
        let generation = self.range_gen;
        let spec = self.spec_of(base, compare);
        if !quiet {
            self.range = RangeState::Loading;
            self.rebuild_rows();
        }
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let repo = Repo::open(&path)?;
                    let cmp = repo.compare(&spec)?;
                    let changes = repo.changes(cmp.source)?;
                    let additions = changes.iter().filter_map(|c| c.additions).map(u64::from).sum();
                    let deletions = changes.iter().filter_map(|c| c.deletions).map(u64::from).sum();
                    anyhow::Ok(RangeData { cmp, changes: Arc::new(changes), additions, deletions })
                })
                .await;
            this.update(cx, |this, cx| {
                if this.range_gen != generation {
                    return;
                }
                this.reading = false;
                let result = match result {
                    Ok(data) if quiet => return this.update_range(data, cx),
                    r => r,
                };
                let back = this.come_back.take();
                let prev_target = this.current_target().map(|t| t.change.path.clone());
                this.range = match result {
                    Ok(data) => RangeState::Ready(Arc::new(data)),
                    Err(e) => RangeState::Error(e.to_string()),
                };
                this.rebind_tabs(false);
                this.view_commit = None;
                this.commit_sel = None;
                this.index_marks();
                this.rebuild_rows();
                if this.finding() {
                    this.run_find(cx);
                }
                this.commit_scroll.scroll_to_item(0, ScrollStrategy::Top);
                // A plain diff in front stays in front.
                let writing = this.active_scratch().is_some();
                // Keep the same file open across refreshes when it still exists, else start
                // with the first one that is not read yet.
                let order = this.file_order();
                let open = back
                    .filter(|p| order.contains(p))
                    .or_else(|| prev_target.filter(|p| order.contains(p)))
                    .or_else(|| order.iter().find(|p| !this.is_read(p)).cloned())
                    .or_else(|| order.first().cloned());
                match open {
                    Some(p) if !writing => this.open_path(&p, cx),
                    _ => match this.active_tab {
                        Some(a) => {
                            this.active_tab = None;
                            this.activate_tab(a, cx);
                        }
                        None => this.diff = DiffState::Empty,
                    },
                }
                cx.notify();
            })
            .ok();
        });
        self.range_task = Some(task);
        cx.notify();
    }

    pub fn range_data(&self) -> Option<&Arc<RangeData>> {
        match &self.range {
            RangeState::Ready(d) => Some(d),
            _ => None,
        }
    }

    pub fn set_ref(&mut self, which: Which, name: String, cx: &mut Context<Self>) {
        if is_work(&name) {
            self.remember_home();
        }
        (self.base, self.compare) = self.sides_with(which, name);
        if !self.on_work() {
            self.home = None;
        }
        self.load_range(cx);
    }

    pub fn swap(&mut self, cx: &mut Context<Self>) {
        if self.on_work() {
            return self.flash("What is not committed is always the new side", cx);
        }
        std::mem::swap(&mut self.base, &mut self.compare);
        self.load_range(cx);
    }

    pub fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        if self.since_commit() {
            return self.next_part(cx);
        }
        if self.range_data().is_some_and(|d| d.cmp.unrelated()) {
            return;
        }
        self.mode = match self.mode {
            RangeMode::PrMerge => RangeMode::Compare,
            RangeMode::Compare => RangeMode::PrMerge,
        };
        self.load_range(cx);
        self.flash(
            match self.mode {
                RangeMode::PrMerge => "Only what compare added since they split",
                RangeMode::Compare => "Everything that differs between the two tips",
            },
            cx,
        );
    }

    // ───────────────────────────── sidebar rows ─────────────────────────────

    /// What the files box lists: the open commit's changes, or the whole range.
    pub fn view_changes(&self) -> Option<(DiffSource, Arc<Vec<Change>>)> {
        match &self.view_commit {
            Some(v) => Some((v.source?, v.changes.clone()?)),
            None => self.range_data().map(|d| (d.cmp.source, d.changes.clone())),
        }
    }

    pub fn rebuild_rows(&mut self) {
        let prev = self.selected.and_then(|i| self.rows.get(i)).map(row_identity);
        self.rows = self.file_rows();
        self.selected = prev.and_then(|id| self.rows.iter().position(|r| row_identity(r) == id));
        let prev = self.commit_sel.and_then(|i| self.commit_rows.get(i)).copied();
        self.commit_rows = self.build_commit_rows();
        self.commit_sel = prev.and_then(|p| self.commit_rows.iter().position(|r| *r == p));
    }

    fn file_matches(&self, c: &Change) -> bool {
        let q = self.filter.to_lowercase();
        q.is_empty()
            || c.path.to_lowercase().contains(&q)
            || c.old_path.as_ref().is_some_and(|o| o.to_lowercase().contains(&q))
    }

    fn file_rows(&self) -> Vec<ListRow> {
        if let Some(v) = self.view_commit.as_ref().filter(|v| v.changes.is_none()) {
            return vec![ListRow::Notice(v.error.clone().map(Into::into).unwrap_or_else(|| "Loading…".into()))];
        }
        let Some((_, changes)) = self.view_changes() else { return Vec::new() };
        let identical = self.view_commit.is_none() && self.range_data().is_some_and(|d| d.cmp.identical());
        let work = self.work().filter(|_| self.view_commit.is_none());
        let asides = work.map(|w| w.asides.len()).filter(|_| self.filter.is_empty()).unwrap_or(0);
        if changes.is_empty() && asides > 0 {
            return (0..asides).map(ListRow::Aside).collect();
        }
        if changes.is_empty() {
            let why = if identical { "Same commit on both sides" } else { "No file changed" };
            return vec![ListRow::Notice(why.into())];
        }
        let open = self.current_target().map(|t| t.change.path.as_str());
        let hidden = |c: &Change| {
            self.persisted.hide.reviewed
                && self.view_commit.is_none()
                && self.is_read(&c.path)
                && Some(c.path.as_str()) != open
        };
        let shown: Vec<usize> =
            (0..changes.len()).filter(|&i| self.file_matches(&changes[i]) && !hidden(&changes[i])).collect();
        if shown.is_empty() {
            return vec![ListRow::Notice(if self.filter.is_empty() {
                "All files reviewed".into()
            } else {
                format!("No file matches “{}”", self.filter).into()
            })];
        }
        let (quiet, files): (Vec<usize>, Vec<usize>) = shown.into_iter().partition(|&i| changes[i].is_generated());
        let mut rows = if self.tree && self.filter.is_empty() {
            tree_rows(&changes, &files, &self.collapsed_dirs)
        } else {
            files.into_iter().map(|change| ListRow::File { change, depth: 0 }).collect()
        };
        if !quiet.is_empty() {
            let open = !self.persisted.hide.quiet || !self.filter.is_empty();
            rows.push(ListRow::Quiet { count: quiet.len(), open });
            if open {
                rows.extend(quiet.into_iter().map(|change| ListRow::File { change, depth: 0 }));
            }
        }
        rows.extend((0..asides).map(ListRow::Aside));
        rows
    }

    /// Paths in the order the list shows them, folded or not. Generated files are left out,
    /// unless nothing else changed.
    pub fn file_order(&self) -> Vec<String> {
        let Some((_, changes)) = self.view_changes() else { return Vec::new() };
        let shown = |quiet: bool| -> Vec<usize> {
            (0..changes.len())
                .filter(|&i| self.file_matches(&changes[i]) && changes[i].is_generated() == quiet)
                .collect()
        };
        let mut list = shown(false);
        if list.is_empty() {
            list = shown(true);
        }
        if self.tree && self.filter.is_empty() {
            list = tree_rows(&changes, &list, &HashSet::new())
                .into_iter()
                .filter_map(|r| match r {
                    ListRow::File { change, .. } => Some(change),
                    _ => None,
                })
                .collect();
        }
        list.into_iter().map(|i| changes[i].path.clone()).collect()
    }

    fn build_commit_rows(&self) -> Vec<CommitRow> {
        let Some(data) = self.range_data() else { return Vec::new() };
        let mut rows = Vec::new();
        for (group, n) in [(Group::Ahead, data.cmp.ahead.len()), (Group::Behind, data.cmp.behind.len())] {
            if group == Group::Behind && n > 0 {
                rows.push(CommitRow::OnlyInBase);
            }
            if group == Group::Ahead && n == 0 {
                rows.push(CommitRow::Empty);
            }
            // git lists newest first.
            let commit = |idx| CommitRow::Commit { group, idx };
            if self.persisted.newest_first {
                rows.extend((0..n).map(commit));
            } else {
                rows.extend((0..n).rev().map(commit));
            }
        }
        rows
    }

    pub fn toggle_order(&mut self, cx: &mut Context<Self>) {
        self.persisted.newest_first = !self.persisted.newest_first;
        self.persisted.save();
        self.rebuild_rows();
        cx.notify();
    }

    pub fn row_for_path(&self, path: &str) -> Option<usize> {
        let (_, changes) = self.view_changes()?;
        self.rows.iter().position(|r| match r {
            ListRow::File { change, .. } => changes.get(*change).is_some_and(|c| c.path == path),
            _ => false,
        })
    }

    pub fn commit(&self, group: Group, idx: usize) -> Option<&CommitInfo> {
        let d = self.range_data()?;
        match group {
            Group::Ahead => d.cmp.ahead.get(idx),
            Group::Behind => d.cmp.behind.get(idx),
        }
    }

    pub fn selected_commit(&self) -> Option<&CommitInfo> {
        match self.commit_sel.and_then(|i| self.commit_rows.get(i))? {
            CommitRow::Commit { group, idx } => self.commit(*group, *idx),
            _ => None,
        }
    }

    /// Path of the range file on screen (not a commit's file, not a plain diff).
    pub fn current_range_path(&self) -> Option<String> {
        self.current_target().filter(|t| t.commit.is_none() && t.scratch.is_none()).map(|t| t.change.path.clone())
    }

    fn reveal_row(&self, ix: usize) {
        self.list_scroll.scroll_to_item(ix, ScrollStrategy::Center);
    }

    pub fn select_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else { return };
        match row {
            ListRow::Notice(_) => return,
            ListRow::File { change, .. } => {
                if let Some((source, changes)) = self.view_changes() {
                    let commit = self.view_commit.as_ref().map(|v| v.info.clone());
                    self.selected = Some(ix);
                    self.show(Target { source, change: changes[change].clone(), commit, scratch: None }, cx);
                }
            }
            ListRow::Dir { .. } | ListRow::Quiet { .. } | ListRow::Aside(_) => {}
        }
        self.selected = Some(ix);
        self.reveal_row(ix);
        cx.notify();
    }

    /// Opens a file of the current view by path, unfolding whatever hides it in the list.
    pub fn open_path(&mut self, path: &str, cx: &mut Context<Self>) {
        let Some((source, changes)) = self.view_changes() else { return };
        let Some(change) = changes.iter().find(|c| c.path == path).cloned() else { return };
        self.start_open = false;
        self.collapsed_dirs.retain(|d| !path.starts_with(&format!("{d}/")));
        let commit = self.view_commit.as_ref().map(|v| v.info.clone());
        self.show(Target { source, change, commit, scratch: None }, cx);
        self.rebuild_rows();
        self.selected = self.row_for_path(path);
        if let Some(ix) = self.selected {
            self.reveal_row(ix);
        }
        cx.notify();
    }

    // ───────────────────────────── commits ─────────────────────────────

    pub fn select_commit_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.flash = None;
        let Some(CommitRow::Commit { group, idx }) = self.commit_rows.get(ix).copied() else { return };
        let Some(c) = self.commit(group, idx).cloned() else { return };
        self.commit_sel = Some(ix);
        self.commit_scroll.scroll_to_item(ix, ScrollStrategy::Center);
        self.start_open = false;
        if self.view_commit.as_ref().map(|v| v.info.oid) != Some(c.oid) {
            self.load_commit(c, true, cx);
        }
        cx.notify();
    }

    fn load_commit(&mut self, info: CommitInfo, show_first: bool, cx: &mut Context<Self>) {
        let Some(path) = self.repo_path.clone() else { return };
        if self.view_commit.is_none() && show_first {
            self.back_to = self.current_range_path();
        }
        let oid = info.oid;
        self.commit_sel = self.commit_rows.iter().position(|r| match r {
            CommitRow::Commit { group, idx } => self.commit(*group, *idx).is_some_and(|c| c.oid == oid),
            _ => false,
        });
        self.view_commit = Some(CommitView { info, source: None, changes: None, error: None });
        self.rebuild_rows();
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { Repo::open(&path)?.commit_changes(oid) }).await;
            this.update(cx, |this, cx| {
                let Some(v) = this.view_commit.as_mut().filter(|v| v.info.oid == oid) else { return };
                match result {
                    Ok((src, changes)) => {
                        v.source = Some(src);
                        v.changes = Some(Arc::new(changes));
                    }
                    Err(e) => v.error = Some(e.to_string()),
                }
                this.rebuild_rows();
                if show_first {
                    match this.file_order().first().cloned() {
                        Some(p) => this.open_path(&p, cx),
                        // A commit without files: its message is all there is.
                        None => this.diff = DiffState::Empty,
                    }
                } else {
                    this.sync_selection_to_tab(cx);
                }
                cx.notify();
            })
            .ok();
        });
        self.commit_task = Some(task);
        cx.notify();
    }

    /// Back from one commit to all changes, on the file that was open before.
    pub fn leave_commit(&mut self, cx: &mut Context<Self>) {
        self.flash = None;
        if self.view_commit.take().is_none() {
            return;
        }
        self.commit_task = None;
        self.filter.clear();
        self.rebuild_rows();
        let order = self.file_order();
        let back = self.back_to.take().filter(|p| order.contains(p)).or_else(|| order.first().cloned());
        match back {
            Some(p) => self.open_path(&p, cx),
            None => self.diff = DiffState::Empty,
        }
        self.pane = Pane::Files;
        cx.notify();
    }

    // ───────────────────────────── moving ─────────────────────────────

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let step = delta.signum();
        if self.focus_mode || self.pane == Pane::Diff {
            return self.nudge(step * 3, cx);
        }
        let next = |from: Option<usize>, len: usize, ok: &dyn Fn(usize) -> bool| -> Option<usize> {
            let mut ix = from.map(|s| s as isize).unwrap_or(if step > 0 { -1 } else { len as isize });
            loop {
                ix += step;
                if ix < 0 || ix >= len as isize {
                    return None;
                }
                if ok(ix as usize) {
                    return Some(ix as usize);
                }
            }
        };
        if self.pane == Pane::Commits {
            let rows = &self.commit_rows;
            let to = next(self.commit_sel, rows.len(), &|i| matches!(rows[i], CommitRow::Commit { .. }));
            if let Some(i) = to {
                self.select_commit_row(i, cx);
            }
            return;
        }
        let rows = &self.rows;
        let to = next(self.selected, rows.len(), &|i| !matches!(rows[i], ListRow::Notice(_)));
        if let Some(i) = to {
            self.select_row(i, cx);
        }
    }

    /// Next / previous file. `false` when there is none.
    fn step_file(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let here = self.current_target().map(|t| t.change.path.clone());
        let hide = self.persisted.hide.reviewed && self.view_commit.is_none();
        let order: Vec<String> =
            self.file_order().into_iter().filter(|p| !hide || !self.is_read(p) || Some(p) == here.as_ref()).collect();
        let at = here.and_then(|h| order.iter().position(|p| *p == h));
        let next = match (at, forward) {
            (Some(i), true) => i + 1,
            (Some(i), false) => match i.checked_sub(1) {
                Some(i) => i,
                None => return false,
            },
            (None, _) => 0,
        };
        let Some(p) = order.get(next).cloned() else { return false };
        self.open_path(&p, cx);
        true
    }

    pub fn toggle_row(&mut self, expand: Option<bool>, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        match self.rows.get(ix).cloned() {
            Some(ListRow::Dir { path, collapsed, .. }) => {
                if expand.unwrap_or(collapsed) {
                    self.collapsed_dirs.remove(&path);
                } else {
                    self.collapsed_dirs.insert(path);
                }
                self.rebuild_rows();
            }
            Some(ListRow::Quiet { open, .. }) => {
                self.persisted.hide.quiet = !expand.unwrap_or(!open);
                self.persisted.save();
                self.rebuild_rows();
            }
            Some(ListRow::Aside(i)) if expand != Some(false) => return self.open_aside(i, cx),
            Some(ListRow::File { .. }) if expand == Some(false) => {
                // ← on a file: jump to its folder.
                if let Some(parent) = (0..ix).rev().find(|&i| match (&self.rows[ix], &self.rows[i]) {
                    (ListRow::File { depth, .. }, ListRow::Dir { depth: d, .. }) => *d + 1 == *depth,
                    _ => false,
                }) {
                    self.selected = Some(parent);
                    self.reveal_row(parent);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn click_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.pane = Pane::Files;
        match self.rows.get(ix) {
            Some(ListRow::Dir { .. } | ListRow::Quiet { .. } | ListRow::Aside(_)) => {
                self.selected = Some(ix);
                self.toggle_row(None, cx);
            }
            _ => self.select_row(ix, cx),
        }
    }

    /// Moves the arrow keys to a box, opening it (and the side panel) when it is folded.
    pub fn set_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.pane = pane;
        let h = &mut self.persisted.hide;
        match pane {
            Pane::Files => (h.side, h.files) = (false, false),
            Pane::Commits => (h.side, h.commits) = (false, false),
            Pane::Diff => {}
        }
        self.persisted.save();
        if pane != Pane::Diff {
            self.focus_mode = false;
            self.start_open = false;
        }
        if pane == Pane::Commits && self.commit_sel.is_none() {
            self.commit_sel = self.commit_rows.iter().position(|r| matches!(r, CommitRow::Commit { .. }));
        }
        cx.notify();
    }

    /// `1` / `2`: go to the box; the same key again folds it.
    fn box_key(&mut self, pane: Pane, cx: &mut Context<Self>) {
        let h = &self.persisted.hide;
        let folded = match pane {
            Pane::Files => h.files,
            Pane::Commits => h.commits,
            Pane::Diff => false,
        };
        if self.pane == pane && !folded && !h.side && !self.focus_mode && pane != Pane::Diff {
            self.fold_box(pane, cx);
        } else {
            self.set_pane(pane, cx);
        }
    }

    pub fn fold_box(&mut self, pane: Pane, cx: &mut Context<Self>) {
        let h = &mut self.persisted.hide;
        let folded = match pane {
            Pane::Files => &mut h.files,
            Pane::Commits => &mut h.commits,
            Pane::Diff => return,
        };
        *folded = !*folded;
        if *folded && self.pane == pane {
            self.pane = Pane::Diff;
        }
        // Two folded boxes would leave an empty column: give the room to the code.
        if h.files && h.commits && !h.side {
            h.side = true;
            if !self.view_open {
                self.flash("Lists hidden. 1 and 2 bring them back", cx);
            }
        }
        self.persisted.save();
        cx.notify();
    }

    // ───────────────────────────── diff ─────────────────────────────

    /// The diff currently on screen (ready, or the previous one while loading).
    pub fn loaded(&self) -> Option<&Arc<Loaded>> {
        match &self.diff {
            DiffState::Ready(l) => Some(l),
            DiffState::Loading { prev, .. } => prev.as_ref(),
            _ => None,
        }
    }

    pub fn current_target(&self) -> Option<&Target> {
        match &self.diff {
            DiffState::Empty => None,
            DiffState::Loading { target, .. } | DiffState::Error { target, .. } => Some(target),
            DiffState::Ready(l) => Some(&l.target),
        }
    }

    pub fn show(&mut self, target: Target, cx: &mut Context<Self>) {
        let pin = std::mem::take(&mut self.pin_next);
        self.open_target(target, pin, cx);
    }

    // ───────────────────────────── tabs ─────────────────────────────

    /// Opens `target`: focuses its tab if open, else replaces the preview tab or adds a new one.
    pub fn open_target(&mut self, target: Target, pin: bool, cx: &mut Context<Self>) {
        // Whatever opens, it is what the user wants to see: not the start page over it.
        self.start_open = false;
        let key = target.key();
        if let Some(i) = self.tabs.iter().position(|t| t.target.key() == key) {
            if pin {
                self.tabs[i].pinned = true;
            }
            // The same file of another comparison: its tab is in front, its text is not here yet.
            let old = self.tabs[i].target.scratch.is_none()
                && self.current_target().is_none_or(|t| t.key() != self.tabs[i].target.key());
            if self.active_tab != Some(i) || old {
                self.activate_tab(i, cx);
            }
            return;
        }
        self.stash_active();
        let tab = DiffTab { target: target.clone(), cached: None, scroll: UniformListScrollHandle::new(), pinned: pin };
        let pinned: Vec<bool> = self.tabs.iter().map(|t| t.pinned).collect();
        let (idx, replace) = place_tab(&pinned, self.active_tab);
        if replace {
            self.tabs[idx] = tab;
        } else {
            self.tabs.insert(idx, tab);
        }
        self.active_tab = Some(idx);
        self.diff_scroll = self.tabs[idx].scroll.clone();
        self.load_diff(target, true, cx);
        self.sync_selection_to_tab(cx);
    }

    /// Saves the active tab's ready diff so switching back is instant.
    fn stash_active(&mut self) {
        if let Some(t) = self.active_tab.and_then(|a| self.tabs.get(a)).filter(|t| t.target.scratch.is_none()) {
            self.last_review = Some((t.target.commit.as_ref().map(|c| c.oid), t.target.change.path.clone()));
        }
        if let (Some(a), DiffState::Ready(l)) = (self.active_tab, &self.diff) {
            if let Some(t) = self.tabs.get_mut(a) {
                if t.target.key() == l.target.key() {
                    t.cached = Some(l.clone());
                }
            }
        }
    }

    pub fn activate_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        self.start_open = false;
        if i >= self.tabs.len() {
            return;
        }
        self.stash_active();
        self.active_tab = Some(i);
        self.diff_scroll = self.tabs[i].scroll.clone();
        match self.tabs[i].cached.clone() {
            Some(l) => {
                self.diff_gen += 1; // drop any in-flight load for the old tab
                self.hl_task = None;
                self.diff = DiffState::Ready(l);
            }
            None => {
                let t = self.tabs[i].target.clone();
                self.load_diff(t, false, cx);
            }
        }
        self.sync_selection_to_tab(cx);
        cx.notify();
    }

    pub fn close_tab(&mut self, i: usize, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let closed = self.tabs.remove(i).target.scratch.clone();
        match self.active_tab {
            Some(a) if a == i => {
                self.active_tab = None;
                // Zed/VS Code: the tab that slid into this slot, else the previous one. A
                // review and a compare each have their own tabs.
                let same = |t: &DiffTab| t.target.scratch.is_some() == closed.is_some();
                let next = (i..self.tabs.len()).chain((0..i).rev()).find(|&n| self.tabs.get(n).is_some_and(same));
                if let Some(n) = next {
                    self.activate_tab(n, cx);
                } else {
                    self.diff_gen += 1;
                    self.diff = DiffState::Empty;
                    if closed.is_some() && self.repo_path.is_some() {
                        self.back_to_review(cx);
                    } else {
                        self.sync_selection_to_tab(cx);
                    }
                }
            }
            Some(a) if a > i => self.active_tab = Some(a - 1),
            _ => {}
        }
        if let Some(s) = closed {
            self.compare_closed(s.id, cx);
        }
        cx.notify();
    }

    fn cycle_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(a) = self.active_tab.filter(|a| *a < self.tabs.len()) else { return };
        let compare = self.tabs[a].target.scratch.is_some();
        let same: Vec<usize> =
            (0..self.tabs.len()).filter(|&i| self.tabs[i].target.scratch.is_some() == compare).collect();
        let (n, at) = (same.len(), same.iter().position(|&i| i == a).unwrap_or(0));
        if n > 1 {
            self.activate_tab(same[if forward { (at + 1) % n } else { (at + n - 1) % n }], cx);
        }
    }

    pub fn pin_active(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.active_tab.and_then(|a| self.tabs.get_mut(a)) {
            t.pinned = true;
            cx.notify();
        }
    }

    /// After the range changes: point range-file tabs at the new range, drop ones whose file
    /// is no longer part of it. Commit tabs are independent of the range and stay.
    /// `quiet`: the tab in front stays in front, also when it shows a commit.
    pub fn rebind_tabs(&mut self, quiet: bool) {
        let Some(data) = self.range_data().cloned() else { return };
        let compare = self.active_scratch().map(|s| s.id);
        let was = self
            .active_tab
            .and_then(|a| self.tabs.get(a))
            .filter(|_| quiet)
            .map(|t| (t.target.commit.as_ref().map(|c| c.oid), t.target.change.path.clone()));
        let active_key = self.active_tab.and_then(|a| self.tabs.get(a)).map(|t| t.target.change.path.clone());
        self.tabs.retain_mut(|t| {
            if t.target.commit.is_some() || t.target.scratch.is_some() {
                return true;
            }
            match data.changes.iter().find(|c| c.path == t.target.change.path) {
                Some(c) => {
                    t.target = Target { source: data.cmp.source, change: c.clone(), commit: None, scratch: None };
                    t.cached = None;
                    true
                }
                None => false,
            }
        });
        let review = |t: &DiffTab| t.target.scratch.is_none();
        self.active_tab = match compare {
            Some(id) => self.tabs.iter().position(|t| t.target.scratch.as_ref().is_some_and(|s| s.id == id)),
            None if was.as_ref().is_some_and(|w| Self::same_tab(&self.tabs, w).is_some()) => {
                was.and_then(|w| Self::same_tab(&self.tabs, &w))
            }
            None => active_key
                .and_then(|p| {
                    self.tabs.iter().position(|t| review(t) && t.target.commit.is_none() && t.target.change.path == p)
                })
                .or_else(|| self.tabs.iter().rposition(review)),
        };
        if let Some(a) = self.active_tab {
            self.diff_scroll = self.tabs[a].scroll.clone();
        }
    }

    /// The files box follows the file on screen: its row is selected, and the box shows the
    /// range or the commit that file belongs to. With no file on screen nothing is selected.
    /// Folder rows the user selected (keyboard focus) are left alone.
    fn sync_selection_to_tab(&mut self, cx: &mut Context<Self>) {
        let target = self.active_tab.and_then(|a| self.tabs.get(a)).map(|t| t.target.clone());
        let target = target.filter(|t| t.scratch.is_none());
        if let Some(t) = &target {
            match (&t.commit, self.view_commit.as_ref().map(|v| v.info.oid)) {
                (None, Some(_)) => {
                    self.view_commit = None;
                    self.rebuild_rows();
                }
                (Some(c), open) if open != Some(c.oid) => self.load_commit(c.clone(), false, cx),
                _ => {}
            }
        }
        match target.and_then(|t| self.row_for_path(&t.change.path)) {
            Some(ix) => {
                self.selected = Some(ix);
                self.reveal_row(ix);
            }
            None => {
                if matches!(self.selected.and_then(|i| self.rows.get(i)), Some(ListRow::File { .. })) {
                    self.selected = None;
                }
            }
        }
    }

    /// Re-runs the active diff with current options; other tabs' caches are stale now.
    pub fn reload_diff(&mut self, cx: &mut Context<Self>) {
        for t in &mut self.tabs {
            t.cached = None;
        }
        if let Some(t) = self.current_target().cloned() {
            self.load_diff(t, false, cx);
        }
    }

    pub fn load_diff(&mut self, target: Target, reset_scroll: bool, cx: &mut Context<Self>) {
        if let Some(s) = &target.scratch {
            self.note_compare(s.id);
            // Plain diffs are live editors (see scratch.rs); nothing to load here.
            self.diff_gen += 1;
            self.diff = DiffState::Empty;
            cx.notify();
            return;
        }
        let Some(path) = self.repo_path.clone() else { return };
        self.diff_gen += 1;
        let generation = self.diff_gen;
        let key = target.key();
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_ws,
            force: self.forced.contains(&key),
            context_lines: if self.full_context.contains(&key) { 1_000_000 } else { 3 },
            ..Default::default()
        };
        let layout = self.layout;
        let prev = match std::mem::replace(&mut self.diff, DiffState::Empty) {
            DiffState::Ready(l) => Some(l),
            DiffState::Loading { prev, .. } => prev,
            _ => None,
        };
        self.diff = DiffState::Loading { target: target.clone(), prev, since: Instant::now() };
        self.hl_task = None;

        self.chg = None;
        let mut change = target.change.clone();
        let whole = target.change.clone();
        // "Only what is new": compare with the contents that were read, not with base.
        if target.commit.is_none() && self.since.contains(&change.path) {
            if let Some(read) = self.read_before(&change.path) {
                change.old_oid = Some(read);
                change.old_path = None;
            }
        }
        let task = cx.spawn(async move |this, cx| {
            let job = cx.background_executor().spawn(async move {
                let repo = Repo::open(&path)?;
                // Text that was never committed is only known while Kerf runs.
                if change.old_oid != whole.old_oid && change.old_oid.is_some_and(|o| !repo.has_text(o)) {
                    change = whole;
                }
                let fd = repo.file_diff(&change, opts)?;
                let rows = diff::build(&fd, layout);
                let widest_row = widest(&fd, &rows);
                let widest_chars = fd.lines.iter().map(|l| diff::display_chars(fd.line_text(l))).max().unwrap_or(0);
                let max_no = fd.lines.iter().filter_map(|l| l.old_no.max(l.new_no)).max().unwrap_or(1);
                anyhow::Ok((Arc::new(fd), Arc::new(rows), widest_row, widest_chars, digits(max_no)))
            });
            // Spinner only appears if the job takes longer than 150ms.
            let timer = cx.background_executor().timer(Duration::from_millis(150));
            let tick = this.clone();
            let mut tick_cx = cx.clone();
            cx.foreground_executor()
                .spawn(async move {
                    timer.await;
                    tick.update(&mut tick_cx, |_, cx| cx.notify()).ok();
                })
                .detach();
            let result = job.await;
            this.update(cx, |this, cx| {
                if this.diff_gen != generation {
                    return;
                }
                match result {
                    Ok((fd, rows, widest_row, widest_chars, gutter_digits)) => {
                        let loaded = Arc::new(Loaded {
                            target: target.clone(),
                            fd,
                            rows,
                            hl: None,
                            widest_row,
                            widest_chars,
                            gutter_digits,
                        });
                        this.diff = DiffState::Ready(loaded.clone());
                        if reset_scroll {
                            this.hscroll = 0.;
                            this.diff_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                        this.settle();
                        this.start_highlight(loaded, generation, cx);
                    }
                    Err(e) => this.diff = DiffState::Error { target: target.clone(), message: e.to_string() },
                }
                cx.notify();
            })
            .ok();
        });
        self.diff_task = Some(task);
        cx.notify();
    }

    fn start_highlight(&mut self, loaded: Arc<Loaded>, generation: u64, cx: &mut Context<Self>) {
        if !matches!(loaded.fd.body, DiffBody::Text) || loaded.fd.lines.is_empty() {
            return;
        }
        let fd = loaded.fd.clone();
        let task = cx.spawn(async move |this, cx| {
            let hl = cx.background_executor().spawn(async move { highlight::highlight(&fd) }).await;
            let Some(hl) = hl else { return };
            this.update(cx, |this, cx| {
                if this.diff_gen != generation {
                    return;
                }
                if let DiffState::Ready(l) = &this.diff {
                    this.diff = DiffState::Ready(Arc::new(Loaded {
                        target: l.target.clone(),
                        fd: l.fd.clone(),
                        rows: l.rows.clone(),
                        hl: Some(Arc::new(hl)),
                        widest_row: l.widest_row,
                        widest_chars: l.widest_chars,
                        gutter_digits: l.gutter_digits,
                    }));
                    cx.notify();
                }
            })
            .ok();
        });
        self.hl_task = Some(task);
    }

    pub fn force_load(&mut self, cx: &mut Context<Self>) {
        if let Some(t) = self.current_target().cloned() {
            self.forced.insert(t.key());
            self.shown_generated.insert(t.key());
            self.load_diff(t, true, cx);
        }
    }

    /// `e`: every line of the file, or only the changes again. The line on top stays on top.
    pub fn toggle_all_lines(&mut self, cx: &mut Context<Self>) {
        let Some(t) = self.current_target().cloned() else { return };
        if t.scratch.is_some() {
            return;
        }
        if let Some(l) = self.loaded() {
            let top = self.to_logical(self.top_visual());
            let row = self.chg.and_then(|c| l.rows.changes.get(c).copied()).unwrap_or(top);
            let found = (row..l.rows.rows.len()).find_map(|r| row_line(l, r).map(|n| (r, n)));
            if let Some((r, nos)) = found {
                self.pending_line = Some(nos);
                self.pending_air = Some(r.saturating_sub(top));
            }
        }
        if !self.full_context.remove(&t.key()) {
            self.full_context.insert(t.key());
        }
        self.load_diff(t, false, cx);
    }

    pub fn shows_all_lines(&self) -> bool {
        self.current_target().is_some_and(|t| self.full_context.contains(&t.key()))
    }

    pub fn on_screen_is_ready(&self) -> bool {
        matches!(self.diff, DiffState::Ready(_))
    }

    /// Once the wanted file is loaded: go to the line, or the change, that was asked for.
    pub fn settle(&mut self) {
        let DiffState::Ready(l) = &self.diff else { return };
        let l = l.clone();
        if let Some(first) = self.pending_land.take() {
            let n = l.rows.changes.len();
            if n > 0 {
                let i = if first { 0 } else { n - 1 };
                self.chg = Some(i);
                self.pending_top_row = Some(l.rows.changes[i].saturating_sub(AIR));
            }
        }
        let Some((old, new)) = self.pending_line.take() else { return };
        let air = self.pending_air.take();
        let same =
            |r: usize| row_line(&l, r).is_some_and(|(o, n)| (new.is_some() && n == new) || (new.is_none() && o == old));
        let Some(row) = (0..l.rows.rows.len()).find(|&r| same(r)) else { return };
        let (top, seen) = (self.to_logical(self.top_visual()), self.rows_seen());
        // A find result already on screen does not move the page.
        if air.is_none() && row >= top + 2 && row + 4 < top + seen {
            return;
        }
        self.pending_top_row = Some(row.saturating_sub(air.unwrap_or(8)));
    }

    pub fn settle_pending_line(&mut self) {
        self.settle();
    }

    pub fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if self.layout == layout {
            return;
        }
        self.layout = layout;
        self.persisted.split = layout == Layout::Split;
        self.persisted.save();
        self.reload_diff(cx);
    }

    pub fn toggle_ws(&mut self, cx: &mut Context<Self>) {
        self.ignore_ws = !self.ignore_ws;
        self.persisted.ignore_ws = self.ignore_ws;
        self.persisted.save();
        self.recompute_all_live(cx);
        self.reload_diff(cx);
        cx.notify();
    }

    /// Active soft-wrap layout, if wrapping and it matches the loaded diff.
    fn wrapped(&self) -> Option<&Arc<crate::diff::Wrapped>> {
        let l = self.loaded()?;
        let (key, _, w) = self.wrap_cache.as_ref()?;
        (self.wrap && *key == Arc::as_ptr(&l.rows) as usize).then_some(w)
    }

    /// Rows the diff list actually draws (visual rows when wrapping).
    pub fn visual_len(&self) -> usize {
        match self.wrapped() {
            Some(w) => w.map.len(),
            None => self.loaded().map(|l| l.rows.rows.len()).unwrap_or(0),
        }
    }

    pub fn to_logical(&self, visual: usize) -> usize {
        self.wrapped().and_then(|w| w.map.get(visual).map(|m| m.0 as usize)).unwrap_or(visual)
    }

    /// Top visible visual row.
    pub fn top_visual(&self) -> usize {
        super::scrollbar::metrics(&self.diff_scroll, self.visual_len(), f32::from(theme::ROW_CODE)).top_row()
    }

    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        // Keep the same logical row at the top across the switch.
        let top = self.to_logical(self.top_visual());
        self.wrap = !self.wrap;
        self.persisted.wrap = self.wrap;
        self.persisted.save();
        self.wrap_cache = None;
        self.pending_top_row = Some(top);
        cx.notify();
    }

    /// Rows that fit in the diff at this moment.
    pub fn rows_seen(&self) -> usize {
        if let Some((h, _)) = self.live_scroll() {
            let h = h.0.borrow().base_handle.bounds().size.height;
            return (h / theme::ROW_CODE).floor().max(4.) as usize;
        }
        (self.diff_area.get().size.height / theme::ROW_CODE).floor().max(1.) as usize
    }

    /// `n` / `p`. Past the last change of a file it goes on to the next file.
    fn jump_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.in_compare() {
            return self.jump_live(forward, cx);
        }
        let DiffState::Ready(l) = &self.diff else { return };
        let l = l.clone();
        let changes = &l.rows.changes;
        let top = self.to_logical(self.top_visual());
        let next = match (self.chg, forward) {
            (Some(c), true) => Some(c + 1),
            (Some(c), false) => c.checked_sub(1),
            (None, true) => changes.iter().position(|&r| r >= top),
            (None, false) => changes.iter().rposition(|&r| r < top),
        };
        let gated = self.showing_collapsed_generated();
        match next.filter(|&i| i < changes.len() && !gated) {
            Some(i) => {
                self.chg = Some(i);
                let row = changes[i];
                let seen = self.rows_seen();
                // Still comfortably on screen: only the mark moves.
                if row < top || row + 3 > top + seen * 7 / 10 {
                    self.pending_top_row = Some(row.saturating_sub(AIR));
                }
                cx.notify();
            }
            None => {
                self.pending_land = Some(forward);
                if !self.step_file(forward, cx) {
                    self.pending_land = None;
                    self.flash(if forward { "That was the last change" } else { "This is the first change" }, cx);
                }
            }
        }
    }

    /// Short scroll with the arrow keys, when they work in the diff.
    fn nudge(&mut self, rows: isize, cx: &mut Context<Self>) {
        self.page(rows, cx);
    }

    fn page(&mut self, rows: isize, cx: &mut Context<Self>) {
        if self.in_compare() {
            return self.scroll_live(super::scratch::To::By(rows), cx);
        }
        let len = self.visual_len();
        if len == 0 {
            return;
        }
        // A file that fits does not move, so the change n / p stand on stays too.
        if !self.bar_metrics(super::scrollbar::Bar::Diff).scrollable() {
            return;
        }
        self.chg = None;
        let current = self.top_visual() as isize;
        let target = (current + rows).clamp(0, len as isize - 1) as usize;
        self.diff_scroll.scroll_to_item_strict(target, ScrollStrategy::Top);
        cx.notify();
    }

    // ───────────────────────────── picker / input ─────────────────────────────

    pub fn open_picker(&mut self, which: Which, cx: &mut Context<Self>) {
        if self.refs.is_empty() {
            return;
        }
        self.close_overlays();
        self.picker = Some(Picker { which, query: String::new(), selected: 0 });
        self.input = Input::Picker;
        // Start on the side's present value, so Enter changes nothing by accident.
        let now = match which {
            Which::Base => self.base.clone(),
            Which::Compare => self.compare.clone(),
        };
        let at = self.picker_matches().iter().position(|(i, _)| match i {
            PickItem::Ref(i) => Some(&self.refs[*i].name) == now.as_ref(),
            PickItem::Commit(i) => Some(self.commits[*i].oid.to_string()) == now,
            PickItem::Folder(i) => Some(&self.folders[*i].name) == now.as_ref(),
            PickItem::Raw(_) => false,
        });
        if let Some(p) = self.picker.as_mut() {
            p.selected = at.unwrap_or(0);
        }
        self.sheet_scroll = Default::default();
        self.update_preview(cx);
        cx.notify();
    }

    /// Picker entries for the current query. Positions index chars of the entry's label
    /// (ref name, or `"<short> <subject>"` for commits).
    pub fn picker_matches(&self) -> Vec<(PickItem, Vec<usize>)> {
        let Some(p) = &self.picker else { return Vec::new() };
        let mut out = Vec::new();
        // A folder is always the new side.
        if p.which == Which::Compare {
            out.extend(self.folders.iter().enumerate().filter_map(|(i, f)| {
                let hit = fuzzy(&p.query, "not committed").or_else(|| fuzzy(&p.query, &f.title).map(|h| (h.0, vec![])));
                hit.map(|(_, at)| (PickItem::Folder(i), at))
            }));
        }
        out.extend(picker_items(&p.query, &self.refs, &self.commits));
        out
    }

    pub fn pick(&mut self, item: PickItem, cx: &mut Context<Self>) {
        let Some(p) = self.picker.take() else { return };
        self.input = Input::None;
        let value = match item {
            PickItem::Ref(i) => self.refs.get(i).map(|r| r.name.clone()),
            PickItem::Commit(i) => self.commits.get(i).map(|c| c.oid.to_string()),
            PickItem::Folder(i) => self.folders.get(i).map(|f| f.name.clone()),
            PickItem::Raw(s) => Some(s),
        };
        if let Some(v) = value {
            self.set_ref(p.which, v, cx);
        }
        cx.notify();
    }

    /// `b` / `c`: on a commit it becomes that side; anywhere else the list opens.
    fn side_key(&mut self, which: Which, cx: &mut Context<Self>) {
        let commit = (self.pane == Pane::Commits).then(|| self.selected_commit().cloned()).flatten();
        let Some(c) = commit else { return self.open_picker(which, cx) };
        self.set_ref(which, c.oid.to_string(), cx);
        let label = if which == Which::Base { "Base" } else { "Compare" };
        self.flash(format!("{label} is now {} {}", c.short(), c.summary), cx);
    }

    /// How to show a Base/Compare value: branch/tag name, or commit SHA + subject.
    pub fn describe(&self, value: &str) -> Described {
        if let Some(name) = self.work_label(value) {
            return Described { look: RefLook::Rev, name, subject: None, sha: None };
        }
        if let Some(r) = self.refs.iter().find(|r| r.name == value) {
            let look = match r.kind {
                RefKind::Local => RefLook::Branch,
                RefKind::Remote => RefLook::Remote,
                RefKind::Tag => RefLook::Tag,
            };
            return Described { look, name: r.name.clone(), subject: None, sha: Some(short_sha(r.target)) };
        }
        if is_hex(value) && value.len() >= 7 {
            let c = self.commits.iter().find(|c| c.oid.to_string().starts_with(&value.to_lowercase()));
            let short = value[..7].to_string();
            return Described {
                look: RefLook::Commit,
                name: short.clone(),
                subject: c.map(|c| c.summary.clone()),
                sha: Some(short),
            };
        }
        Described { look: RefLook::Rev, name: value.to_string(), subject: None, sha: None }
    }

    pub fn nerd(&self) -> bool {
        self.font.contains("Nerd")
    }

    /// Short display form used in the titlebar / status bar.
    pub fn display_ref(&self, value: &str) -> String {
        self.describe(value).name
    }

    /// Closes everything that lies over the screen.
    pub fn close_overlays(&mut self) {
        self.info_open = false;
        self.shortcuts_open = false;
        self.repo_menu_open = false;
        self.view_open = false;
        self.picker = None;
        self.preview = None;
        if !matches!(self.input, Input::Filter | Input::Find) {
            self.input = Input::None;
        }
    }

    pub fn overlay_open(&self) -> bool {
        self.info_open
            || self.shortcuts_open
            || self.repo_menu_open
            || self.view_open
            || self.picker.is_some()
            || self.input == Input::Command
    }

    /// Escape: one step back. Top layer first, then finding, focus, the open commit, the filter.
    pub fn close_input(&mut self, cx: &mut Context<Self>) {
        if self.overlay_open() {
            self.close_overlays();
        } else if self.input == Input::Filter {
            self.input = Input::None;
        } else if self.finding() {
            self.close_find(cx);
        } else if self.start_open {
            self.start_open = false;
        } else if self.focus_mode {
            self.focus_mode = false;
        } else if !self.filter.is_empty() {
            self.filter.clear();
            self.rebuild_rows();
            self.sync_selection_to_tab(cx);
        } else if self.active_scratch().is_some() && self.repo_path.is_some() {
            self.back_to_review(cx);
        } else if self.view_commit.is_some() {
            self.leave_commit(cx);
        } else if self.on_work() && self.home.is_some() {
            self.leave_work(cx);
        }
        cx.notify();
    }

    /// From a compare to the file of the review that was on screen; the compare keeps its tab.
    pub fn back_to_review(&mut self, cx: &mut Context<Self>) {
        let last = self.last_review.clone();
        let is_last = |t: &DiffTab| {
            last.as_ref()
                .is_some_and(|(c, p)| t.target.commit.as_ref().map(|c| c.oid) == *c && t.target.change.path == *p)
        };
        let review = |t: &DiffTab| t.target.scratch.is_none();
        let at = self.tabs.iter().position(|t| review(t) && is_last(t)).or_else(|| self.tabs.iter().position(review));
        if let Some(i) = at {
            self.activate_tab(i, cx);
        } else if let Some(p) = self.file_order().first().cloned() {
            self.open_path(&p, cx);
        } else {
            // Nothing changed in this range: its page says so.
            self.active_tab = None;
            self.diff = DiffState::Empty;
        }
        cx.notify();
    }

    pub fn start_visible(&self) -> bool {
        self.start_open || (self.repo_path.is_none() && self.active_tab.is_none())
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        // Windows reports the space bar by name only, without a character.
        let space = (ks.key == "space").then(|| " ".to_string());
        let typed = ks.key_char.as_ref().filter(|c| !c.chars().any(char::is_control)).cloned().or(space);
        if self.input == Input::None {
            // Start page: a number opens that line of the list.
            let n = typed.and_then(|c| c.parse::<usize>().ok()).filter(|n| *n > 0);
            if let (true, false, Some(n)) = (self.start_visible(), self.overlay_open(), n) {
                if n <= self.start_len() {
                    cx.stop_propagation();
                    self.start_pick(n - 1, window, cx);
                }
            }
            return;
        }
        let word = ks.modifiers.alt || ks.modifiers.control;
        if ks.modifiers.platform || (ks.modifiers.control && ks.key != "backspace") {
            return;
        }
        if self.input == Input::View {
            if let Some(c) = typed {
                cx.stop_propagation();
                self.view_key(&c, window, cx);
            }
            return;
        }
        let text = match self.input {
            Input::Picker => self.picker.as_mut().map(|p| &mut p.query),
            Input::Filter => Some(&mut self.filter),
            Input::Find => Some(&mut self.find.query),
            Input::Command => Some(&mut self.command_query),
            Input::RepoMenu => Some(&mut self.repo_query),
            Input::None | Input::View => None,
        };
        let Some(text) = text else { return };
        if ks.key == "backspace" {
            if word {
                let kept = text.trim_end().rfind([' ', '/']).map(|i| i + 1).unwrap_or(0);
                text.truncate(kept);
            } else {
                text.pop();
            }
        } else if let Some(ch) = typed {
            text.push_str(&ch);
        } else {
            return;
        }
        cx.stop_propagation();
        self.input_changed(cx);
    }

    /// The text of the active input changed (typed or pasted).
    pub fn input_changed(&mut self, cx: &mut Context<Self>) {
        self.sheet_scroll = Default::default();
        match self.input {
            Input::Picker => {
                if let Some(p) = self.picker.as_mut() {
                    p.selected = 0;
                }
                self.update_preview(cx);
            }
            Input::Filter => {
                self.selected = None;
                self.rebuild_rows();
                self.selected = self.current_target().and_then(|t| self.row_for_path(&t.change.path));
            }
            Input::Find => self.run_find(cx),
            Input::Command => self.command_sel = 0,
            Input::RepoMenu => self.repo_sel = 0,
            Input::None | Input::View => {}
        }
        cx.notify();
    }

    fn move_in_list(&mut self, down: bool, cx: &mut Context<Self>) {
        let go = |at: usize, n: usize| if down { (at + 1).min(n.saturating_sub(1)) } else { at.saturating_sub(1) };
        match self.input {
            Input::RepoMenu => self.repo_sel = go(self.repo_sel, self.repo_menu_items().len()),
            Input::View => {
                self.view_sel = go(self.view_sel, super::view_list::len());
                self.sheet_scroll.scroll_to_item(super::view_list::child_of(self.view_sel));
            }
            Input::Command => {
                self.command_sel = go(self.command_sel, self.command_items().len());
                self.sheet_scroll.scroll_to_item(self.command_sel);
            }
            Input::Picker => {
                let n = self.picker_matches().len();
                if let Some(p) = self.picker.as_mut() {
                    p.selected = go(p.selected, n);
                    self.sheet_scroll.scroll_to_item(p.selected);
                }
                self.update_preview(cx);
            }
            Input::Find => return self.find_step(down, cx),
            Input::None | Input::Filter => {
                if self.in_compare() {
                    return self.nudge(if down { 1 } else { -1 }, cx);
                } else if self.start_visible() {
                    self.start_step(down);
                } else {
                    return self.move_selection(if down { 1 } else { -1 }, cx);
                }
            }
        }
        cx.notify();
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.input {
            Input::RepoMenu => {
                if let Some(item) = self.repo_menu_items().get(self.repo_sel).cloned() {
                    self.activate_repo_item(item, cx);
                }
            }
            Input::View => self.view_pick(self.view_sel, window, cx),
            Input::Command => self.run_command_at(self.command_sel, window, cx),
            Input::Picker => {
                let sel = self.picker.as_ref().map(|p| p.selected).unwrap_or(0);
                if let Some((item, _)) = self.picker_matches().get(sel).cloned() {
                    self.pick(item, cx);
                }
            }
            Input::Find => self.find_step(true, cx),
            Input::Filter => {
                self.input = Input::None;
                if let Some(i) = self.rows.iter().position(|r| matches!(r, ListRow::File { .. })) {
                    self.select_row(i, cx);
                }
                cx.notify();
            }
            Input::None if self.start_visible() => self.start_pick(self.start_sel, window, cx),
            Input::None if self.finding() => self.find_step(true, cx),
            Input::None if self.in_compare() => self.type_in(Side::Left, window, cx),
            Input::None => {
                if matches!(self.diff, DiffState::Ready(ref l) if matches!(l.fd.body, DiffBody::TooLarge))
                    || self.showing_collapsed_generated()
                {
                    self.force_load(cx);
                } else if self.pane == Pane::Commits {
                    match self.commit_sel {
                        // Already open: go on to its files.
                        Some(_) if self.view_commit.is_some() => self.set_pane(Pane::Files, cx),
                        Some(i) => self.select_commit_row(i, cx),
                        None => {}
                    }
                } else if matches!(self.selected.and_then(|i| self.rows.get(i)), Some(ListRow::File { .. })) {
                    self.pin_active(cx);
                    self.flash("This file keeps its own tab", cx);
                } else {
                    self.toggle_row(None, cx);
                }
            }
        }
    }

    pub fn flash(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.say(msg.into(), false, cx);
    }

    /// Message about something `u` takes back.
    pub fn flash_undo(&mut self, msg: String, cx: &mut Context<Self>) {
        self.say(msg.into(), true, cx);
    }

    fn say(&mut self, msg: SharedString, undo: bool, cx: &mut Context<Self>) {
        // Long enough to read: a second plus the time the words take.
        let time = 1200 + 45 * msg.chars().count().min(90) as u64 + if undo { 1200 } else { 0 };
        self.flash = Some((msg, undo));
        let t = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(time)).await;
            this.update(cx, |this, cx| {
                this.flash = None;
                cx.notify();
            })
            .ok();
        });
        self.flash_task = Some(t);
        cx.notify();
    }

    fn copy_item(&mut self, cx: &mut Context<Self>) {
        let commit = self.view_commit.as_ref().map(|v| v.info.oid).or_else(|| self.selected_commit().map(|c| c.oid));
        let text = match commit.filter(|_| self.view_commit.is_some() || self.pane == Pane::Commits) {
            Some(o) => Some(o.to_string()),
            None => self.current_target().map(|t| t.change.path.clone()),
        };
        if let Some(t) = text {
            self.copy(t, cx);
        }
    }

    pub fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        self.flash(format!("Copied {text}"), cx);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    fn update_title(&self, window: &mut Window) {
        if let Some(s) = self.active_scratch().filter(|_| self.in_compare()) {
            return window.set_window_title(&format!("Kerf: {}", self.compare_title(s.id)));
        }
        let title = match (&self.repo_path, &self.base, &self.compare) {
            (Some(_), Some(b), Some(c)) => {
                format!("{} — {} … {}", self.repo_name, self.display_ref(b), self.display_ref(c))
            }
            (Some(_), _, _) => self.repo_name.clone(),
            _ => "Kerf".into(),
        };
        window.set_window_title(&title);
    }
}

impl Render for Kerf {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let start = self.start_visible();
        // First of all: a new compare takes the keyboard, and the frame around it says so.
        if let Some(sc) = self.active_scratch().filter(|_| !start) {
            self.ensure_editors(&sc, window, cx);
        }
        self.update_title(window);
        let shown = self.active_scratch().map(|s| s.id).filter(|_| !start);
        let focused =
            |p: &super::scratch::EditorPair| p.left.read(cx).is_focused(window) || p.right.read(cx).is_focused(window);
        let editing_text = shown.and_then(|id| self.editors.get(&id)).is_some_and(focused);
        // A text that left the screen must not keep the keyboard.
        if !editing_text && self.editors.values().any(focused) {
            window.focus(&self.focus);
        }
        // Find belongs to what it was opened on, and a click into a text ends typing in it.
        if self.finding() && self.find.of != shown && !start {
            self.close_find(cx);
        }
        if editing_text && self.input == Input::Find {
            self.input = Input::None;
        }
        self.typing = editing_text;
        self.typing_in = shown.and_then(|id| self.editors.get(&id)).and_then(|p| {
            [&p.left, &p.right].into_iter().find(|e| e.read(cx).is_focused(window)).map(|e| e.entity_id())
        });
        let context = if self.input != Input::None || editing_text {
            "KerfInput"
        } else if start {
            "KerfStart"
        } else if shown.is_some() {
            "KerfCompare"
        } else {
            "Kerf"
        };
        // Focus mode is about code; everything else needs its frame.
        let focus = self.focus_mode && !start && self.active_scratch().is_none();
        let side = !focus
            && !start
            && !self.persisted.hide.side
            && self.repo_path.is_some()
            && self.active_scratch().is_none();
        let vw = f32::from(window.viewport_size().width);
        self.side_px = if side { self.sidebar_w.min(vw * 0.45).round() } else { 0. };
        self.focused = focus;
        self.win_w = vw;
        div()
            .id("kerf")
            .key_context(context)
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::void())
            .text_color(theme::body())
            .font_family(self.font.clone())
            .text_size(theme::TEXT_LIST)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_action(cx.listener(|this, _: &OpenRepo, _, cx| this.prompt_open(cx)))
            .on_action(cx.listener(|this, _: &SwitchRepo, _, cx| this.open_repo_menu(cx)))
            .on_action(cx.listener(
                |this, _: &Refresh, _, cx| {
                    if this.in_compare() {
                        this.read_files_again(cx)
                    } else {
                        this.refresh(cx)
                    }
                },
            ))
            .on_action(cx.listener(|this, _: &ToggleWork, _, cx| this.toggle_work(cx)))
            .on_action(cx.listener(|this, _: &PickBase, _, cx| this.choose_side(Which::Base, cx)))
            .on_action(cx.listener(|this, _: &PickCompare, _, cx| this.choose_side(Which::Compare, cx)))
            .on_action(cx.listener(|this, _: &OtherSide, _, cx| {
                if let Some(which) = this.picker.as_ref().map(|p| p.which) {
                    let other = if which == Which::Base { Which::Compare } else { Which::Base };
                    this.open_picker(other, cx);
                }
            }))
            .on_action(cx.listener(
                |this, _: &Swap, _, cx| {
                    if this.in_compare() {
                        this.swap_scratch(cx)
                    } else {
                        this.swap(cx)
                    }
                },
            ))
            .on_action(cx.listener(|this, _: &ToggleMode, _, cx| {
                if !this.in_compare() {
                    this.toggle_mode(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FilesTab, _, cx| {
                if !this.in_compare() {
                    this.set_pane(Pane::Files, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &CommitsTab, _, cx| {
                if !this.in_compare() {
                    this.set_pane(Pane::Commits, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &BoxFiles, _, cx| this.box_key(Pane::Files, cx)))
            .on_action(cx.listener(|this, _: &BoxCommits, _, cx| this.box_key(Pane::Commits, cx)))
            .on_action(cx.listener(|this, _: &BoxDiff, _, cx| this.box_key(Pane::Diff, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_part(Part::Side, cx)))
            .on_action(cx.listener(|this, _: &ToggleFocus, _, cx| this.toggle_part(Part::Focus, cx)))
            .on_action(cx.listener(|this, _: &ToggleReviewed, _, cx| this.toggle_part(Part::Reviewed, cx)))
            .on_action(cx.listener(|this, _: &ToggleMessage, _, cx| this.toggle_part(Part::Message, cx)))
            .on_action(cx.listener(|this, _: &MessageDown, _, cx| this.message_down(cx)))
            .on_action(cx.listener(|this, _: &ToggleMap, _, cx| this.toggle_part(Part::Map, cx)))
            .on_action(cx.listener(|this, _: &ToggleNumbers, _, cx| this.toggle_part(Part::Numbers, cx)))
            .on_action(cx.listener(|this, _: &ToggleKeys, _, cx| this.toggle_part(Part::Keys, cx)))
            .on_action(cx.listener(|this, _: &ToggleSplit, _, cx| this.toggle_part(Part::Split, cx)))
            .on_action(cx.listener(|this, _: &ToggleWhitespace, _, cx| this.toggle_part(Part::Whitespace, cx)))
            .on_action(cx.listener(|this, _: &ToggleWrap, _, cx| this.toggle_part(Part::Wrap, cx)))
            .on_action(cx.listener(|this, _: &ToggleTree, _, cx| this.toggle_part(Part::Tree, cx)))
            .on_action(cx.listener(|this, _: &OpenView, _, cx| this.open_view_list(cx)))
            .on_action(cx.listener(|this, _: &OpenCommand, _, cx| this.open_command(cx)))
            .on_action(cx.listener(|this, _: &OpenFind, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleOrder, _, cx| this.toggle_order(cx)))
            .on_action(cx.listener(|this, _: &MarkRead, _, cx| this.toggle_read(None, true, cx)))
            .on_action(cx.listener(|this, _: &NextUnread, _, cx| this.next_unread(cx)))
            .on_action(cx.listener(
                |this, _: &UndoRead, _, cx| {
                    if this.start_visible() {
                        this.restore_text(cx)
                    } else {
                        this.undo_read(cx)
                    }
                },
            ))
            .on_action(cx.listener(|this, _: &TypeOld, window, cx| this.type_in(Side::Left, window, cx)))
            .on_action(cx.listener(|this, _: &TypeNew, window, cx| this.type_in(Side::Right, window, cx)))
            .on_drop(cx.listener(|this, p: &gpui::ExternalPaths, _, cx| this.dropped_files(p.paths(), None, cx)))
            .on_action(cx.listener(|this, _: &OnlyNew, _, cx| this.toggle_since(cx)))
            .on_action(cx.listener(|this, _: &AllLines, _, cx| {
                if this.in_compare() {
                    this.toggle_compare_lines(cx)
                } else {
                    this.toggle_all_lines(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &StartPage, _, cx| this.toggle_start(cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.move_in_list(false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.move_in_list(true, cx)))
            .on_action(cx.listener(|this, _: &Left, _, cx| {
                if this.start_visible() {
                    this.start_side(false, cx)
                } else if this.pane == Pane::Files {
                    this.toggle_row(Some(false), cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Right, _, cx| {
                if this.start_visible() {
                    this.start_side(true, cx)
                } else if this.pane == Pane::Files {
                    this.toggle_row(Some(true), cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Confirm, window, cx| this.confirm(window, cx)))
            .on_action(cx.listener(|this, _: &ConfirmBack, _, cx| {
                if this.finding() {
                    this.find_step(false, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Cancel, _, cx| this.close_input(cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                if let Some(a) = this.active_tab {
                    this.close_tab(a, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextTab, _, cx| this.cycle_tab(true, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, _, cx| this.cycle_tab(false, cx)))
            .on_action(cx.listener(|this, _: &NewDiff, _, cx| this.new_scratch(cx)))
            .on_action(cx.listener(|this, _: &ThemeAmber, _, cx| this.set_theme(theme::ThemeId::Amber, cx)))
            .on_action(cx.listener(|this, _: &ThemeKerf, _, cx| this.set_theme(theme::ThemeId::Kerf, cx)))
            .on_action(cx.listener(|this, _: &ThemePhosphor, _, cx| this.set_theme(theme::ThemeId::Phosphor, cx)))
            .on_action(cx.listener(|this, _: &ThemeIce, _, cx| this.set_theme(theme::ThemeId::Ice, cx)))
            .on_action(cx.listener(|this, _: &ThemeBlackMetal, _, cx| this.set_theme(theme::ThemeId::BlackMetal, cx)))
            .on_action(cx.listener(|this, _: &ThemeGruvboxDark, _, cx| this.set_theme(theme::ThemeId::GruvboxDark, cx)))
            .on_action(
                cx.listener(|this, _: &ThemeGruvboxLight, _, cx| this.set_theme(theme::ThemeId::GruvboxLight, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ThemeEverforestLight, _, cx| {
                    this.set_theme(theme::ThemeId::EverforestLight, cx)
                }),
            )
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .on_action(cx.listener(|this, _: &CompareFiles, _, cx| this.prompt_compare_files(cx)))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_action(cx.listener(|this, _: &ShowShortcuts, _, cx| {
                let open = !this.shortcuts_open;
                this.close_overlays();
                this.shortcuts_open = open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowInfo, _, cx| {
                let open = !this.info_open;
                this.close_overlays();
                this.info_open = open;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NextFile, _, cx| {
                if !this.step_file(true, cx) {
                    this.flash("That was the last file", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevFile, _, cx| {
                if !this.step_file(false, cx) {
                    this.flash("This is the first file", cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextHunk, _, cx| this.jump_change(true, cx)))
            .on_action(cx.listener(|this, _: &PrevHunk, _, cx| this.jump_change(false, cx)))
            .on_action(cx.listener(|this, _: &CopyItem, _, cx| this.copy_item(cx)))
            .on_action(cx.listener(|this, _: &SetBase, _, cx| {
                if this.in_compare() {
                    this.choose_side(Which::Base, cx)
                } else {
                    this.side_key(Which::Base, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SetCompare, _, cx| {
                if this.in_compare() {
                    this.choose_side(Which::Compare, cx)
                } else {
                    this.side_key(Which::Compare, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &FocusFilter, _, cx| {
                if this.repo_path.is_some() && this.active_scratch().is_none() {
                    this.set_pane(Pane::Files, cx);
                    this.input = Input::Filter;
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| this.page(this.rows_seen() as isize - 3, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| this.page(3 - this.rows_seen() as isize, cx)))
            .on_action(cx.listener(|this, _: &Top, _, cx| {
                if this.in_compare() {
                    return this.scroll_live(super::scratch::To::Start, cx);
                }
                this.chg = None;
                this.diff_scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Bottom, _, cx| {
                if this.in_compare() {
                    return this.scroll_live(super::scratch::To::End, cx);
                }
                let n = this.visual_len();
                if matches!(this.diff, DiffState::Ready(_)) && n > 0 {
                    this.chg = None;
                    this.diff_scroll.scroll_to_item_strict(n - 1, ScrollStrategy::Bottom);
                    cx.notify();
                }
            }))
            // Clicking anywhere ends typing in the filter or the find line; their own click
            // starts it again.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if matches!(this.input, Input::Filter | Input::Find) {
                        this.input = Input::None;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                let held = ev.pressed_button == Some(MouseButton::Left);
                if this.split_drag || this.hbar_drag.is_some() {
                    if !held {
                        this.split_drag = false;
                        this.hbar_drag = None;
                    } else if this.split_drag {
                        this.drag_split_to(ev.position.x.into(), cx);
                    } else {
                        this.drag_hbar_to(ev.position.x.into(), cx);
                    }
                    cx.notify();
                } else if this.scroll_drag.is_some() {
                    if held {
                        this.drag_scroll_to(ev.position.y.into(), cx);
                    } else {
                        this.scroll_drag = None;
                        cx.notify();
                    }
                } else if this.resizing {
                    if held {
                        let w = f32::from(ev.position.x) - f32::from(theme::PAD);
                        if w < theme::SIDEBAR_SNAP {
                            // Too narrow to be useful: hide it instead of cramming (\ brings it back).
                            this.persisted.hide.side = true;
                            this.persisted.save();
                            this.resizing = false;
                        } else {
                            this.sidebar_w = w.clamp(theme::SIDEBAR_MIN, 900.);
                        }
                    } else {
                        this.resizing = false;
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    if this.scroll_drag.take().is_some() || this.hbar_drag.take().is_some() {
                        cx.notify();
                    }
                    if std::mem::take(&mut this.split_drag) {
                        this.persisted.split_ratio = Some(this.split_ratio);
                        this.persisted.save();
                        cx.notify();
                    }
                    if std::mem::take(&mut this.resizing) {
                        this.persisted.sidebar_w = Some(this.sidebar_w);
                        this.persisted.save();
                        cx.notify();
                    }
                }),
            )
            .map(|d| {
                if focus {
                    return d.child(self.render_focus_line(window, cx)).child(self.render_diff_pane(window, cx));
                }
                let body = if start {
                    self.render_start_page(window, cx)
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .px(theme::PAD)
                        // Room for the titles that sit on the top border and labels on the bottom one.
                        .pt(px(12.))
                        .pb(px(16.))
                        .when(side, |d| d.child(self.render_sidebar(cx)).child(self.render_grip(cx)))
                        .child(self.render_diff_pane(window, cx))
                        .into_any_element()
                };
                d.child(self.render_top(window, cx)).child(body)
            })
            .children(self.render_foot(cx))
            .children(self.render_overlay(cx))
            .children(super::frame::windows_buttons(focus, window))
    }
}

impl Kerf {
    pub fn showing_collapsed_generated(&self) -> bool {
        match &self.diff {
            DiffState::Ready(l) => l.target.change.is_generated() && !self.shown_generated.contains(&l.target.key()),
            _ => false,
        }
    }
}

#[derive(Default)]
struct Node<'a> {
    dirs: std::collections::BTreeMap<&'a str, Node<'a>>,
    files: Vec<usize>,
    /// Changed files anywhere below this directory.
    count: usize,
}

/// Directory tree rows for `visible` changes (indices into `changes`, sorted by path).
/// Folders come first; single-child folder chains merge into one row (`src/ui/`, like Zed);
/// children of collapsed folders are omitted.
pub fn tree_rows(changes: &[Change], visible: &[usize], collapsed: &HashSet<String>) -> Vec<ListRow> {
    let mut root = Node::default();
    for &i in visible {
        let parts: Vec<&str> = changes[i].path.split('/').collect();
        let mut node = &mut root;
        for dir in &parts[..parts.len() - 1] {
            node = node.dirs.entry(dir).or_default();
            node.count += 1;
        }
        node.files.push(i);
    }
    let mut rows = Vec::new();
    flatten(&root, "", 0, collapsed, &mut rows);
    rows
}

fn flatten(node: &Node<'_>, prefix: &str, depth: usize, collapsed: &HashSet<String>, rows: &mut Vec<ListRow>) {
    for (name, mut child) in node.dirs.iter().map(|(n, c)| (n.to_string(), c)) {
        let mut label = name;
        let mut path = if prefix.is_empty() { label.clone() } else { format!("{prefix}/{label}") };
        while child.files.is_empty() && child.dirs.len() == 1 {
            let (n2, c2) = child.dirs.iter().next().unwrap();
            label = format!("{label}/{n2}");
            path = format!("{path}/{n2}");
            child = c2;
        }
        let is_collapsed = collapsed.contains(&path);
        rows.push(ListRow::Dir { path: path.clone(), name: label, depth, collapsed: is_collapsed, files: child.count });
        if !is_collapsed {
            flatten(child, &path, depth + 1, collapsed, rows);
        }
    }
    rows.extend(node.files.iter().map(|&change| ListRow::File { change, depth }));
}

fn row_identity(r: &ListRow) -> String {
    match r {
        ListRow::Aside(i) => format!("aside:{i}"),
        ListRow::Dir { path, .. } => format!("d:{path}"),
        ListRow::File { change, .. } => format!("f:{change}"),
        ListRow::Quiet { .. } => "quiet".into(),
        ListRow::Notice(n) => format!("n:{n}"),
    }
}

/// Line numbers of a diff row, or `None` for rows that are not code.
pub fn row_line(l: &Loaded, row: usize) -> Option<(Option<u32>, Option<u32>)> {
    match l.rows.rows.get(row)? {
        diff::Row::Line { idx, .. } => Some((l.fd.lines[*idx].old_no, l.fd.lines[*idx].new_no)),
        diff::Row::Pair { left, right } => Some((
            left.as_ref().and_then(|c| l.fd.lines[c.idx].old_no),
            right.as_ref().and_then(|c| l.fd.lines[c.idx].new_no),
        )),
        _ => None,
    }
}

/// Where a newly opened file goes: `(index, replace?)`. An unpinned (preview) active tab is
/// replaced; otherwise the new tab is inserted right after the active one (or appended).
pub fn place_tab(pinned: &[bool], active: Option<usize>) -> (usize, bool) {
    match active {
        Some(a) if a < pinned.len() && !pinned[a] => (a, true),
        Some(a) if a < pinned.len() => (a + 1, false),
        _ => (pinned.len(), false),
    }
}

/// Rows left above a change when jumping to it: its context stays in view.
const AIR: usize = 4;

/// Commits offered in the picker (newest across local branches).
const RECENT_COMMITS: usize = 300;
/// Commits listed in the picker when the query is empty.
const COMMITS_WHEN_EMPTY: usize = 30;

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn commit_label(c: &CommitInfo) -> String {
    format!("{} {}", c.short(), c.summary)
}

/// Builds picker entries: refs (grouped when the query is empty) then recent commits.
/// With a query, everything is ranked together; SHA-prefix hits on commits rank first.
/// A query that looks like a revision (hex ≥ 4, or contains `~ ^ @`) also offers `Raw`.
pub fn picker_items(query: &str, refs: &[RefInfo], commits: &[CommitInfo]) -> Vec<(PickItem, Vec<usize>)> {
    let mut out: Vec<(PickItem, i64, Vec<usize>)> = refs
        .iter()
        .enumerate()
        .filter_map(|(i, r)| fuzzy(query, &r.name).map(|(s, pos)| (PickItem::Ref(i), s, pos)))
        .collect();
    let q = query.to_lowercase();
    for (i, c) in commits.iter().enumerate() {
        if query.is_empty() {
            if i < COMMITS_WHEN_EMPTY {
                out.push((PickItem::Commit(i), i64::MIN, Vec::new()));
            }
            continue;
        }
        let sha = c.oid.to_string();
        if is_hex(&q) && q.len() >= 4 && sha.starts_with(&q) {
            out.push((PickItem::Commit(i), 10_000, (0..q.len().min(7)).collect()));
        } else if let Some((s, pos)) = fuzzy(query, &commit_label(c)) {
            // Commits rank below refs with the same score: branch names are the common case.
            out.push((PickItem::Commit(i), s - 50, pos));
        }
    }
    if !query.is_empty() {
        out.sort_by_key(|x| std::cmp::Reverse(x.1));
    }
    let revish = (is_hex(&q) && q.len() >= 4) || query.contains(['~', '^', '@']);
    let exact_sha = out.iter().any(|(it, s, _)| matches!(it, PickItem::Commit(_)) && *s == 10_000);
    if revish && !exact_sha {
        out.push((PickItem::Raw(query.to_string()), 0, Vec::new()));
    }
    out.into_iter().map(|(i, _, p)| (i, p)).collect()
}

fn digits(n: u32) -> usize {
    n.max(1).to_string().len().max(3)
}

fn widest(fd: &FileDiff, rows: &Rows) -> Option<usize> {
    let mut best = (0usize, None);
    for (i, row) in rows.rows.iter().enumerate() {
        let len = match row {
            diff::Row::Line { idx, .. } => fd.lines[*idx].range.len(),
            diff::Row::Pair { left, right } => {
                let l = left.as_ref().map(|c| fd.lines[c.idx].range.len()).unwrap_or(0);
                let r = right.as_ref().map(|c| fd.lines[c.idx].range.len()).unwrap_or(0);
                l.max(r)
            }
            _ => 0,
        };
        if len > best.0 {
            best = (len, Some(i));
        }
    }
    best.1
}

/// Subsequence fuzzy match. Returns (score, matched char positions). Empty query matches all.
pub fn fuzzy(query: &str, text: &str) -> Option<(i64, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    let q: Vec<char> = query.to_lowercase().chars().collect();
    let t: Vec<char> = text.chars().collect();
    let tl: Vec<char> = text.to_lowercase().chars().collect();
    if tl.len() != t.len() {
        return None;
    }
    let mut pos = Vec::with_capacity(q.len());
    let mut qi = 0;
    let mut score: i64 = 0;
    let mut last: Option<usize> = None;
    for (i, c) in tl.iter().enumerate() {
        if qi < q.len() && *c == q[qi] {
            score += 10;
            if last == Some(i.wrapping_sub(1)) {
                score += 15; // consecutive
            }
            if i == 0 || matches!(t[i - 1], '/' | '-' | '_' | '.') {
                score += 20; // word start
            }
            pos.push(i);
            last = Some(i);
            qi += 1;
        }
    }
    if qi < q.len() {
        return None;
    }
    score -= t.len() as i64; // prefer shorter names
    Some((score, pos))
}

/// Last-resort monospace font when none of `theme::FONT_CANDIDATES` is installed.
fn fallback_font() -> &'static str {
    if cfg!(windows) {
        "Consolas"
    } else if cfg!(target_os = "macos") {
        "Menlo"
    } else {
        "monospace"
    }
}

#[cfg(test)]
mod tests {
    use super::{fuzzy, tree_rows, ListRow};
    use crate::git::{Change, ChangeStatus};
    use std::collections::HashSet;

    fn ch(path: &str) -> Change {
        Change {
            status: ChangeStatus::Modified,
            path: path.into(),
            old_path: None,
            old_oid: None,
            new_oid: None,
            old_mode: 0o100644,
            new_mode: 0o100644,
            similarity: None,
            binary: false,
            additions: Some(1),
            deletions: Some(0),
        }
    }

    fn render(rows: &[ListRow], changes: &[Change]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                ListRow::Dir { name, depth, collapsed, .. } => {
                    format!("{}{}{}/", "  ".repeat(*depth), if *collapsed { "+" } else { "" }, name)
                }
                ListRow::File { change, depth } => {
                    format!("{}{}", "  ".repeat(*depth), changes[*change].path.rsplit('/').next().unwrap())
                }
                _ => "?".into(),
            })
            .collect()
    }

    #[test]
    fn tree_groups_by_directory() {
        let changes: Vec<Change> =
            ["README.md", "src/a/x.rs", "src/a/y.rs", "src/b.rs", "tests/t.rs"].iter().map(|p| ch(p)).collect();
        let visible: Vec<usize> = (0..changes.len()).collect();
        let rows = tree_rows(&changes, &visible, &HashSet::new());
        assert_eq!(
            render(&rows, &changes),
            ["src/", "  a/", "    x.rs", "    y.rs", "  b.rs", "tests/", "  t.rs", "README.md"]
        );
    }

    #[test]
    fn tree_same_name_dirs_under_different_parents() {
        let changes: Vec<Change> = ["a/lib/x.rs", "b/lib/y.rs"].iter().map(|p| ch(p)).collect();
        let rows = tree_rows(&changes, &[0, 1], &HashSet::new());
        assert_eq!(render(&rows, &changes), ["a/lib/", "  x.rs", "b/lib/", "  y.rs"]);
    }

    #[test]
    fn tree_compresses_single_child_chains_and_counts_files() {
        let changes: Vec<Change> = ["src/ui/app.rs", "src/ui/mod.rs", "src/git/mod.rs"].iter().map(|p| ch(p)).collect();
        let rows = tree_rows(&changes, &[0, 1, 2], &HashSet::new());
        assert_eq!(render(&rows, &changes), ["src/", "  git/", "    mod.rs", "  ui/", "    app.rs", "    mod.rs"]);
        let deep: Vec<Change> = ["a/b/c/d.rs"].iter().map(|p| ch(p)).collect();
        let rows = tree_rows(&deep, &[0], &HashSet::new());
        assert_eq!(render(&rows, &deep), ["a/b/c/", "  d.rs"]);
        match &rows[0] {
            ListRow::Dir { path, files, .. } => assert_eq!((path.as_str(), *files), ("a/b/c", 1)),
            _ => panic!(),
        }
    }

    #[test]
    fn tree_hides_children_of_collapsed_dir() {
        let changes: Vec<Change> = ["src/a/x.rs", "src/b.rs", "z.rs"].iter().map(|p| ch(p)).collect();
        let collapsed: HashSet<String> = ["src".to_string()].into();
        let rows = tree_rows(&changes, &[0, 1, 2], &collapsed);
        assert_eq!(render(&rows, &changes), ["+src/", "z.rs"]);
    }

    fn refs_and_commits() -> (Vec<crate::git::RefInfo>, Vec<crate::git::CommitInfo>) {
        use crate::git::{CommitInfo, RefInfo, RefKind};
        use git2::Oid;
        let oid = |h: &str| Oid::from_str(&format!("{h:0<40}")).unwrap();
        let r = |n: &str| RefInfo {
            name: n.into(),
            kind: RefKind::Local,
            target: oid("1"),
            summary: String::new(),
            time: 0,
            is_head: false,
        };
        let c = |h: &str, s: &str| CommitInfo {
            oid: oid(h),
            summary: s.into(),
            message: s.into(),
            author: "a".into(),
            time: 0,
            parent_count: 1,
        };
        (vec![r("main"), r("feature/login")], vec![c("abc1234", "fix login bug"), c("def5678", "add readme")])
    }

    #[test]
    fn preview_tab_is_replaced_pinned_tab_is_kept() {
        use super::place_tab;
        assert_eq!(place_tab(&[], None), (0, false)); // first tab
        assert_eq!(place_tab(&[false], Some(0)), (0, true)); // replace preview
        assert_eq!(place_tab(&[true], Some(0)), (1, false)); // after pinned
        assert_eq!(place_tab(&[true, true, true], Some(1)), (2, false)); // right after active
        assert_eq!(place_tab(&[true, false], Some(1)), (1, true));
    }

    #[test]
    fn picker_empty_query_lists_refs_then_commits() {
        use super::{picker_items, PickItem};
        let (refs, commits) = refs_and_commits();
        let items: Vec<PickItem> = picker_items("", &refs, &commits).into_iter().map(|(i, _)| i).collect();
        assert_eq!(items, [PickItem::Ref(0), PickItem::Ref(1), PickItem::Commit(0), PickItem::Commit(1)]);
    }

    #[test]
    fn picker_sha_prefix_ranks_commit_first() {
        use super::{picker_items, PickItem};
        let (refs, commits) = refs_and_commits();
        let items = picker_items("def5", &refs, &commits);
        assert_eq!(items[0].0, PickItem::Commit(1));
        assert!(!items.iter().any(|(i, _)| matches!(i, PickItem::Raw(_))));
    }

    #[test]
    fn picker_searches_commit_subjects_and_offers_raw_revisions() {
        use super::{picker_items, PickItem};
        let (refs, commits) = refs_and_commits();
        let items: Vec<PickItem> = picker_items("readme", &refs, &commits).into_iter().map(|(i, _)| i).collect();
        assert_eq!(items, [PickItem::Commit(1)]);
        let raw = picker_items("HEAD~3", &refs, &commits);
        assert_eq!(raw.last().unwrap().0, PickItem::Raw("HEAD~3".into()));
        let unknown_sha = picker_items("9999999", &refs, &commits);
        assert_eq!(unknown_sha.last().unwrap().0, PickItem::Raw("9999999".into()));
    }

    #[test]
    fn fuzzy_matches_subsequence_and_prefers_word_starts() {
        assert!(fuzzy("fl", "feature/login").is_some());
        assert!(fuzzy("xyz", "feature/login").is_none());
        let a = fuzzy("login", "feature/login").unwrap().0;
        let b = fuzzy("login", "feature/lxoxgxixn").unwrap().0;
        assert!(a > b);
    }
}
