//! Plain diffs outside git — a live side-by-side diff editor (Meld / VS Code style).
//!
//! Both sides are always editable. Every edit re-aligns the two texts (`crate::align`):
//! changed lines are tinted, words emphasised, and filler rows keep matching lines level.
//! Both editors share one scroll handle, so they scroll together. Nothing is written to disk.

use super::app::{Input, Kerf, Scratch, ScratchSide, Side, Target, Which};
use super::editor::{Editor, EditorEvent};
use super::scrollbar::Bar;
use super::widgets::{self, boxed, link, on_bottom, on_top};
use crate::align::{align, Aligned, RowKind};
use crate::live_rows::{LiveRows, Shown};
use crate::text_file::{self, About};
use crate::theme;
use gpui::{
    div, prelude::*, px, relative, AnyElement, App, Context, Entity, PathPromptOptions, ScrollStrategy, Subscription,
    Task, UniformListScrollHandle, Window,
};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Above this many total lines the diff runs on a background thread.
const SYNC_LINES: usize = 20_000;
/// Space in a box above and below its text.
const TEXT_TOP: f32 = 14.;
const TEXT_BOTTOM: f32 = 12.;
const PLACEHOLDER: [&str; 2] = ["The old text: type or paste (⌘V)", "The new text: type or paste (⌘V)"];

/// The two editors of a plain diff and their live alignment.
pub struct EditorPair {
    pub left: Entity<Editor>,
    pub right: Entity<Editor>,
    /// Shared by both editors: one scroll moves both sides.
    pub scroll: UniformListScrollHandle,
    pub sources: [Option<Source>; 2],
    pub aligned: Option<Arc<Aligned>>,
    /// The rows on screen: folds and wrapped lines.
    pub live: Option<Arc<LiveRows>>,
    /// Folds a person opened.
    pub shown: Shown,
    /// Sides whose text changed since the last alignment.
    stale: [bool; 2],
    /// Side whose caret has to be in view once the rows are known.
    reveal: Option<usize>,
    /// Width of the longest line, while lines are not wrapped.
    text_w: f32,
    /// The line on the start page that this compare made. Other files here change that line.
    noted: Option<(PathBuf, PathBuf)>,
    /// A file that was asked for and is not there.
    pub missing: Option<Missing>,
    /// What the rows and lists say about it, as of the latest edit.
    pub facts: Facts,
    /// The change `n` / `p` stand on.
    pub at: Option<usize>,
    /// When it was last opened (`state::now`).
    pub touched: u64,
    /// Rows at the last drawing.
    drawn: usize,
    generation: u64,
    _task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// The file one side was read from, and the buffer's version right after reading.
#[derive(Clone)]
pub struct Source {
    pub path: PathBuf,
    pub about: About,
    version: u64,
}

/// `kerf .env.exmaple .env`: said on screen until that side is filled.
#[derive(Clone)]
pub struct Missing {
    pub side: Side,
    pub name: String,
    /// A file beside it with almost the same name.
    pub near: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub struct Facts {
    /// Rows of every change.
    pub changes: Vec<Range<usize>>,
    pub empty: [bool; 2],
    /// Typed into since the file was read.
    pub edited: [bool; 2],
    /// First words of a text that came from no file.
    pub snippet: String,
    /// The texts are equal: how equal the files are.
    pub same: &'static str,
    /// What the text itself does not show: other line ends, stored another way.
    pub note: Option<String>,
}

impl EditorPair {
    /// What a side is, when it is a file without text in it.
    pub fn not_text(&self, i: usize) -> Option<&str> {
        self.sources[i].as_ref().and_then(|s| s.about.not_text.as_deref())
    }

    pub fn any_not_text(&self) -> bool {
        self.not_text(0).is_some() || self.not_text(1).is_some()
    }

    /// Both sides have a text to compare.
    pub fn both(&self) -> bool {
        self.facts.empty == [false, false]
    }

    /// Number of changes for the start page; `None` when a number would not be the whole truth.
    fn result(&self) -> Option<usize> {
        let n = self.aligned.as_ref().map(|_| self.facts.changes.len())?;
        let honest = !self.any_not_text() && (n > 0 || self.facts.same == "no difference");
        honest.then_some(n)
    }

    /// Where the changed words of change `i` start on side `s`: line and byte. They can be far
    /// inside a long line.
    fn first_words(&self, i: usize, s: usize) -> Option<(usize, usize)> {
        let a = self.aligned.as_ref()?;
        let row = [&a.left, &a.right][s].get(self.facts.changes.get(i)?.start)?;
        Some((row.line?, row.emph.first()?.start))
    }

    /// Brings the changed words into view sideways, and says which row on screen they are in.
    fn show_change(&self, i: usize, cx: &App) -> Option<usize> {
        let (s, (line, byte)) = (0..2).find_map(|s| Some((s, self.first_words(i, s)?)))?;
        Some(self.editors()[s].read(cx).show_at(line, byte))
    }

    fn editors(&self) -> [&Entity<Editor>; 2] {
        [&self.left, &self.right]
    }

