//! `/`: find text in every changed file. The diffs are read once in the background, then each
//! query runs over them. The input lives in the bottom line, so nothing on screen moves.

use super::app::{Input, Kerf};
use crate::align::RowKind;
use crate::git::{Change, DiffBody, DiffOptions, Repo};
use crate::live_rows::Shown;
use gpui::{Context, Task};
use std::path::Path;
use std::sync::Arc;

/// Text read for searching stops here; the bottom line says so when it does.
const MAX_BYTES: usize = 200 * 1024 * 1024;
const MAX_HITS: usize = 20_000;

/// One searchable line: which file, its numbers on each side, its text.
struct FoundLine {
    file: usize,
    old_no: Option<u32>,
    new_no: Option<u32>,
    text: String,
}

pub struct Index {
    key: String,
    files: Vec<String>,
    lines: Vec<FoundLine>,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    /// Which match inside the line.
    pub nth: usize,
}

/// A match in one of two texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    /// Aligned row.
    row: usize,
    side: usize,
    line: usize,
    /// Which match inside the line, and where it starts.
    nth: usize,
    byte: usize,
}

#[derive(Default)]
pub struct Find {
    pub query: String,
    pub hits: Arc<Vec<Hit>>,
    pub at: usize,
    /// The compare that is searched; `None`: the changed files of the review.
    pub of: Option<u64>,
    pub spots: Vec<Spot>,
    /// Folds that were open, and the row on top, when the search began. Every letter looks from
    /// there again, so half a word leaves nothing open.
    before: Option<(Shown, usize)>,
    index: Option<Arc<Index>>,
    pub working: bool,
    generation: u64,
    task: Option<Task<()>>,
}

/// Capital letters in the query make it exact, like ripgrep's smart case.
pub fn matches_in(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    if query.chars().any(char::is_uppercase) {
        return text.match_indices(query).map(|(i, m)| i..i + m.len()).collect();
    }
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        // Lower-casing moved the bytes (rare letters): compare as written.
        return text.match_indices(query).map(|(i, m)| i..i + m.len()).collect();
    }
    lower
        .match_indices(query)
        .map(|(i, m)| i..i + m.len())
        .filter(|r| text.is_char_boundary(r.start) && text.is_char_boundary(r.end))
        .collect()
}

fn read_all(repo: &Path, changes: &[Change], order: &[String], ignore_ws: bool, key: String) -> anyhow::Result<Index> {
    let repo = Repo::open(repo)?;
    let opts = DiffOptions { ignore_whitespace: ignore_ws, max_bytes: 4 * 1024 * 1024, ..Default::default() };
    let (mut files, mut lines, mut size, mut cut) = (Vec::new(), Vec::new(), 0, false);
    for path in order {
        let Some(c) = changes.iter().find(|c| c.path == *path) else { continue };
        if c.binary || c.is_submodule() {
            continue;
        }
        if size > MAX_BYTES {
            cut = true;
            break;
        }
        let Ok(fd) = repo.file_diff(c, opts) else { continue };
        match fd.body {
            DiffBody::Text => {}
            DiffBody::TooLarge => {
                cut = true;
                continue;
            }
            _ => continue,
        }
        size += fd.text.len();
        let file = files.len();
        files.push(path.clone());
        lines.extend(fd.lines.iter().map(|l| FoundLine {
            file,
            old_no: l.old_no,
            new_no: l.new_no,
            text: fd.line_text(l).to_string(),
        }));
    }
    Ok(Index { key, files, lines, cut })
}

fn search(ix: &Index, query: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    for l in &ix.lines {
        for nth in 0..matches_in(&l.text, query).len() {
            out.push(Hit { path: ix.files[l.file].clone(), old_no: l.old_no, new_no: l.new_no, nth });
            if out.len() >= MAX_HITS {
                return out;
            }
        }
    }
    out
}

impl Kerf {
    pub fn open_find(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.close_overlays();
        let compare = self.active_scratch_id().filter(|_| self.in_compare());
        if self.start_visible() || (compare.is_none() && self.repo_path.is_none()) {
            return self.flash("Find works in a review and in a compare", cx);
        }
        // It can be opened out of a text that has the keyboard.
        window.focus(&self.focus);
        if self.find.of != compare {
            self.find.before = None;
        }
        self.find.of = compare;
        self.flash = None;
        self.input = Input::Find;
        self.run_find(cx);
        cx.notify();
    }

