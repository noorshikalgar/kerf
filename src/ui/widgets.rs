//! Small shared primitives (docs/03-style.md §5). New pattern used twice → lives here.

use crate::git::ChangeStatus;
use crate::theme;
use gpui::{div, prelude::*, px, Div, FontWeight, Hsla, SharedString, Stateful};

/// Width of `n` characters at list text size (the app font is monospace).
pub fn ch(n: f32) -> gpui::Pixels {
    px((n * theme::char_w() * f32::from(theme::TEXT_LIST) / f32::from(theme::TEXT_CODE)).ceil())
}

/// Place for one line of text (`one`) that gives way when the row gets tight.
pub fn el() -> Div {
    div().min_w_0().overflow_hidden().whitespace_nowrap()
}

/// `1 file`, `2 files`.
pub fn plural(n: usize, what: &str) -> String {
    format!("{} {what}{}", thousands(n as u64), if n == 1 { "" } else { "s" })
}

/// A box with a thin line around it. Its title and labels sit on the line (`on_top`,
/// `on_bottom`), so the line is its own first child: gpui paints real borders over children.
pub fn boxed(active: bool) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .bg(theme::void())
        .p(px(1.))
        .child(div().absolute().inset_0().border_1().border_color(if active { theme::frost() } else { theme::line() }))
}

fn on_border() -> Div {
    div()
        .absolute()
        .h(px(20.))
        .px(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .bg(theme::void())
        .whitespace_nowrap()
        .text_size(theme::TEXT_LIST)
}

/// Text starts exactly above the text in the box: 4 + 8 = 12 px.
pub fn on_top() -> Div {
    on_border().top(px(-10.)).left(px(4.)).font_weight(FontWeight::MEDIUM)
}

pub fn on_top_right() -> Div {
    on_border().top(px(-10.)).right(px(4.))
}

pub fn on_bottom() -> Div {
    on_border().gap(px(18.)).bottom(px(-10.)).right(px(4.)).text_size(theme::TEXT_CONTROL)
}

/// Under the mouse, small things get a line around them. gpui picks the text colour before it
/// knows what is hovered, so a hover must never count on changing it: a filled background
/// makes the text vanish. `on`: the thing sits on an accent-filled row.
pub fn outlined(d: Stateful<Div>, on: bool) -> Stateful<Div> {
    d.border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .hover(move |s| s.border_color(if on { theme::on() } else { theme::frost() }))
}

/// A word that can be clicked.
pub fn link(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    tip: impl Into<SharedString>,
) -> Stateful<Div> {
    link_on(id, label, tip, false)
}

/// The same; `on` when it sits on an accent-filled row.
pub fn link_on(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    tip: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    let tip = tip.into();
    outlined(div().id(id), on)
        .flex_none()
        .h(px(20.))
        .px(px(4.))
        .mx(px(-5.))
        .flex()
        .items_center()
        .whitespace_nowrap()
        .when(!tip.is_empty(), |d| d.tooltip(move |_, cx| cx.new(|_| Tip(tip.clone())).into()))
        .child(label.into())
}

/// `n/p change`: a key and what it does, clickable.
pub fn key_hint(
    id: impl Into<gpui::ElementId>,
    key: &str,
    what: impl Into<SharedString>,
    action: Box<dyn gpui::Action>,
) -> Stateful<Div> {
    outlined(div().id(id), false)
        .flex_none()
        .h_full()
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(7.))
        .whitespace_nowrap()
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
        .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child(keys(key)))
        .child(what.into())
}

/// A button with a border, for the one or two things to do on an otherwise empty page.
pub fn button(id: impl Into<gpui::ElementId>, key: &str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_1()
        .border_color(theme::line_hi())
        .text_color(theme::bone())
        .cursor_pointer()
        .hover(|s| s.border_color(theme::frost()).bg(theme::ash()))
        .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child(keys(key)))
        .child(label.into())
}

/// Blinking is distracting; a plain bar after the text shows where typing goes.
pub fn caret() -> Div {
    div().flex_none().w(px(2.)).h(px(16.)).bg(theme::frost())
}

/// Filled share of a line, e.g. files reviewed.
pub fn progress(done: usize, all: usize, chars: f32) -> Div {
    let share = if all == 0 { 0. } else { done as f32 / all as f32 };
    div()
        .flex_none()
        .w(ch(chars))
        .h(px(8.))
        .bg(theme::slate())
        .child(div().h_full().w(gpui::relative(share)).bg(theme::frost()))
}

