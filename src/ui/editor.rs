//! Minimal code editor view for plain diffs: virtualized rows, gutter, caret, selection,
//! keyboard editing, clipboard, undo. Editing rules live in `crate::buffer`.

use crate::align::{Aligned, RowKind, SideRow};
use crate::buffer::{col_from_visual, visual_col, Buffer, Move, Pos};
use crate::diff::expand_tabs;
use crate::live_rows::{LiveRow, LiveRows};
use crate::theme;
use gpui::{
    actions, div, point, prelude::*, px, uniform_list, App, ClipboardItem, Context, EventEmitter, FocusHandle,
    Focusable, HighlightStyle, KeyBinding, KeyDownEvent, ListHorizontalSizingBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, ScrollStrategy, SharedString, StyledText, UniformListScrollHandle, Window,
};

const TAB: usize = 4;

actions!(
    kerf_editor,
    [
        Backspace,
        BackspaceWord,
        Delete,
        DeleteWord,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        DocStart,
        DocEnd,
        PageUp,
        PageDown,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectLineStart,
        SelectLineEnd,
        SelectDocStart,
        SelectDocEnd,
        Newline,
        InsertTab,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Submit,
        Blur,
        DeleteToLineStart,
        DeleteToLineEnd,
        ClearAll,
        DeleteLine,
        SelectLine,
        MoveLineUp,
        MoveLineDown,
        DuplicateLineUp,
        DuplicateLineDown,
        Indent,
        Outdent,
    ]
);

pub fn init(cx: &mut App) {
    cx.bind_keys(bindings());
}

pub fn bindings() -> Vec<KeyBinding> {
    let c = Some("KerfEditor");
    // Keys that are the same everywhere.
    let mut b = vec![
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("up", Up, c),
        KeyBinding::new("down", Down, c),
        KeyBinding::new("home", LineStart, c),
        KeyBinding::new("end", LineEnd, c),
        KeyBinding::new("pageup", PageUp, c),
        KeyBinding::new("pagedown", PageDown, c),
        KeyBinding::new("shift-left", SelectLeft, c),
        KeyBinding::new("shift-right", SelectRight, c),
        KeyBinding::new("shift-up", SelectUp, c),
        KeyBinding::new("shift-down", SelectDown, c),
        KeyBinding::new("shift-home", SelectLineStart, c),
        KeyBinding::new("shift-end", SelectLineEnd, c),
        KeyBinding::new("enter", Newline, c),
        KeyBinding::new("tab", InsertTab, c),
        KeyBinding::new("shift-tab", Outdent, c),
        KeyBinding::new("escape", Blur, c),
        KeyBinding::new("alt-up", MoveLineUp, c),
        KeyBinding::new("alt-down", MoveLineDown, c),
        KeyBinding::new("alt-shift-up", DuplicateLineUp, c),
        KeyBinding::new("alt-shift-down", DuplicateLineDown, c),
        // secondary = ⌘ on macOS, Ctrl elsewhere.
        KeyBinding::new("secondary-a", SelectAll, c),
        KeyBinding::new("secondary-c", Copy, c),
        KeyBinding::new("secondary-x", Cut, c),
        KeyBinding::new("secondary-v", Paste, c),
        KeyBinding::new("secondary-z", Undo, c),
        KeyBinding::new("secondary-shift-z", Redo, c),
        KeyBinding::new("secondary-enter", Submit, c),
        KeyBinding::new("secondary-shift-backspace", ClearAll, c),
        KeyBinding::new("secondary-shift-k", DeleteLine, c),
        KeyBinding::new("secondary-l", SelectLine, c),
        KeyBinding::new("secondary-]", Indent, c),
        KeyBinding::new("secondary-[", Outdent, c),
    ];
    if cfg!(target_os = "macos") {
        b.extend([
            KeyBinding::new("alt-backspace", BackspaceWord, c),
            KeyBinding::new("alt-delete", DeleteWord, c),
            KeyBinding::new("alt-left", WordLeft, c),
            KeyBinding::new("alt-right", WordRight, c),
            KeyBinding::new("alt-shift-left", SelectWordLeft, c),
            KeyBinding::new("alt-shift-right", SelectWordRight, c),
            KeyBinding::new("cmd-left", LineStart, c),
            KeyBinding::new("cmd-right", LineEnd, c),
            KeyBinding::new("cmd-shift-left", SelectLineStart, c),
            KeyBinding::new("cmd-shift-right", SelectLineEnd, c),
            KeyBinding::new("cmd-up", DocStart, c),
            KeyBinding::new("cmd-down", DocEnd, c),
            KeyBinding::new("cmd-shift-up", SelectDocStart, c),
            KeyBinding::new("cmd-shift-down", SelectDocEnd, c),
            KeyBinding::new("cmd-backspace", DeleteToLineStart, c),
            KeyBinding::new("cmd-delete", DeleteToLineEnd, c),
        ]);
    } else {
        // Linux / Windows editing conventions.
        b.extend([
            KeyBinding::new("ctrl-backspace", BackspaceWord, c),
            KeyBinding::new("ctrl-delete", DeleteWord, c),
            KeyBinding::new("ctrl-left", WordLeft, c),
            KeyBinding::new("ctrl-right", WordRight, c),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, c),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, c),
            KeyBinding::new("ctrl-home", DocStart, c),
            KeyBinding::new("ctrl-end", DocEnd, c),
            KeyBinding::new("ctrl-shift-home", SelectDocStart, c),
            KeyBinding::new("ctrl-shift-end", SelectDocEnd, c),
            KeyBinding::new("ctrl-y", Redo, c),
        ]);
    }
    b
}

