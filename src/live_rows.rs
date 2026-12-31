//! The rows two texts really take on screen: long lines go on in the next row, and long runs of
//! equal lines are folded into one. Both sides share one list of rows, so they stay level.
//! UI-free and unit-tested; `align` decides what stands beside what.

use crate::align::{Aligned, SideRow};
use crate::diff::wrap_breaks;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// Equal lines that stay visible above and below a change.
const AROUND: usize = 3;
/// A fold takes a row itself: hiding less than this is not worth it.
const WORTH: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRow {
    /// Part `seg` of aligned row `row`.
    Line { row: usize, seg: usize },
    /// `len` equal rows from aligned row `from`.
    Fold { from: usize, len: usize },
}

#[derive(Debug, Clone, Default)]
pub struct LiveRows {
    pub rows: Vec<LiveRow>,
    /// First row on screen of every aligned row, and one past the end.
    start: Vec<usize>,
    /// Where each long line breaks, per side, in characters on screen. Short lines are not in it.
    breaks: [HashMap<usize, Vec<usize>>; 2],
    /// Characters that fit in a row; `None`: long lines are not wrapped.
    pub cols: Option<usize>,
}

/// Lines a person opened, per side. They stay open while the other lines change.
pub type Shown = [HashSet<usize>; 2];

/// Runs of equal rows that are far enough from every change.
fn runs(changes: &[Range<usize>], rows: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if changes.is_empty() {
        return out;
    }
    let mut from = 0;
    for c in changes {
        out.push(from..c.start.saturating_sub(AROUND));
        from = c.end + AROUND;
    }
    out.push(from..rows);
    out.retain(|r| r.end >= r.start + WORTH);
    out
}

fn line_of(rows: &[SideRow], row: usize) -> Option<usize> {
    rows.get(row).and_then(|r| r.line)
}

impl LiveRows {
    /// `carets`: line each side's caret stands in while it is typed in; it is never hidden.
    pub fn new(
        a: &Aligned,
        lines: [&[String]; 2],
        cols: Option<usize>,
        fold: bool,
        shown: &mut Shown,
        carets: [Option<usize>; 2],
    ) -> Self {
        let sides = [&a.left, &a.right];
        let mut hidden = Vec::new();
        let mut open: Shown = Default::default();
        for run in if fold { runs(&a.changes(), a.rows()) } else { Vec::new() } {
            let is_open = |s: usize| {
                run.clone().filter_map(|r| line_of(sides[s], r)).any(|l| shown[s].contains(&l) || carets[s] == Some(l))
            };
            // Most of the time nothing was opened: do not walk the whole run then.
            let any = |s: usize| !shown[s].is_empty() || carets[s].is_some();
            if (any(0) && is_open(0)) || (any(1) && is_open(1)) {
                for (s, set) in open.iter_mut().enumerate() {
                    set.extend(run.clone().filter_map(|r| line_of(sides[s], r)));
                }
            } else {
                hidden.push(run);
            }
        }
        *shown = open;

        let mut out = LiveRows { cols, start: Vec::with_capacity(a.rows() + 1), ..Default::default() };
        if let Some(cols) = cols {
            for (s, lines) in lines.iter().enumerate() {
                for (i, l) in lines.iter().enumerate() {
                    // Bytes are never fewer than characters, but a tab is four of them.
                    if l.len() > cols || l.contains('\t') {
                        let b = wrap_breaks(&l.replace('\t', "    "), cols);
                        if b.len() > 1 {
                            out.breaks[s].insert(i, b);
                        }
                    }
                }
            }
        }
        let mut hidden = hidden.into_iter().peekable();
        let mut row = 0;
        while row < a.rows() {
            if let Some(run) = hidden.next_if(|r| r.start == row) {
                out.start.extend(run.clone().map(|_| out.rows.len()));
                out.rows.push(LiveRow::Fold { from: run.start, len: run.len() });
                row = run.end;
                continue;
            }
            out.start.push(out.rows.len());
            let parts = |s: usize| line_of(sides[s], row).map(|l| out.breaks(s, l).len()).unwrap_or(1);
            let n = parts(0).max(parts(1));
            out.rows.extend((0..n).map(|seg| LiveRow::Line { row, seg }));
            row += 1;
        }
        out.start.push(out.rows.len());
        out
    }

    /// Characters every part of a line starts at; the first is always 0.
    pub fn breaks(&self, side: usize, line: usize) -> &[usize] {
        self.breaks[side].get(&line).map(Vec::as_slice).unwrap_or(&[0])
    }

    /// Part of a line that character `x` (on screen) is in.
    pub fn seg_of(&self, side: usize, line: usize, x: usize) -> usize {
        self.breaks(side, line).partition_point(|b| *b <= x).saturating_sub(1)
    }