    /// First row on screen.
    pub fn top(&self) -> usize {
        let rows = self.live.as_ref().map(|l| l.rows.len()).unwrap_or(0);
        super::scrollbar::metrics(&self.scroll, rows, f32::from(theme::ROW_CODE)).top_row()
    }
}

/// `(words when the texts are equal, what else is different about the files)`.
fn beyond_the_text(files: Option<(&About, &About)>, same_lines: bool, equal: bool) -> (&'static str, Option<String>) {
    if equal && !same_lines {
        return ("only white space differs", None);
    }
    let Some((a, b)) = files else { return ("no difference", None) };
    let (mut words, mut parts) = ("no difference", Vec::new());
    if a.encoding != b.encoding {
        words = "same text, stored in another way";
        parts.push(format!("stored as {} and {}", a.encoding, b.encoding));
    }
    if let (Some(x), Some(y)) = (a.eol.filter(|_| a.eol != b.eol), b.eol) {
        words = "same text, other line ends";
        parts.push(format!("line ends are {} and {}", x.name(), y.name()));
    }
    let note = (!parts.is_empty()).then(|| {
        let start = if equal { "The text is the same, the files are not" } else { "Not only the text differs" };
        format!("{start}: {}", parts.join(", "))
    });
    (words, note)
}

/// Where to scroll both texts.
pub enum To {
    By(isize),
    Start,
    End,
}

pub fn tilde(path: &str) -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    if !home.is_empty() && path.starts_with(&home) {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

pub fn read_side(path: &Path) -> anyhow::Result<ScratchSide> {
    let path = super::state::clean_path(path);
    Ok(ScratchSide { file: Arc::new(text_file::read(&std::fs::read(&path)?)), path })
}

/// Files a tool made for one look (`git difftool`) are gone tomorrow: not worth remembering.
fn passing(path: &Path) -> bool {
    !cfg!(test) && path.starts_with(super::state::clean_path(&std::env::temp_dir()))
}

fn side_index(side: Side) -> usize {
    match side {
        Side::Left => 0,
        Side::Right => 1,
    }
}

impl Kerf {
    fn next_scratch(&mut self) -> Scratch {
        self.scratch_seq += 1;
        Scratch { id: self.scratch_seq, left: None, right: None }
    }

    /// ⌘N — empty live diff; start typing on the left.
    pub fn new_scratch(&mut self, cx: &mut Context<Self>) {
        let s = self.next_scratch();
        self.open_target(Target::scratch(s), true, cx);
    }

    /// Live diff of two files (Compare Files, `kerf a b`). Editable in memory only.
    pub fn open_files_diff(&mut self, a: PathBuf, b: PathBuf, cx: &mut Context<Self>) {
        let (a, b) = (super::state::clean_path(&a), super::state::clean_path(&b));
        // Open already: go there, with what is in the files now.
        if let Some(id) = self.compare_of(&a, &b) {
            self.show_compare(id, cx);
            return self.read_again(id, false, cx);
        }
        self.open_files(vec![a, b], cx);
    }

    /// One or two files, in the empty compare on screen or in a new one.
    fn open_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut read = Vec::new();
        for path in files.iter().take(2) {
            match read_side(path) {
                Ok(v) => read.push(Some(v)),
                Err(e) => {
                    self.flash(format!("Could not read {}: {e}", tilde(&path.display().to_string())), cx);
                    read.push(None);
                }
            }
        }
        if read.iter().all(Option::is_none) {
            return;
        }
        let blank = self
            .active_scratch_id()
            .filter(|id| self.in_compare() && self.editors.get(id).is_some_and(|p| p.facts.empty == [true, true]));
        if let Some(id) = blank {
            for (side, v) in [Side::Left, Side::Right].into_iter().zip(read) {
                if let Some(v) = v {
                    self.load_side(id, side, v, cx);
                }
            }
            return;
        }
        let mut s = self.next_scratch();
        let mut read = read.into_iter();
        s.left = read.next().flatten();
        s.right = read.next().flatten();
        self.open_target(Target::scratch(s), true, cx);
    }

    /// Files named in the terminal, when not both of them are there.
    pub fn open_named(&mut self, files: [Option<PathBuf>; 2], missing: Option<Missing>, cx: &mut Context<Self>) {
        let mut s = self.next_scratch();
        for (slot, path) in [&mut s.left, &mut s.right].into_iter().zip(files) {
            let Some(path) = path else { continue };
            match read_side(&path) {
                Ok(v) => *slot = Some(v),
                Err(e) => self.flash(format!("Could not read {}: {e}", tilde(&path.display().to_string())), cx),
            }
        }
        self.missing = missing;
        self.open_target(Target::scratch(s), true, cx);
    }

    /// The file that was meant.
    fn open_near(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(m) = self.editors.get(&id).and_then(|p| p.missing.clone()) else { return };
        match m.near.as_deref().map(read_side) {
            Some(Ok(v)) => self.load_side(id, m.side, v, cx),
            Some(Err(e)) => self.flash(format!("Could not read file: {e}"), cx),
            None => {}
        }
    }

    /// Files dragged onto the window. `side`: the text they were let go over.
    pub fn dropped_files(&mut self, paths: &[PathBuf], side: Option<Side>, cx: &mut Context<Self>) {
        self.close_overlays();
        let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file()).cloned().collect();
        match files.as_slice() {
            [] => {
                if let Some(dir) = paths.iter().find(|p| p.is_dir()) {
                    self.open_repo(dir.clone(), cx);
                }
            }
            [one] => match self.active_scratch_id().filter(|_| self.in_compare()) {
                Some(id) => {
                    let side = side.unwrap_or_else(|| self.free_side(id));
                    match read_side(one) {
                        Ok(v) => self.load_side(id, side, v, cx),
                        Err(e) => self.flash(format!("Could not read file: {e}"), cx),
                    }
                }
                None => self.open_files(files, cx),
            },
            [a, b, rest @ ..] => {
                self.open_files_diff(a.clone(), b.clone(), cx);
                if !rest.is_empty() {
                    self.flash("Two files at a time: the first two are compared", cx);
                }
            }
        }
    }

    /// The first empty side, else the new one.
    fn free_side(&self, id: u64) -> Side {
        match self.editors.get(&id).map(|p| p.facts.empty) {
            Some([true, _]) => Side::Left,
            _ => Side::Right,
        }
    }