pub enum EditorEvent {
    /// ⌘↵ — the user wants to see the diff.
    Submit,
    /// Text changed.
    Changed,
    /// Esc — give focus back to the app.
    Blur,
    /// The caret went to another line.
    Moved,
    /// A text was pasted into this side while it was empty: it is complete.
    Filled,
    /// Click on a fold that starts at this aligned row.
    Unfold(usize),
}

/// What one row on screen holds, for one side.
enum Slot {
    Fold {
        from: usize,
        len: usize,
    },
    /// The other side has a line here.
    Filler,
    Text {
        line: usize,
        row: usize,
        /// Part of a long line; `None`: the other side's line is longer, there is no more text.
        seg: Option<usize>,
    },
}

/// One line ready to draw: tabs spread, colours in place.
struct Drawn {
    line: usize,
    text: String,
    styles: Vec<(std::ops::Range<usize>, HighlightStyle)>,
}

pub struct Editor {
    pub buffer: Buffer,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    font: SharedString,
    placeholder: SharedString,
    /// Measured monospace advance at `TEXT_CODE`.
    pub char_w: f32,
    dragging: bool,
    /// Live-diff layout for this side: view rows (lines + fillers) with change marks.
    decor: Option<std::sync::Arc<Vec<SideRow>>>,
    row_of_line: Vec<usize>,
    /// Rows on screen: folds, and long lines over several rows. Shared with the other side.
    live: Option<std::sync::Arc<LiveRows>>,
    /// Character on screen that ↑ / ↓ keep to in wrapped lines.
    goal_x: Option<usize>,
    /// Text that is looked for, and the match stood on: aligned row and which one in the line.
    pub find: Option<(String, Option<(usize, usize)>)>,
    /// Left side tints changes red, right side green.
    is_left: bool,
    /// Rows are at least this wide, so both sides scroll horizontally in lockstep.
    pub min_row_w: f32,
    /// Gutter digits floor, shared with the other side so gutters line up.
    pub min_digits: usize,
    /// Aligned rows of the change `n` / `p` stand on.
    pub here: Option<std::ops::Range<usize>>,
    /// This editor's own on-screen bounds (the scroll handle may be shared with another list).
    bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<Pixels>>>,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Editor {
    /// `scroll` may be shared with the other side's editor to scroll both together.
    pub fn new(
        text: &str,
        font: SharedString,
        placeholder: &str,
        scroll: UniformListScrollHandle,
        is_left: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            buffer: Buffer::new(text),
            focus: cx.focus_handle(),
            scroll,
            font,
            placeholder: placeholder.to_string().into(),
            char_w: 8.4,
            dragging: false,
            decor: None,
            row_of_line: Vec::new(),
            live: None,
            goal_x: None,
            find: None,
            is_left,
            min_row_w: 0.,
            min_digits: 3,
            here: None,
            bounds: Default::default(),
        }
    }