    pub fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find = Find { index: self.find.index.take(), ..Default::default() };
        if self.input == Input::Find {
            self.input = Input::None;
        }
        for p in self.editors.values() {
            for e in [&p.left, &p.right] {
                e.update(cx, |e, cx| {
                    if e.find.take().is_some() {
                        cx.notify();
                    }
                });
            }
        }
        cx.notify();
    }

    /// Number of matches.
    pub fn found(&self) -> usize {
        if self.find.of.is_some() {
            self.find.spots.len()
        } else {
            self.find.hits.len()
        }
    }

    /// Looks through both texts. `go`: to the first match from what is on screen.
    pub fn find_in_texts(&mut self, id: u64, go: bool, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get(&id) else { return };
        let (Some(a), Some(live)) = (p.aligned.clone(), p.live.clone()) else { return };
        let query = self.find.query.clone();
        let mut spots = Vec::new();
        for row in 0..if query.is_empty() { 0 } else { a.rows() } {
            let both = [(&p.left, &a.left[row]), (&p.right, &a.right[row])];
            for (side, (e, r)) in both.into_iter().enumerate() {
                // An equal line is one line for the reader: do not stop at it twice.
                let twice = side == 1
                    && r.kind == RowKind::Same
                    && a.left[row].kind == RowKind::Same
                    && spots.last().is_some_and(|s: &Spot| s.row == row);
                let e = e.read(cx);
                let Some(line) = r.line.filter(|l| *l < e.buffer.line_count() && !twice) else { continue };
                let found = matches_in(e.buffer.line(line), &query);
                spots.extend(found.iter().enumerate().map(|(nth, m)| Spot { row, side, line, nth, byte: m.start }));
            }
            if spots.len() >= MAX_HITS {
                break;
            }
        }
        if go {
            let top = self.find.before.as_ref().map_or_else(|| live.row_at(p.top()), |b| b.1);
            self.find.at = spots.iter().position(|s| s.row >= top).unwrap_or(0);
        } else {
            self.find.at = self.find.at.min(spots.len().saturating_sub(1));
        }
        self.find.spots = spots;
        self.find.working = false;
        self.show_spot(id, go, cx);
    }

    fn show_spot(&mut self, id: u64, go: bool, cx: &mut Context<Self>) {
        let spot = self.find.spots.get(self.find.at).copied();
        let query = self.find.query.clone();
        if let Some(s) = spot.filter(|_| go) {
            self.unfold(id, s.row, cx);
        }
        let seen = self.rows_seen();
        let Some(p) = self.editors.get(&id) else { return };
        for (side, e) in [&p.left, &p.right].into_iter().enumerate() {
            // An equal line lights up on both sides.
            let same = |s: &Spot| p.aligned.as_ref().is_some_and(|a| a.left[s.row].kind == RowKind::Same);
            let here = spot.filter(|s| s.side == side || same(s)).map(|s| (s.row, s.nth));
            e.update(cx, |e, cx| {
                e.find = (!query.is_empty()).then(|| (query.clone(), here));
                cx.notify();
            });
        }
        if let Some(s) = spot.filter(|_| go) {
            let to = [&p.left, &p.right][s.side].read(cx).show_at(s.line, s.byte);
            let top = p.top();
            if to < top || to + 3 > top + seen {
                p.scroll.scroll_to_item_strict(to.saturating_sub(8), gpui::ScrollStrategy::Top);
            }
        }
        cx.notify();
    }

    /// Finding is on: the bottom line shows it even when the keys are not going there.
    pub fn finding(&self) -> bool {
        self.input == Input::Find || !self.find.query.is_empty()
    }

    pub fn index_cut(&self) -> bool {
        self.find.index.as_ref().is_some_and(|i| i.cut)
    }

    /// (Re)runs the query; reads the diffs first when they are not read yet.
    pub fn run_find(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.find.of {
            let begin = self
                .editors
                .get(&id)
                .and_then(|p| Some((p.shown.clone(), p.live.as_ref().map(|l| l.row_at(p.top()))?)));
            let before = self.find.before.get_or_insert(begin.unwrap_or_default()).clone();
            if let Some(p) = self.editors.get_mut(&id).filter(|p| p.shown != before.0) {
                p.shown = before.0;
                self.lay_out(id, cx);
            }
            return self.find_in_texts(id, true, cx);
        }
        let Some((source, changes)) = self.view_changes() else {
            // Still reading the files: `load_range` starts the search when they are there.
            self.find.working = matches!(self.range, super::app::RangeState::Loading);
            return;
        };
        let Some(repo) = self.repo_path.clone() else { return };
        self.find.generation += 1;
        let generation = self.find.generation;
        let (query, ignore_ws) = (self.find.query.clone(), self.ignore_ws);
        let key = format!("{:?}{:?}{ignore_ws}", source.old, source.new);
        let order = self.file_order();
        let have = self.find.index.clone().filter(|i| i.key == key);
        // Start from the file on screen, not from the top of the list.
        let here = self.current_target().map(|t| t.change.path.clone());
        self.find.working = true;
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let ix = match have {
                        Some(i) => i,
                        None => Arc::new(read_all(&repo, &changes, &order, ignore_ws, key)?),
                    };
                    let hits = if query.is_empty() { Vec::new() } else { search(&ix, &query) };
                    anyhow::Ok((ix, hits))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.find.generation != generation {
                    return;
                }
                this.find.working = false;
                match result {
                    Ok((ix, hits)) => {
                        this.find.index = Some(ix);
                        this.find.at = here.and_then(|p| hits.iter().position(|h| h.path == p)).unwrap_or(0);
                        this.find.hits = Arc::new(hits);
                        this.show_hit(cx);
                    }
                    Err(e) => this.flash(format!("Could not search: {e}"), cx),
                }
                cx.notify();
            })
            .ok();
        });
        self.find.task = Some(task);
    }

    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let n = self.found();
        if n == 0 {
            return;
        }
        self.find.at = if forward { (self.find.at + 1) % n } else { (self.find.at + n - 1) % n };
        match self.find.of {
            Some(id) => self.show_spot(id, true, cx),
            None => self.show_hit(cx),
        }
        cx.notify();
    }

    fn show_hit(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.find.hits.get(self.find.at).cloned() else { return };
        self.pending_line = Some((h.old_no, h.new_no));
        if self.current_target().is_some_and(|t| t.change.path == h.path) && self.on_screen_is_ready() {
            self.settle_pending_line();
        } else {
            self.open_path(&h.path, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::matches_in;

    #[test]
    fn small_letters_match_any_case_capitals_are_exact() {
        assert_eq!(matches_in("Foo foo FOO", "foo"), [0..3, 4..7, 8..11]);
        assert_eq!(matches_in("Foo foo FOO", "Foo"), vec![0..3]);
        assert!(matches_in("abc", "").is_empty());
        assert_eq!(matches_in("héllo Wörld", "wörld"), vec![7..13]);
        // A letter that grows when lower-cased must not break the ranges.
        assert_eq!(matches_in("İstanbul x", "x"), vec![10..11]);
    }
}