/// Remembers where an element is on screen, and repaints once when its size changed.
pub fn measure(cell: &std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>) -> impl IntoElement {
    let cell = cell.clone();
    gpui::canvas(
        move |b, window, cx| {
            if cell.replace(b).size != b.size {
                window.defer(cx, |window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Height of the whole rows that fit, so the last one is never cut in half.
pub fn whole_rows(area: gpui::Bounds<gpui::Pixels>, row: gpui::Pixels) -> Option<gpui::Pixels> {
    let n = (area.size.height / row).floor();
    (n >= 1.).then_some(row * n)
}

/// Title and rows of a panel over the screen.
pub fn section(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .h(px(28.))
        .px(theme::PAD)
        .pt(px(6.))
        .flex()
        .items_center()
        .text_color(theme::mute())
        .child(text.into())
}

pub fn status_color(s: ChangeStatus) -> Hsla {
    match s {
        ChangeStatus::Added => theme::add_fg(),
        ChangeStatus::Deleted => theme::del_fg(),
        ChangeStatus::Modified | ChangeStatus::TypeChange => theme::mod_fg(),
        ChangeStatus::Renamed | ChangeStatus::Copied => theme::frost(),
    }
}

pub fn status_word(s: ChangeStatus) -> &'static str {
    match s {
        ChangeStatus::Added => "new file",
        ChangeStatus::Deleted => "deleted",
        ChangeStatus::Modified => "changed",
        ChangeStatus::Renamed => "renamed",
        ChangeStatus::Copied => "copied",
        ChangeStatus::TypeChange => "type changed",
    }
}

pub fn status_glyph(s: ChangeStatus) -> Div {
    div().flex_none().font_weight(FontWeight::BOLD).text_color(status_color(s)).child(s.glyph())
}

/// `+42 −8`; nothing for a side without lines.
pub fn counts(add: Option<u64>, del: Option<u64>) -> Div {
    let side = |sign: &str, n: Option<u64>, color: Hsla| {
        n.filter(|n| *n > 0).map(|n| div().text_color(color).child(format!("{sign}{}", thousands(n))))
    };
    div().flex().flex_none().gap(px(8.)).children(side("+", add, theme::add_fg())).children(side(
        "−",
        del,
        theme::del_fg(),
    ))
}

/// The same in two columns, so numbers line up down a list. `on`: one colour, for a filled row.
pub fn count_columns(add: Option<u32>, del: Option<u32>, binary: bool, on: bool) -> Div {
    let cell = |text: String, color: Hsla| {
        div().w(ch(5.)).flex().justify_end().text_color(if on { theme::on() } else { color }).child(text)
    };
    // Five digits would run into the next column. The exact number is above the diff.
    let short = |n: u32| if n < 10_000 { n.to_string() } else { format!("{}k", n / 1000) };
    let n =
        |sign: &str, n: Option<u32>| n.filter(|n| *n > 0).map(|n| format!("{sign}{}", short(n))).unwrap_or_default();
    let d = div().flex().flex_none();
    if binary {
        return d.child(
            div()
                .w(ch(10.))
                .flex()
                .justify_end()
                .text_color(theme::mute())
                .when(on, |d| d.text_color(theme::on()))
                .child("binary"),
        );
    }
    d.child(cell(n("+", add), theme::add_fg())).child(cell(n("−", del), theme::del_fg()))
}

/// Plain text tooltip.
pub struct Tip(pub SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        // gpui puts a tooltip right at the pointer, over the thing it explains. The empty
        // space moves it below; near the bottom edge gpui flips it, and it stands above.
        div().py(px(18.)).child(
            div()
                .px(px(8.))
                .py(px(4.))
                .bg(theme::crypt())
                .border_1()
                .border_color(theme::line_hi())
                // Drawn outside the window's root, so it does not get its font from there.
                .font_family(theme::font())
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::bone())
                .child(keys(&self.0)),
        )
    }
}

pub fn spinner() -> Div {
    div().flex_none().text_color(theme::mute()).child("reading…")
}

/// "3d", "5h", "just now"
pub fn age(ts: i64) -> String {
    let now =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(ts);
    let s = (now - ts).max(0);
    match s {
        0..=59 => "now".into(),
        60..=3599 => format!("{}m", s / 60),
        3600..=86_399 => format!("{}h", s / 3600),
        86_400..=2_591_999 => format!("{}d", s / 86_400),
        2_592_000..=31_535_999 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

/// Human byte size.
pub fn bytes(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024. && u < U.len() - 1 {
        v /= 1024.;
        u += 1;
    }
    if u == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[u])
    }
}

/// Thousands separator.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Shortcut labels are written Mac-style (⌘⇧N). Elsewhere they read "Ctrl+Shift+N".
pub fn keys(label: &str) -> String {
    if cfg!(target_os = "macos") {
        return label.to_string();
    }
    let mut out = String::with_capacity(label.len() + 8);
    for ch in label.chars() {
        match ch {
            '⌘' | '⌃' => out.push_str("Ctrl+"),
            '⌥' => out.push_str("Alt+"),
            '⇧' => out.push_str("Shift+"),
            '↵' => out.push_str("Enter"),
            '⌫' => out.push_str("Backspace"),
            '⌦' => out.push_str("Delete"),
            '⇥' => out.push_str("Tab"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod key_label_tests {
    #[test]
    fn labels_translate_off_macos() {
        let l = super::keys("New window  ⌘⇧N");
        if cfg!(target_os = "macos") {
            assert_eq!(l, "New window  ⌘⇧N");
        } else {
            assert_eq!(l, "New window  Ctrl+Shift+N");
        }
    }
}