    /// ⌥⌘N — pick two files (or one; the other side stays empty to type or open into).
    pub fn prompt_compare_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Compare (select 2 files)".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |this, cx| {
                let mut it = paths.into_iter();
                match (it.next(), it.next()) {
                    (Some(a), Some(b)) => this.open_files_diff(a, b, cx),
                    (Some(a), None) => this.open_files(vec![a], cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn active_scratch(&self) -> Option<Arc<Scratch>> {
        self.active_tab.and_then(|a| self.tabs.get(a)).and_then(|t| t.target.scratch.clone())
    }

    pub fn active_scratch_id(&self) -> Option<u64> {
        self.active_scratch().map(|s| s.id)
    }

    /// Scroll handle + view rows of the active live diff (for the shared scrollbar).
    pub fn live_scroll(&self) -> Option<(&UniformListScrollHandle, usize)> {
        let p = self.editors.get(&self.active_scratch_id()?)?;
        Some((&p.scroll, p.live.as_ref().map(|l| l.rows.len()).unwrap_or(0)))
    }

    // ───────────────────────────── editors ─────────────────────────────

    /// Creates the two editors for a plain diff the first time it is shown.
    pub fn ensure_editors(&mut self, sc: &Scratch, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.editors.get(&sc.id) {
            // How many characters fit is known only after the first drawing, and after a resize.
            let cols = self.cols(p, cx);
            if p.live.as_ref().is_some_and(|l| l.cols != cols) {
                self.lay_out(sc.id, cx);
            }
        }
        if let Some(p) = self.editors.get_mut(&sc.id) {
            // The bars on the right know the height of a text only after it was laid out once.
            let rows = p.live.as_ref().map(|l| l.rows.len()).unwrap_or(0);
            if std::mem::replace(&mut p.drawn, rows) != rows {
                window.defer(cx, |window, _| window.refresh());
            }
            return;
        }
        let text = |side: &Option<ScratchSide>| side.as_ref().map(|s| s.file.text.clone()).unwrap_or_default();
        let (lt, rt) = (text(&sc.left), text(&sc.right));
        let scroll = UniformListScrollHandle::new();
        let font = self.font.clone();
        let (f2, s2) = (font.clone(), scroll.clone());
        let left = cx.new(|cx| Editor::new(&lt, font, &widgets::keys(PLACEHOLDER[0]), scroll.clone(), true, cx));
        let right = cx.new(|cx| Editor::new(&rt, f2, &widgets::keys(PLACEHOLDER[1]), s2, false, cx));
        let source = |side: &Option<ScratchSide>, e: &Entity<Editor>, cx: &App| {
            side.as_ref().map(|s| Source {
                path: s.path.clone(),
                about: s.file.about.clone(),
                version: e.read(cx).buffer.version,
            })
        };
        let sources = [source(&sc.left, &left, cx), source(&sc.right, &right, cx)];
        let id = sc.id;
        let subs = [&left, &right]
            .into_iter()
            .map(|e| {
                let who = e.entity_id();
                cx.subscribe_in(e, window, move |this, _, ev: &EditorEvent, window, cx| {
                    this.editor_event(id, who, ev, window, cx)
                })
            })
            .collect();
        // A fresh diff starts with the caret in the left editor, unless a text comes along.
        let pasted = self.pasted.take();
        if sc.left.is_none() && sc.right.is_none() && pasted.is_none() {
            left.read(cx).focus(window);
        }
        let pair = EditorPair {
            left,
            right,
            scroll,
            sources,
            aligned: None,
            live: None,
            shown: Default::default(),
            stale: [false, false],
            reveal: None,
            text_w: 0.,
            noted: None,
            missing: self.missing.take(),
            facts: Facts { empty: [true, true], ..Default::default() },
            at: None,
            touched: 0,
            drawn: 0,
            generation: 0,
            _task: None,
            _subs: subs,
        };
        self.editors.insert(id, pair);
        if let Some(text) = pasted {
            self.replace_side(id, Side::Left, &text, cx);
        }
        self.recompute_live(id, cx);
        self.note_compare(id);
        window.defer(cx, |window, _| window.refresh());
    }

    fn editor_event(
        &mut self,
        id: u64,
        who: gpui::EntityId,
        ev: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.editors.get_mut(&id) else { return };
        let i = usize::from(p.right.entity_id() == who);
        let e = p.editors()[i].clone();
        match ev {
            EditorEvent::Changed => {
                p.stale[i] = true;
                p.reveal = e.read(cx).is_focused(window).then_some(i);
                self.recompute_live(id, cx)
            }
            EditorEvent::Blur => window.focus(&self.focus),
            EditorEvent::Submit => {}
            EditorEvent::Moved => {
                let e = e.read(cx);
                let line = e.buffer.caret().row;
                if p.live.as_ref().is_some_and(|l| l.is_folded(e.row_of(line))) {
                    p.shown[i].insert(line);
                    self.lay_out(id, cx);
                    if let Some(p) = self.editors.get(&id) {
                        p.editors()[i].update(cx, |e, _| e.reveal_caret());
                    }
                }
            }
            // One text is in. The next ⌘V is for the other side; with both there, the keys are back.
            EditorEvent::Filled => {
                e.update(cx, |e, _| e.buffer.set_caret(Default::default(), false));
                p.reveal = None;
                p.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
                let other = p.editors()[1 - i].read(cx);
                if other.buffer.is_empty() && p.not_text(1 - i).is_none() {
                    other.focus(window);
                } else {
                    window.focus(&self.focus);
                }
                cx.notify();
            }
            EditorEvent::Unfold(row) => self.unfold(id, *row, cx),
        }
    }

    /// Opens the fold that aligned row `row` is in.
    pub fn unfold(&mut self, id: u64, row: usize, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get_mut(&id) else { return };
        let Some(a) = p.aligned.clone().filter(|_| p.live.as_ref().is_some_and(|l| l.is_folded(row))) else { return };
        for (set, rows) in p.shown.iter_mut().zip([&a.left, &a.right]) {
            set.extend(rows.get(row).and_then(|r| r.line));
        }
        self.lay_out(id, cx);
    }

    /// Characters in a row, when long lines are wrapped and the width is known.
    fn cols(&self, p: &EditorPair, cx: &App) -> Option<usize> {
        (!self.persisted.compare_long).then(|| p.left.read(cx).cols_that_fit()).flatten()
    }

    /// Works out the rows on screen anew. What a person looks at stays where it is.
    pub fn lay_out(&mut self, id: u64, cx: &mut Context<Self>) {
        let typing_in = self.typing_in;
        let fold = !self.persisted.compare_all;
        let Some(cols) = self.editors.get(&id).map(|p| self.cols(p, cx)) else { return };
        let Some(p) = self.editors.get_mut(&id) else { return };
        let Some(a) = p.aligned.clone() else { return };
        // The change stood on when it is in view, else the first row.
        let top = p.top();
        let keep = p.live.as_ref().map(|l| {
            let change = p.at.and_then(|i| p.facts.changes.get(i)).map(|c| c.start);
            let seen = |r: &usize| l.start(*r) >= top && l.start(*r) < top + 40;
            let row = change.filter(seen).unwrap_or_else(|| l.row_at(top));
            (row, l.start(row).saturating_sub(top))
        });
        let (left, right) = (p.left.clone(), p.right.clone());
        let carets = [&left, &right].map(|e| (Some(e.entity_id()) == typing_in).then(|| e.read(cx).buffer.caret().row));
        let live = {
            let lines = [left.read(cx).buffer.lines(), right.read(cx).buffer.lines()];
            Arc::new(LiveRows::new(&a, lines, cols, fold, &mut p.shown, carets))
        };
        if let Some((row, above)) = keep {
            let to = live.start(row).saturating_sub(above);
            if to != top {
                p.scroll.scroll_to_item_strict(to, ScrollStrategy::Top);
            }
        }
        let width = if cols.is_some() { 0. } else { p.text_w };
        p.live = Some(live.clone());
        for e in [left, right] {
            e.update(cx, |e, cx| {
                e.min_row_w = width;
                e.set_live(live.clone(), cx)
            });
        }
        cx.notify();
    }

    /// `e`: every line, or only the changes.
    pub fn toggle_compare_lines(&mut self, cx: &mut Context<Self>) {
        self.persisted.compare_all = !self.persisted.compare_all;
        self.persisted.save();
        let ids: Vec<u64> = self.editors.keys().copied().collect();
        for id in ids {
            if let Some(p) = self.editors.get_mut(&id) {
                p.shown = Default::default();
            }
            self.lay_out(id, cx);
        }
    }

    /// `z` in a compare. It has its own setting: most compared lines are longer than half a window.
    pub fn toggle_compare_wrap(&mut self, cx: &mut Context<Self>) {
        self.persisted.compare_long = !self.persisted.compare_long;
        self.persisted.save();
        let ids: Vec<u64> = self.editors.keys().copied().collect();
        for id in ids {
            self.lay_out(id, cx);
            // One long row again: the change stood on may be far to the right.
            if let Some(p) = self.editors.get(&id).filter(|_| self.persisted.compare_long) {
                p.at.and_then(|i| p.show_change(i, cx));
            }
        }
    }

    fn editor(&self, id: u64, side: Side) -> Option<Entity<Editor>> {
        let p = self.editors.get(&id)?;
        Some(match side {
            Side::Left => p.left.clone(),
            Side::Right => p.right.clone(),
        })
    }

    /// Re-aligns both sides after an edit. Small texts: immediately; large: in background.
    pub fn recompute_live(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get_mut(&id) else { return };
        p.generation += 1;
        let generation = p.generation;
        let (l, r) = (p.left.read(cx).buffer.lines().to_vec(), p.right.read(cx).buffer.lines().to_vec());
        let ignore_ws = self.ignore_ws;
        if l.len() + r.len() <= SYNC_LINES {
            let a = align(&l, &r, ignore_ws);
            self.apply_alignment(id, a, cx);
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            // Off the UI thread: give the diff room for an exact result.
            let a = cx
                .background_executor()
                .spawn(async move { crate::align::align_within(&l, &r, ignore_ws, std::time::Duration::from_secs(5)) })
                .await;
            this.update(cx, |this, cx| {
                if this.editors.get(&id).is_some_and(|p| p.generation == generation) {
                    this.apply_alignment(id, a, cx);
                }
            })
            .ok();
        });
        if let Some(p) = self.editors.get_mut(&id) {
            p._task = Some(task);
        }
    }

    fn apply_alignment(&mut self, id: u64, a: Aligned, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get_mut(&id) else { return };
        let a = Arc::new(a);
        let (left, right) = (p.left.clone(), p.right.clone());
        p.aligned = Some(a.clone());
        p.at = None;
        for (set, stale) in p.shown.iter_mut().zip(std::mem::take(&mut p.stale)) {
            if stale {
                set.clear();
            }
        }
        // Emptied by hand: the side is free again, not that file any more.
        for (i, e) in [&left, &right].into_iter().enumerate() {
            let b = &e.read(cx).buffer;
            if b.is_empty() && p.sources[i].as_ref().is_some_and(|s| s.version != b.version) {
                p.sources[i] = None;
            }
        }
        p.facts = {
            let (l, r) = (&left.read(cx).buffer, &right.read(cx).buffer);
            let edited = |s: &Option<Source>, version: u64| s.as_ref().is_some_and(|s| s.version != version);
            let typed =
                [(&p.sources[0], l), (&p.sources[1], r)].into_iter().find(|(s, b)| s.is_none() && !b.is_empty());
            let first = typed.and_then(|(_, b)| b.lines().iter().find(|l| !l.trim().is_empty()));
            let edited = [edited(&p.sources[0], l.version), edited(&p.sources[1], r.version)];
            let files = match &p.sources {
                [Some(a), Some(b)] if edited == [false, false] && !p.any_not_text() => Some((&a.about, &b.about)),
                _ => None,
            };
            let (same, note) = beyond_the_text(files, l.lines() == r.lines(), a.identical());
            Facts {
                changes: a.changes(),
                empty: [l.is_empty(), r.is_empty()],
                edited,
                same,
                note,
                snippet: first.map(|l| l.trim().chars().take(80).collect()).unwrap_or_default(),
            }
        };
        if p.missing.as_ref().is_some_and(|m| !p.facts.empty[side_index(m.side)]) {
            p.missing = None;
        }
        self.note_result(id);
        // Same gutter and row width on both sides so horizontal scrolling stays in lockstep.
        let (lw, rw) = (left.read(cx).widest_chars(), right.read(cx).widest_chars());
        let digits = left.read(cx).buffer.line_count().max(right.read(cx).buffer.line_count()).to_string().len().max(3);
        let char_w = left.read(cx).char_w;
        let min_w = (digits as f32 * char_w + 20.) + 8. + lw.max(rw) as f32 * char_w + 40.;
        // One text alone is not a deletion: no colour until there is something to compare it with.
        let plain = !self.editors.get(&id).is_some_and(|p| p.both());
        for (e, mut rows) in [(&left, a.left.clone()), (&right, a.right.clone())] {
            if plain {
                rows.iter_mut().for_each(|r| r.kind = if r.line.is_some() { RowKind::Same } else { r.kind });
            }
            let rows = Arc::new(rows);
            e.update(cx, |e, cx| {
                e.min_digits = digits;
                e.here = None;
                e.set_decor(Some(rows), cx)
            });
        }
        let reveal = self.editors.get_mut(&id).and_then(|p| {
            p.text_w = min_w;
            p.reveal.take()
        });
        self.lay_out(id, cx);
        if let (Some(i), Some(p)) = (reveal, self.editors.get(&id)) {
            p.editors()[i].update(cx, |e, _| e.reveal_caret());
        }
        if self.find.of == Some(id) {
            self.find_in_texts(id, false, cx);
        }
        self.refresh_scratch_title(id);
        cx.notify();
    }

    /// Tab title follows the files on each side.
    pub fn refresh_scratch_title(&mut self, id: u64) {
        let title = self.compare_title(id);
        for t in &mut self.tabs {
            if t.target.scratch.as_ref().is_some_and(|s| s.id == id) {
                t.target.change.path = title.clone();
            }
        }
    }

    /// It is on screen now: latest on the start page, and two files are remembered.
    pub fn note_compare(&mut self, id: u64) {
        let Some(p) = self.editors.get_mut(&id) else { return };
        p.touched = super::state::now();
        let changes = p.result();
        if let Some((l, r)) = self.compare_files(id).filter(|(l, r)| !passing(l) && !passing(r)) {
            let same = |x: &(PathBuf, PathBuf)| (x.0 == l && x.1 == r) || (x.0 == r && x.1 == l);
            let known = self.persisted.pairs.iter().any(|x| same(&(x.left.clone(), x.right.clone())));
            let old = self.editors.get(&id).and_then(|p| p.noted.clone());
            // Its files on the way to these two are not compares of their own. One that was on the
            // list before, or is open in another tab, stays.
            if let Some((a, b)) = old.as_ref().filter(|o| !same(o)) {
                if self.compare_of(a, b).is_none() && self.compare_of(b, a).is_none() {
                    self.persisted.forget_pair(a, b);
                }
            }
            let mine = !known || old.as_ref().is_some_and(same);
            if let Some(p) = self.editors.get_mut(&id) {
                p.noted = mine.then(|| (l.clone(), r.clone()));
            }
            self.persisted.push_pair(l, r, changes);
            self.persisted.save();
        }
    }

    /// Number of changes between two files, as they are on disk, for the start page.
    fn note_result(&mut self, id: u64) {
        let Some(p) = self.editors.get(&id).filter(|p| p.facts.edited == [false, false]) else { return };
        let n = p.result();
        let Some((l, r)) = self.compare_files(id) else { return };
        if let Some(pair) = self.persisted.pairs.iter_mut().find(|x| x.left == l && x.right == r) {
            if pair.changes != n {
                pair.changes = n;
                self.persisted.save();
            }
        }
    }

    // ───────────────────────────── moving ─────────────────────────────

    /// `n` / `p` in two texts.
    pub fn jump_live(&mut self, forward: bool, cx: &mut Context<Self>) {
        let seen = self.rows_seen();
        let Some(p) = self.active_scratch_id().and_then(|id| self.editors.get_mut(&id)) else { return };
        let changes = &p.facts.changes;
        let Some(live) = p.live.clone() else { return };
        let top = p.top();
        let next = match (p.at, forward) {
            (Some(c), true) => Some(c + 1),
            (Some(c), false) => c.checked_sub(1),
            (None, true) => changes.iter().position(|c| live.start(c.start) >= top),
            (None, false) => changes.iter().rposition(|c| live.start(c.start) < top),
        };
        let Some(i) = next.filter(|i| *i < changes.len()) else {
            let msg = match (changes.is_empty(), forward) {
                (true, _) => "There is no change",
                (_, true) => "That was the last change",
                _ => "This is the first change",
            };
            return self.flash(msg, cx);
        };
        let rows = changes[i].clone();
        p.at = Some(i);
        let to = p.show_change(i, cx).unwrap_or(live.start(rows.start));
        // Still comfortably on screen: only the mark moves.
        if to < top || to + 3 > top + seen * 7 / 10 {
            p.scroll.scroll_to_item_strict(to.saturating_sub(3), ScrollStrategy::Top);
        }
        for e in [&p.left, &p.right] {
            e.update(cx, |e, cx| {
                e.here = Some(rows.clone());
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn scroll_live(&mut self, to: To, cx: &mut Context<Self>) {
        let Some((h, rows)) = self.live_scroll() else { return };
        let last = rows.saturating_sub(1);
        let top = (-h.0.borrow().base_handle.offset().y / theme::ROW_CODE).floor() as isize;
        match to {
            To::Start => h.scroll_to_item_strict(0, ScrollStrategy::Top),
            To::End => h.scroll_to_item_strict(last, ScrollStrategy::Bottom),
            To::By(n) => h.scroll_to_item_strict((top + n).clamp(0, last as isize) as usize, ScrollStrategy::Top),
        }
        cx.notify();
    }

    /// The keyboard goes into one of the texts, at a line that is in view.
    pub fn type_in(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let seen = self.rows_seen();
        let i = side_index(side);
        let Some(p) = self.active_scratch_id().and_then(|id| self.editors.get(&id)) else { return };
        if p.not_text(i).is_some() {
            return self.flash(format!("This side is not text. {} chooses another file", ["b", "c"][i]), cx);
        }
        let e = p.editors()[i].clone();
        if let (Some(live), Some(a)) = (&p.live, &p.aligned) {
            let rows = if i == 0 { &a.left } else { &a.right };
            let caret = e.read(cx).row_of(e.read(cx).buffer.caret().row);
            let top = p.top();
            let in_view = !live.is_folded(caret) && (top..top + seen).contains(&live.start(caret));
            let change = p.at.and_then(|c| p.facts.changes.get(c)).filter(|c| !c.contains(&caret));
            let from = match change {
                Some(c) => Some(live.start(c.start)),
                None => (!in_view).then_some(top),
            };
            let line = from.and_then(|from| {
                (from..live.rows.len())
                    .map(|v| live.row_at(v))
                    .filter(|r| !live.is_folded(*r))
                    .find_map(|r| rows[r].line)
            });
            if let Some(line) = line {
                let words = p.at.filter(|_| change.is_some()).and_then(|c| p.first_words(c, i));
                e.update(cx, |e, _| {
                    let col = words
                        .filter(|(l, _)| *l == line && line < e.buffer.line_count())
                        .map(|(_, byte)| e.buffer.line(line).char_indices().take_while(|(b, _)| *b < byte).count());
                    e.buffer.set_caret(crate::buffer::Pos::new(line, col.unwrap_or(0)), false)
                });
            }
        }
        e.read(cx).focus(window);
        cx.notify();
    }

    /// ⌘V — into the text input when one is active, else into the live diff's first empty
    /// side. (A focused editor handles ⌘V itself.)
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()).filter(|t| !t.is_empty()) else {
            return self.flash("There is no copied text", cx);
        };
        let line = text.lines().next().unwrap_or("").trim();
        let field = match self.input {
            Input::Filter => Some(&mut self.filter),
            Input::Find => Some(&mut self.find.query),
            Input::Command => Some(&mut self.command_query),
            Input::Picker => self.picker.as_mut().map(|p| &mut p.query),
            Input::RepoMenu => Some(&mut self.repo_query),
            Input::None | Input::View => None,
        };
        if let Some(f) = field {
            f.push_str(line);
            return self.input_changed(cx);
        }
        if self.input == Input::View {
            return;
        }
        let free = self.active_scratch_id().filter(|_| self.in_compare()).and_then(|id| {
            let p = self.editors.get(&id)?;
            let i = (0..2).find(|i| p.facts.empty[*i] && p.not_text(*i).is_none())?;
            Some((id, [Side::Left, Side::Right][i]))
        });
        match free {
            Some((id, side)) => self.replace_side(id, side, &text, cx),
            // Never over a text that is there: this starts a compare of its own.
            None => {
                let full = self.in_compare();
                self.pasted = Some(text);
                self.new_scratch(cx);
                if full {
                    self.flash("Both sides had a text, so this is a new compare. The other one keeps its tab", cx);
                }
            }
        }
    }

    /// New text on one side; undo in that text brings the old one back.
    fn replace_side(&mut self, id: u64, side: Side, text: &str, cx: &mut Context<Self>) {
        if let Some(e) = self.editor(id, side) {
            e.update(cx, |e, cx| {
                e.buffer.select_all();
                e.paste_text(text, cx);
                e.buffer.set_caret(Default::default(), false);
            });
            if let Some(p) = self.editors.get(&id) {
                p.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            }
        }
    }

    /// A file into one side. What was typed there can be undone back.
    pub fn load_side(&mut self, id: u64, side: Side, v: ScratchSide, cx: &mut Context<Self>) {
        let (Some(e), Some(p)) = (self.editor(id, side), self.editors.get(&id)) else { return };
        let i = side_index(side);
        let typed = !e.read(cx).buffer.is_empty() && (p.sources[i].is_none() || p.facts.edited[i]);
        let text = v.file.text.clone();
        if typed {
            self.replace_side(id, side, &text, cx);
        } else {
            e.update(cx, |e, cx| e.set_text(&text, cx));
        }
        let version = e.read(cx).buffer.version;
        if let Some(p) = self.editors.get_mut(&id) {
            p.sources[i] = Some(Source { path: v.path, about: v.file.about.clone(), version });
            p.shown = Default::default();
            p.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        }
        if typed {
            self.flash("Undo in the text brings back what was typed  ⌘Z", cx);
        }
        self.recompute_live(id, cx);
        self.note_compare(id);
    }

    /// `r`: both files as they are on disk now.
    pub fn read_files_again(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active_scratch_id() {
            self.read_again(id, true, cx);
        }
    }

    /// `all`: also over what was typed into them, which undo brings back.
    fn read_again(&mut self, id: u64, all: bool, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get(&id) else { return };
        let (sources, edited) = (p.sources.clone(), p.facts.edited);
        let (mut some, mut lost, mut over) = (false, None, false);
        for (i, side) in [Side::Left, Side::Right].into_iter().enumerate() {
            let Some(s) = sources[i].as_ref().filter(|_| all || !edited[i]) else { continue };
            match read_side(&s.path) {
                Ok(v) => {
                    self.load_side(id, side, v, cx);
                    some = true;
                    over |= edited[i];
                }
                Err(_) => lost = Some(tilde(&s.path.display().to_string())),
            }
        }
        match lost {
            Some(path) => self.flash(format!("{path} is not there any more. Its text stays here"), cx),
            // `load_side` already said how to get the typed text back.
            None if over || !all => {}
            None if some => self.flash("Both sides are as on disk now", cx),
            None => self.flash("Neither side came from a file", cx),
        }
    }

    /// `b` / `c`: a branch in a review, a file in a compare.
    pub fn choose_side(&mut self, which: Which, cx: &mut Context<Self>) {
        match self.active_scratch_id().filter(|_| self.in_compare()) {
            Some(id) => {
                let side = if which == Which::Base { Side::Left } else { Side::Right };
                self.open_file_side(id, side, cx)
            }
            None => self.open_picker(which, cx),
        }
    }

    fn open_file_side(&mut self, id: u64, side: Side, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(match side {
                Side::Left => "Open as the old side".into(),
                Side::Right => "Open as the new side".into(),
            }),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let read = cx.background_executor().spawn(async move { read_side(&p) }).await;
            this.update(cx, |this, cx| match read {
                Ok(v) => this.load_side(id, side, v, cx),
                Err(e) => this.flash(format!("Could not read file: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn swap_scratch(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_scratch_id() else { return };
        let Some(p) = self.editors.get_mut(&id) else { return };
        std::mem::swap(&mut p.left, &mut p.right);
        p.sources.swap(0, 1);
        let (l, r) = (p.left.clone(), p.right.clone());
        l.update(cx, |e, _| e.set_left(true));
        r.update(cx, |e, _| e.set_left(false));
        self.recompute_live(id, cx);
        self.note_compare(id);
    }

    /// Re-run all live diffs (e.g. ignore-whitespace toggled).
    pub fn recompute_all_live(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.editors.keys().copied().collect();
        for id in ids {
            self.recompute_live(id, cx);
        }
    }

    // ───────────────────────────── view ─────────────────────────────

    pub fn render_live(&self, sc: &Scratch, cx: &mut Context<Self>) -> AnyElement {
        let id = sc.id;
        let pair = self.editors.get(&id);
        if let Some(page) = pair.filter(|p| p.any_not_text()).map(|p| self.render_not_text(p, cx)) {
            return page;
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .gap(theme::PAD)
            .child(self.render_side(id, Side::Left, cx))
            .child(self.render_side(id, Side::Right, cx))
            .child(
                div()
                    // As high as the texts inside their boxes: border and space above and below.
                    .pt(px(TEXT_TOP + 1.))
                    .pb(px(TEXT_BOTTOM + 1.))
                    .h_full()
                    .flex()
                    .flex_none()
                    .when(!self.persisted.hide.map, |d| d.child(self.render_live_map(pair, cx)))
                    .child(self.render_scrollbar(Bar::Diff, cx)),
            )
            .into_any_element()
    }

    fn render_live_map(&self, pair: Option<&EditorPair>, cx: &mut Context<Self>) -> AnyElement {
        let marks =
            pair.filter(|p| p.both()).and_then(|p| Some((p.aligned.as_ref()?, p.live.as_ref()?))).map(|(a, l)| {
                // Changes are in aligned rows; the marks stand beside the rows on screen.
                let place = |(start, len, added)| {
                    let (from, to) = (l.start(start), l.start(start + len));
                    (from, to - from, added)
                };
                self.map_marks(a.change_blocks().into_iter().map(place), l.rows.len())
            });
        self.render_map(marks.unwrap_or_default(), cx)
    }

    /// A picture, a program, …: no lines to show, so it says what it is.
    fn render_not_text(&self, p: &EditorPair, cx: &mut Context<Self>) -> AnyElement {
        let name = |i: usize| p.sources[i].as_ref().map(|s| super::compare::file_name(&s.path)).unwrap_or_default();
        let what = |i: usize| {
            let size = p.sources[i].as_ref().map(|s| widgets::bytes(s.about.size)).unwrap_or_default();
            p.not_text(i).map(|w| format!("{} is {w}, {size}", name(i)))
        };
        let (title, lines) = match &p.sources {
            [Some(a), Some(b)] if p.not_text(0).is_some() && p.not_text(1).is_some() => {
                let same = a.about.same_bytes(&b.about);
                let title = if same { "The two files are the same, byte for byte" } else { "The two files differ" };
                (
                    title.to_string(),
                    vec![what(0), what(1), Some("They are not text, so there are no lines to show.".into())],
                )
            }
            _ => {
                let i = usize::from(p.not_text(1).is_some());
                (format!("{} is not text", name(i)), vec![what(i), Some("There are no lines to compare.".into())])
            }
        };
        let button = |i: usize, cx: &mut Context<Self>| {
            let (id, key, which) = [("other-old", "b", Which::Base), ("other-new", "c", Which::Compare)][i];
            let label = ["choose another old file", "choose another new file"][i];
            widgets::button(id, key, label).on_click(cx.listener(move |this, _, _, cx| this.choose_side(which, cx)))
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_center()
            .child(div().font_weight(gpui::FontWeight::BOLD).text_color(theme::bone()).child(title))
            .children(lines.into_iter().flatten().map(|l| div().max_w(relative(0.9)).child(l)))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .gap(px(10.))
                    .children((0..2).filter(|i| p.not_text(*i).is_some()).map(|i| button(i, cx)).collect::<Vec<_>>()),
            )
            .into_any_element()
    }

    /// One quiet line over the texts, for what they do not show themselves.
    pub fn compare_note(&self, id: u64, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.editors.get(&id)?;
        let (text, near) = match (&p.missing, &p.facts.note) {
            (Some(m), _) => (format!("{} is not there.", m.name), m.near.as_deref().map(super::compare::file_name)),
            (None, Some(n)) => (n.clone(), None),
            _ => return None,
        };
        Some(
            div()
                .flex_none()
                .h(px(28.))
                .mt(px(4.))
                .px(theme::PAD)
                .flex()
                .items_center()
                .gap(px(12.))
                .text_color(theme::mod_fg())
                .child(widgets::el().child(super::one_line::one(text)))
                .when_some(near, |d, n| {
                    let label = format!("open {n}");
                    d.child(div().flex_none().text_color(theme::body()).child("Did you mean this one?")).child(
                        link("open-near", label, "Open it on this side")
                            .mx_0()
                            .text_color(theme::bone())
                            .on_click(cx.listener(move |this, _, _, cx| this.open_near(id, cx))),
                    )
                })
                .into_any_element(),
        )
    }

    /// An empty side says what to do with it. A click beside the buttons starts typing.
    fn render_empty(&self, id: u64, side: Side, cx: &mut Context<Self>) -> AnyElement {
        let i = side_index(side);
        let other_full = self.editors.get(&id).is_some_and(|p| !p.facts.empty[1 - i]);
        let first = i == 0 || other_full;
        let title = ["old side", "new side"][i];
        let help =
            if first { "Copy a text anywhere and press ⌘V here" } else { "The second ⌘V comes here by itself" };
        let (open, kind) = [(("empty-old", "b"), ("type-old", "1")), (("empty-new", "c"), ("type-new", "2"))][i];
        let which = [Which::Base, Which::Compare][i];
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_center()
            .child(div().font_weight(gpui::FontWeight::BOLD).text_color(theme::bone()).child(title))
            .child(div().child(widgets::keys(help)))
            .child(
                div()
                    .pt(px(12.))
                    .flex()
                    .gap(px(10.))
                    .child(widgets::button(open.0, open.1, "choose a file").on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.choose_side(which, cx)
                        },
                    )))
                    .child(widgets::button(kind.0, kind.1, "type").on_click(cx.listener(
                        move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.type_in(side, window, cx)
                        },
                    ))),
            )
            .into_any_element()
    }

    fn render_side(&self, id: u64, side: Side, cx: &mut Context<Self>) -> impl IntoElement {
        let word = ["old text", "new text"][side_index(side)];
        let editor = self.editor(id, side);
        let (lines, empty) = editor
            .as_ref()
            .map(|e| {
                let e = e.read(cx);
                (e.buffer.line_count(), e.buffer.is_empty())
            })
            .unwrap_or((0, true));
        let pair = self.editors.get(&id);
        let path =
            pair.and_then(|p| p.sources[side_index(side)].as_ref()).map(|s| tilde(&s.path.display().to_string()));
        let edited = pair.is_some_and(|p| p.facts.edited[side_index(side)]);
        let stored = pair
            .and_then(|p| p.sources[side_index(side)].as_ref())
            .map(|s| s.about.encoding)
            .filter(|e| !e.is_empty() && *e != text_file::UTF8 && !edited);
        let typing = editor.as_ref().is_some_and(|e| Some(e.entity_id()) == self.typing_in);
        boxed(typing)
            .flex_1()
            .min_w_0()
            .h_full()
            .on_drop(cx.listener(move |this, p: &gpui::ExternalPaths, _, cx| {
                cx.stop_propagation();
                this.dropped_files(p.paths(), Some(side), cx);
            }))
            .drag_over::<gpui::ExternalPaths>(|s, _, _, _| s.bg(theme::slate()))
            .child(div().flex_1().min_h_0().mt(px(TEXT_TOP)).mb(px(TEXT_BOTTOM)).when_some(editor, |d, e| d.child(e)))
            .when(empty && !typing, |d| d.child(self.render_empty(id, side, cx)))
            .child(
                on_top()
                    .max_w(relative(0.96))
                    .text_color(theme::bone())
                    .child(match path {
                        Some(p) => super::frame::path_text(&p).into_any_element(),
                        None => word.into_any_element(),
                    })
                    .when_some(stored, |d, e| {
                        d.child(div().flex_none().text_color(theme::mute()).child(format!("read as {e}")))
                    })
                    .when(edited, |d| {
                        d.child(div().flex_none().text_color(theme::mod_fg()).child("edited here, not in the file"))
                    }),
            )
            .when(!empty, |d| {
                d.child(on_bottom().child(div().text_color(theme::mute()).child(widgets::plural(lines, "line"))))
            })
    }
}