    pub fn set_left(&mut self, is_left: bool) {
        self.is_left = is_left;
    }

    /// Installs the aligned layout from the latest diff (or clears it).
    pub fn set_decor(&mut self, rows: Option<std::sync::Arc<Vec<SideRow>>>, cx: &mut Context<Self>) {
        self.row_of_line = rows.as_ref().map(|r| Aligned::row_of_line(r, self.buffer.line_count())).unwrap_or_default();
        self.decor = rows;
        cx.notify();
    }

    /// The rows on screen changed (or are first known).
    pub fn set_live(&mut self, live: std::sync::Arc<LiveRows>, cx: &mut Context<Self>) {
        if live.cols.is_some() {
            // Wrapped text has nothing to the right.
            let base = &self.scroll.0.borrow().base_handle;
            base.set_offset(point(px(0.), base.offset().y));
        }
        self.live = Some(live);
        cx.notify();
    }

    fn side(&self) -> usize {
        usize::from(!self.is_left)
    }

    fn wraps(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.cols.is_some())
    }

    /// Characters that fit in a row, once it is known how wide this editor is.
    pub fn cols_that_fit(&self) -> Option<usize> {
        let w: f32 = self.bounds.get().size.width.into();
        (w > 0.).then(|| ((w - self.gutter_w() - 8. - 12.) / self.char_w).floor().max(16.) as usize)
    }

    /// Rows this editor draws: aligned view rows when diffing, else buffer lines.
    pub fn view_rows(&self) -> usize {
        self.live.as_ref().map(|l| l.rows.len()).unwrap_or(self.buffer.line_count())
    }

    fn slot(&self, view: usize) -> Slot {
        let last = self.buffer.line_count() - 1;
        let (Some(live), Some(decor)) = (&self.live, &self.decor) else {
            return Slot::Text { line: view.min(last), row: view, seg: Some(0) };
        };
        match live.rows.get(view) {
            Some(LiveRow::Fold { from, len }) => Slot::Fold { from: *from, len: *len },
            Some(LiveRow::Line { row, seg }) => match decor.get(*row).and_then(|r| r.line).filter(|l| *l <= last) {
                Some(line) => {
                    let seg = (*seg < live.breaks(self.side(), line).len()).then_some(*seg);
                    Slot::Text { line, row: *row, seg }
                }
                None => Slot::Filler,
            },
            None => Slot::Filler,
        }
    }

    /// Aligned row of a line.
    pub fn row_of(&self, line: usize) -> usize {
        self.row_of_line.get(line).copied().unwrap_or(line)
    }

    /// How far the text is scrolled to the right. Line numbers and folds stay in view.
    fn shift(&self) -> Pixels {
        -self.scroll.0.borrow().base_handle.offset().x
    }

    fn seg_range(&self, line: usize, seg: usize) -> (usize, Option<usize>) {
        self.live.as_ref().map(|l| l.seg_range(self.side(), line, seg)).unwrap_or((0, None))
    }

    /// Row on screen, and character in it, of character `x` of a line (tabs spread).
    fn place(&self, line: usize, x: usize) -> (usize, usize) {
        let Some(live) = &self.live else { return (line, x) };
        let seg = live.seg_of(self.side(), line, x);
        (live.start(self.row_of(line)) + seg, x - self.seg_range(line, seg).0)
    }

    fn line_view_row(&self, line: usize) -> usize {
        self.place(line, 0).0
    }

    /// Row on screen where something at `byte` of a line is, and brings it into view sideways.
    pub fn show_at(&self, line: usize, byte: usize) -> usize {
        if line >= self.buffer.line_count() {
            return 0;
        }
        let text = self.buffer.line(line);
        let byte = (0..=byte.min(text.len())).rev().find(|b| text.is_char_boundary(*b)).unwrap_or(0);
        let x = visual_col(text, text[..byte].chars().count(), TAB);
        self.reveal_x(x);
        self.place(line, x).0
    }

    /// Longest line in chars (tabs expanded).
    pub fn widest_chars(&self) -> usize {
        self.buffer.lines().iter().map(|l| visual_col(l, l.chars().count(), TAB)).max().unwrap_or(0)
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.set_text(text);
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    pub fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.insert(text);
        self.after_edit(cx);
    }

    fn gutter_w(&self) -> f32 {
        let digits = self.buffer.line_count().to_string().len().max(self.min_digits);
        digits as f32 * self.char_w + 20.
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.goal_x = None;
        self.reveal_caret();
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn after_move(&mut self, cx: &mut Context<Self>) {
        self.reveal_caret();
        cx.emit(EditorEvent::Moved);
        cx.notify();
    }

    /// Scrolls so the caret is visible, vertically and horizontally.
    pub fn reveal_caret(&mut self) {
        let c = self.buffer.caret();
        let x = visual_col(self.buffer.line(c.row), c.col, TAB);
        self.scroll.scroll_to_item(self.place(c.row, x).0, ScrollStrategy::Top);
        self.reveal_x(x);
    }

    /// Scrolls sideways until character `x` is in view.
    fn reveal_x(&self, x: usize) {
        let view_w: f32 = self.bounds.get().size.width.into();
        if view_w <= 0. || self.wraps() {
            return;
        }
        let state = self.scroll.0.borrow();
        let base = &state.base_handle;
        let off: Point<Pixels> = base.offset();
        let caret_x = self.gutter_w() + x as f32 * self.char_w;
        let left = -f32::from(off.x);
        let margin = self.char_w * 4.;
        let new_left = if caret_x > left + view_w - margin {
            caret_x - view_w + margin
        } else if caret_x < left + self.gutter_w() + margin {
            (caret_x - self.gutter_w() - margin).max(0.)
        } else {
            return;
        };
        base.set_offset(point(px(-new_left), off.y));
    }

    fn mv(&mut self, m: Move, extend: bool, cx: &mut Context<Self>) {
        let step = match m {
            Move::Up => self.wrapped_step(false, extend),
            Move::Down => self.wrapped_step(true, extend),
            _ => {
                self.goal_x = None;
                false
            }
        };
        if !step {
            self.buffer.move_caret(m, extend);
        }
        self.after_move(cx);
    }

    /// ↑ / ↓ in wrapped text: one row on screen, not one whole line.
    fn wrapped_step(&mut self, down: bool, extend: bool) -> bool {
        let Some(live) = self.live.clone().filter(|_| self.wraps()) else { return false };
        let (side, c) = (self.side(), self.buffer.caret());
        let x = visual_col(self.buffer.line(c.row), c.col, TAB);
        let seg = live.seg_of(side, c.row, x);
        let goal = self.goal_x.unwrap_or(x - live.seg_range(side, c.row, seg).0);
        let (line, seg) = match down {
            true if seg + 1 < live.breaks(side, c.row).len() => (c.row, seg + 1),
            true if c.row + 1 < self.buffer.line_count() => (c.row + 1, 0),
            false if seg > 0 => (c.row, seg - 1),
            false if c.row > 0 => (c.row - 1, live.breaks(side, c.row - 1).len() - 1),
            _ => return false,
        };
        let p = self.pos_in(line, seg, goal as f32);
        self.buffer.set_caret(p, extend);
        self.goal_x = Some(goal);
        true
    }

    /// Text position at character `x` of one part of a line.
    fn pos_in(&self, line: usize, seg: usize, x: f32) -> Pos {
        let (from, to) = self.seg_range(line, seg);
        // The end of a part belongs to the next one.
        let x = to.map_or(x.max(0.), |t| x.clamp(0., (t - from) as f32 - 1.));
        Pos::new(line, col_from_visual(self.buffer.line(line), from as f32 + x, TAB))
    }

    fn page_rows(&self) -> usize {
        let h: f32 = self.scroll.0.borrow().base_handle.bounds().size.height.into();
        ((h / f32::from(theme::ROW_CODE)) as usize).saturating_sub(2).max(1)
    }

    /// Window position → buffer position.
    fn hit(&self, p: Point<Pixels>) -> Pos {
        let state = self.scroll.0.borrow();
        let b = self.bounds.get();
        let off = state.base_handle.offset();
        let y: f32 = (p.y - b.origin.y - off.y).into();
        let view = ((y / f32::from(theme::ROW_CODE)).floor().max(0.) as usize).min(self.view_rows().saturating_sub(1));
        let x: f32 = (p.x - b.origin.x - off.x).into();
        let x = (x - self.gutter_w() - 8.) / self.char_w;
        match self.slot(view) {
            Slot::Text { line, seg: Some(seg), .. } => self.pos_in(line, seg, x),
            Slot::Text { line, seg: None, .. } => Pos::new(line, self.buffer.line(line).chars().count()),
            // Nothing of this side is here: the end of the nearest line above.
            _ => {
                let above = (0..view).rev().find_map(|v| match self.slot(v) {
                    Slot::Text { line, .. } => Some(line),
                    _ => None,
                });
                let row = above.unwrap_or(0);
                Pos::new(row, self.buffer.line(row).chars().count())
            }
        }
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        let p = self.hit(ev.position);
        self.goal_x = None;
        if ev.click_count >= 3 {
            self.buffer.set_caret(Pos::new(p.row, 0), false);
            self.buffer.move_caret(Move::LineEnd, true);
        } else if ev.click_count == 2 {
            self.buffer.set_caret(p, false);
            self.buffer.move_caret(Move::WordLeft, false);
            self.buffer.move_caret(Move::WordRight, true);
        } else {
            self.buffer.set_caret(p, ev.modifiers.shift);
            self.dragging = true;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        let p = self.hit(ev.position);
        self.buffer.set_caret(p, true);
        self.reveal_caret();
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        if ks.modifiers.platform || ks.modifiers.control {
            return;
        }
        // Windows reports the space bar by name only, without a character.
        let space = (ks.key == "space" && !ks.modifiers.alt).then_some(" ");
        let Some(ch) = ks.key_char.as_deref().or(space) else { return };
        if ch.is_empty() || ch.chars().any(char::is_control) {
            return;
        }
        self.buffer.insert(ch);
        self.after_edit(cx);
        cx.stop_propagation();
    }

    /// Everything about a line that does not depend on which part of it is drawn.
    fn draw_line(&self, line: usize, row: usize) -> Drawn {
        let raw = self.buffer.line(line);
        let (text, map) = expand_tabs(raw);
        let at = |b: usize| map.as_ref().map_or(b, |m| m[b]);
        let bg = |c: gpui::Hsla| HighlightStyle { background_color: Some(c), ..Default::default() };
        let decor = self.decor.as_ref().and_then(|d| d.get(row)).filter(|d| d.kind == RowKind::Changed);
        let emph = if self.is_left { theme::del_emph() } else { theme::add_emph() };
        // The rows may be a moment older than the text: keep only what still fits.
        let fits = |r: &std::ops::Range<usize>| {
            r.start < r.end && r.end <= raw.len() && raw.is_char_boundary(r.start) && raw.is_char_boundary(r.end)
        };
        let words: Vec<_> = decor
            .map(|d| d.emph.as_slice())
            .unwrap_or(&[])
            .iter()
            .filter(|r| fits(r))
            .map(|r| (at(r.start)..at(r.end), bg(emph)))
            .collect();
        let mut styles = words;
        if let Some((query, here)) = &self.find {
            let here = here.filter(|(r, _)| *r == row).map(|(_, nth)| nth);
            let found = super::find::matches_in(raw, query).into_iter().enumerate().map(|(i, r)| {
                let style = if here == Some(i) {
                    HighlightStyle { color: Some(theme::on()), ..bg(theme::frost()) }
                } else {
                    HighlightStyle { color: Some(theme::bone()), ..bg(theme::frost().opacity(0.32)) }
                };
                (at(r.start)..at(r.end), style)
            });
            styles = gpui::combine_highlights(styles, found.collect::<Vec<_>>()).collect();
        }
        if let Some((s, e)) = self.buffer.selection().filter(|(s, e)| line >= s.row && line <= e.row) {
            let byte = |col: usize| raw.char_indices().nth(col).map(|(b, _)| at(b)).unwrap_or(text.len());
            let from = if line == s.row { byte(s.col) } else { 0 };
            let to = if line == e.row { byte(e.col) } else { text.len() };
            if to > from {
                let sel = vec![(from..to, bg(theme::frost().opacity(0.25)))];
                styles = gpui::combine_highlights(styles, sel).collect();
            }
        }
        Drawn { line, text, styles }
    }

    fn render_row(
        &self,
        view: usize,
        focused: bool,
        last: &mut Option<Drawn>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (gutter_w, shift) = (self.gutter_w(), self.shift());
        let base = div().id(view).h(theme::ROW_CODE).min_w(px(self.min_row_w)).min_w_full().relative().flex();
        let (ix, row, seg) = match self.slot(view) {
            Slot::Fold { from, len } => {
                return base
                    .pl(shift)
                    .items_center()
                    .whitespace_nowrap()
                    .bg(theme::crypt())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ash()))
                    .tooltip(|_, cx| {
                        cx.new(|_| super::widgets::Tip("Show these lines. All lines of the texts: e".into())).into()
                    })
                    // The text below must not take the click for its own.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(EditorEvent::Unfold(from))))
                    .child(
                        div()
                            .w(px(gutter_w))
                            .flex_none()
                            .pr(px(12.))
                            .flex()
                            .justify_end()
                            .text_color(theme::frost())
                            .child("···"),
                    )
                    .child(div().pl(px(8.)).text_size(theme::TEXT_LIST).text_color(theme::body()).child(format!(
                        "{} {} the same",
                        super::widgets::plural(len, "line"),
                        if len == 1 { "is" } else { "are" }
                    )))
                    .into_any_element();
            }
            Slot::Filler => {
                return base
                    .pl(shift)
                    .child(
                        div()
                            .w(px(gutter_w))
                            .h_full()
                            .flex_none()
                            .bg(theme::abyss())
                            .border_r_1()
                            .border_color(theme::line()),
                    )
                    .child(div().flex_1().h_full().bg(theme::abyss()))
                    .into_any_element();
            }
            Slot::Text { line, row, seg } => (line, row, seg),
        };
        let kind = self.decor.as_ref().and_then(|d| d.get(row)).map(|d| d.kind).unwrap_or(RowKind::Same);
        let tint = if self.is_left { theme::del_bg() } else { theme::add_bg() };
        let caret = self.buffer.caret();
        let is_caret_row = caret.row == ix;
        // The parts of one long line come after each other: work it out once.
        if last.as_ref().map(|d| d.line) != Some(ix) {
            *last = Some(self.draw_line(ix, row));
        }
        let drawn = last.as_ref().expect("just drawn");
        let (from, to) = seg.map(|s| self.seg_range(ix, s)).unwrap_or((0, Some(0)));
        let byte = |c: usize| match drawn.text.is_ascii() {
            true => c.min(drawn.text.len()),
            false => drawn.text.char_indices().nth(c).map(|(b, _)| b).unwrap_or(drawn.text.len()),
        };
        let part = byte(from)..to.map(byte).unwrap_or(drawn.text.len());
        let mut text = drawn.text[part.clone()].to_string();
        let mut styles: Vec<_> = drawn
            .styles
            .iter()
            .filter(|(r, _)| r.end > part.start && r.start < part.end)
            .map(|(r, s)| (r.start.max(part.start) - part.start..r.end.min(part.end) - part.start, *s))
            .collect();
        // Selected line breaks show as one extra highlighted space.
        let on = self.buffer.selection().is_some_and(|(s, e)| ix >= s.row && ix < e.row);
        if on && seg.is_some() && to.is_none() {
            text.push(' ');
            let style = HighlightStyle { background_color: Some(theme::frost().opacity(0.25)), ..Default::default() };
            styles.push((text.len() - 1..text.len(), style));
        }
        let x = visual_col(self.buffer.line(ix), if is_caret_row { caret.col } else { 0 }, TAB);
        let caret_here = is_caret_row && focused && seg.is_some() && x >= from && to.is_none_or(|t| x < t);
        let caret_x = gutter_w + (x.saturating_sub(from)) as f32 * self.char_w;
        let row_bg = match kind {
            RowKind::Changed => Some(tint),
            _ if is_caret_row && focused => Some(theme::abyss()),
            _ => None,
        };
        base.items_center()
            .whitespace_nowrap()
            .when_some(row_bg, |d, bg| d.bg(bg))
            .child(
                div()
                    .pl(px(gutter_w + 8.))
                    .when(!self.wraps(), |d| d.pr(px(40.)))
                    .text_color(theme::bone())
                    .child(StyledText::new(SharedString::from(text)).with_highlights(styles)),
            )
            .when(caret_here, |d| {
                d.child(div().absolute().top(px(2.)).bottom(px(2.)).left(px(caret_x + 8.)).w(px(2.)).bg(theme::frost()))
            })
            // Over the text, which slides away under it.
            .child(
                div().absolute().top_0().left(shift).h_full().w(px(gutter_w)).bg(theme::void()).child(
                    div()
                        .size_full()
                        .pr(px(12.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .bg(if kind == RowKind::Changed { tint } else { theme::abyss() })
                        .border_r_1()
                        .border_color(theme::line())
                        .text_color(if is_caret_row && focused { theme::body() } else { theme::mute() })
                        .when(seg == Some(0), |d| d.child((ix + 1).to_string())),
                ),
            )
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fid = window.text_system().resolve_font(&gpui::font(self.font.clone()));
        if let Ok(size) = window.text_system().advance(fid, theme::TEXT_CODE, 'm') {
            self.char_w = size.width.into();
        }
        let count = self.view_rows();
        let widest = self.line_view_row(self.buffer.widest_row());
        let empty = self.buffer.is_empty();
        div()
            .id("editor")
            .key_context("KerfEditor")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .bg(theme::void())
            .font_family(self.font.clone())
            .text_size(theme::TEXT_CODE)
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
            .on_action(cx.listener(|this, _: &Left, _, cx| this.mv(Move::Left, false, cx)))
            .on_action(cx.listener(|this, _: &Right, _, cx| this.mv(Move::Right, false, cx)))
            .on_action(cx.listener(|this, _: &Up, _, cx| this.mv(Move::Up, false, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.mv(Move::Down, false, cx)))
            .on_action(cx.listener(|this, _: &WordLeft, _, cx| this.mv(Move::WordLeft, false, cx)))
            .on_action(cx.listener(|this, _: &WordRight, _, cx| this.mv(Move::WordRight, false, cx)))
            .on_action(cx.listener(|this, _: &LineStart, _, cx| this.mv(Move::LineStart, false, cx)))
            .on_action(cx.listener(|this, _: &LineEnd, _, cx| this.mv(Move::LineEnd, false, cx)))
            .on_action(cx.listener(|this, _: &DocStart, _, cx| this.mv(Move::DocStart, false, cx)))
            .on_action(cx.listener(|this, _: &DocEnd, _, cx| this.mv(Move::DocEnd, false, cx)))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                let n = this.page_rows();
                this.mv(Move::PageUp(n), false, cx)
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                let n = this.page_rows();
                this.mv(Move::PageDown(n), false, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| this.mv(Move::Left, true, cx)))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| this.mv(Move::Right, true, cx)))
            .on_action(cx.listener(|this, _: &SelectUp, _, cx| this.mv(Move::Up, true, cx)))
            .on_action(cx.listener(|this, _: &SelectDown, _, cx| this.mv(Move::Down, true, cx)))
            .on_action(cx.listener(|this, _: &SelectWordLeft, _, cx| this.mv(Move::WordLeft, true, cx)))
            .on_action(cx.listener(|this, _: &SelectWordRight, _, cx| this.mv(Move::WordRight, true, cx)))
            .on_action(cx.listener(|this, _: &SelectLineStart, _, cx| this.mv(Move::LineStart, true, cx)))
            .on_action(cx.listener(|this, _: &SelectLineEnd, _, cx| this.mv(Move::LineEnd, true, cx)))
            .on_action(cx.listener(|this, _: &SelectDocStart, _, cx| this.mv(Move::DocStart, true, cx)))
            .on_action(cx.listener(|this, _: &SelectDocEnd, _, cx| this.mv(Move::DocEnd, true, cx)))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| {
                this.buffer.backspace(false);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &BackspaceWord, _, cx| {
                this.buffer.backspace(true);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &Delete, _, cx| {
                this.buffer.delete_forward(false);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteWord, _, cx| {
                this.buffer.delete_forward(true);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &Newline, _, cx| {
                this.buffer.newline();
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &InsertTab, _, cx| {
                // Tab on a multi-line selection indents it; otherwise inserts spaces.
                if this.buffer.multi_line_selection() {
                    this.buffer.indent(TAB);
                } else {
                    this.buffer.insert(&" ".repeat(TAB));
                }
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteToLineStart, _, cx| {
                this.buffer.delete_to_line_start();
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteToLineEnd, _, cx| {
                this.buffer.delete_to_line_end();
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &ClearAll, _, cx| {
                this.buffer.clear_all();
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DeleteLine, _, cx| {
                this.buffer.delete_lines();
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &SelectLine, _, cx| {
                this.buffer.select_line();
                this.after_move(cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineUp, _, cx| {
                this.buffer.move_lines(false);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &MoveLineDown, _, cx| {
                this.buffer.move_lines(true);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DuplicateLineUp, _, cx| {
                this.buffer.duplicate_lines(false);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &DuplicateLineDown, _, cx| {
                this.buffer.duplicate_lines(true);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &Indent, _, cx| {
                this.buffer.indent(TAB);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &Outdent, _, cx| {
                this.buffer.outdent(TAB);
                this.after_edit(cx)
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.buffer.select_all();
                cx.notify()
            }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                if let Some(t) = this.buffer.selected_text() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                }
            }))
            .on_action(cx.listener(|this, _: &Cut, _, cx| {
                if let Some(t) = this.buffer.cut() {
                    cx.write_to_clipboard(ClipboardItem::new_string(t));
                    this.after_edit(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let whole = this.buffer.is_empty() && !t.is_empty();
                    this.paste_text(&t, cx);
                    if whole {
                        cx.emit(EditorEvent::Filled);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                if this.buffer.undo() {
                    this.after_edit(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                if this.buffer.redo() {
                    this.after_edit(cx)
                }
            }))
            .on_action(cx.listener(|_, _: &Submit, _, cx| cx.emit(EditorEvent::Submit)))
            .on_action(cx.listener(|_, _: &Blur, _, cx| cx.emit(EditorEvent::Blur)))
            // Where this editor is, for the mouse and for wrapping.
            .child(super::widgets::measure(&self.bounds))
            .child(
                uniform_list(
                    "editor-rows",
                    count,
                    cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                        let focused = this.focus.is_focused(window);
                        let mut last = None;
                        let row = |ix: usize| {
                            let at = match this.live.as_ref().and_then(|l| l.rows.get(ix)) {
                                Some(LiveRow::Line { row, .. }) => Some(*row),
                                _ => None,
                            };
                            let here = this.here.as_ref().is_some_and(|r| at.is_some_and(|a| r.contains(&a)));
                            let line = this.render_row(ix, focused, &mut last, cx);
                            let shift = this.shift();
                            div()
                                .relative()
                                .min_w_full()
                                .child(line)
                                .when(here, |d| {
                                    d.child(div().absolute().left(shift).top_0().h_full().w(px(3.)).bg(theme::frost()))
                                })
                                .into_any_element()
                        };
                        range.map(row).collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full()
                .with_horizontal_sizing_behavior(if self.wraps() {
                    ListHorizontalSizingBehavior::FitList
                } else {
                    ListHorizontalSizingBehavior::Unconstrained
                })
                .with_width_from_item(Some(widest)),
            )
            .when(empty && self.focus.is_focused(window), |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .left(px(self.gutter_w() + 12.))
                        .h(theme::ROW_CODE)
                        .flex()
                        .items_center()
                        .text_color(theme::faint())
                        .child(self.placeholder.clone()),
                )
            })
    }
}