    /// Characters in one part of a line; the last part has no end.
    pub fn seg_range(&self, side: usize, line: usize, seg: usize) -> (usize, Option<usize>) {
        let b = self.breaks(side, line);
        (b.get(seg).copied().unwrap_or(0), b.get(seg + 1).copied())
    }

    /// Row on screen where aligned row `row` starts (its fold, when it is folded).
    pub fn start(&self, row: usize) -> usize {
        self.start.get(row).or(self.start.last()).copied().unwrap_or(0)
    }

    /// Aligned row that is drawn at `view`.
    pub fn row_at(&self, view: usize) -> usize {
        match self.rows.get(view) {
            Some(LiveRow::Line { row, .. }) => *row,
            Some(LiveRow::Fold { from, .. }) => *from,
            None => self.start.len().saturating_sub(1),
        }
    }

    pub fn is_folded(&self, row: usize) -> bool {
        matches!(self.rows.get(self.start(row)), Some(LiveRow::Fold { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::align;

    fn v(s: &[String]) -> Vec<String> {
        s.to_vec()
    }

    fn numbers(n: usize, changed: &[usize]) -> Vec<String> {
        (0..n).map(|i| if changed.contains(&i) { format!("new {i}") } else { format!("line {i}") }).collect()
    }

    fn view(old: &[String], new: &[String], cols: Option<usize>, shown: &mut Shown) -> LiveRows {
        LiveRows::new(&align(old, new, false), [old, new], cols, true, shown, [None, None])
    }

    #[test]
    fn equal_lines_far_from_a_change_are_folded() {
        let (old, new) = (numbers(30, &[]), numbers(30, &[10]));
        let l = view(&old, &new, None, &mut Shown::default());
        assert_eq!(l.rows[0], LiveRow::Fold { from: 0, len: 7 });
        assert_eq!(l.rows[1], LiveRow::Line { row: 7, seg: 0 });
        assert_eq!(*l.rows.last().unwrap(), LiveRow::Fold { from: 14, len: 16 });
        assert_eq!(l.rows.len(), 9);
        // Every line knows where it is, hidden or not.
        assert_eq!((l.start(3), l.start(7), l.start(10), l.start(29), l.start(30)), (0, 1, 4, 8, 9));
        assert!(l.is_folded(3) && !l.is_folded(10));
        assert_eq!((l.row_at(0), l.row_at(4), l.row_at(8)), (0, 10, 14));
    }

    #[test]
    fn nothing_is_folded_without_a_change_or_for_a_few_lines() {
        let same = numbers(30, &[]);
        assert_eq!(view(&same, &same, None, &mut Shown::default()).rows.len(), 30);
        // Four hidden lines would save three rows: they stay.
        let l = view(&numbers(8, &[]), &numbers(8, &[7]), None, &mut Shown::default());
        assert_eq!(l.rows.len(), 8);
    }

    #[test]
    fn an_opened_fold_stays_open_while_a_side_is_edited() {
        let (old, mut new) = (numbers(40, &[]), numbers(40, &[5, 35]));
        let mut shown = Shown::default();
        shown[1].insert(20);
        assert_eq!(view(&old, &new, None, &mut shown).rows.len(), 40);
        assert!(shown[0].contains(&12) && shown[1].contains(&12), "the whole run is open");
        // New lines above move everything on the new side; the old side still knows.
        new.insert(0, "one more".into());
        shown[1].clear();
        assert_eq!(view(&old, &new, None, &mut shown).rows.len(), 41);
        assert!(shown[1].contains(&21));
    }

    #[test]
    fn the_line_with_the_caret_is_never_hidden() {
        let (old, new) = (numbers(30, &[]), numbers(30, &[25]));
        let l =
            LiveRows::new(&align(&old, &new, false), [&old, &new], None, true, &mut Shown::default(), [None, Some(3)]);
        assert!(!l.is_folded(3));
    }

    #[test]
    fn long_lines_take_as_many_rows_as_the_longer_side_needs() {
        let old = v(&["aaaa bbbb cccc".into(), "x".into()]);
        let new = v(&["aaaa".into(), "x".into()]);
        let l = view(&old, &new, Some(5), &mut Shown::default());
        let line = |row, seg| LiveRow::Line { row, seg };
        assert_eq!(l.rows, [line(0, 0), line(0, 1), line(0, 2), line(1, 0)]);
        assert_eq!(l.breaks(0, 0), [0, 5, 10]);
        assert_eq!(l.breaks(1, 0), [0], "the short side has no more text there");
        assert_eq!((l.seg_of(0, 0, 4), l.seg_of(0, 0, 5), l.seg_of(0, 0, 99)), (0, 1, 2));
        assert_eq!((l.seg_range(0, 0, 1), l.seg_range(0, 0, 2)), ((5, Some(10)), (10, None)));
        // A tab is as wide as on screen.
        assert_eq!(view(&v(&["\tab".into()]), &new, Some(5), &mut Shown::default()).breaks(0, 0), [0, 4]);
    }
}
