//! The frame around the code: the top line (what is compared), the bottom line (mode, keys,
//! find, messages), and the single line of focus mode.

use super::app::{Input, Kerf, Pane, RangeState};
use super::icons::{icon, mark};
use super::one_line::one;
use super::widgets::{self, boxed, caret, ch, counts, el, key_hint, link, plural, status_glyph};
use super::*;
use crate::git::RangeMode;
use crate::theme;
use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Stateful, Window,
    WindowControlArea,
};

/// Width of the window's own buttons, where they stand in our top row.
const BUTTONS_W: f32 = if cfg!(windows) { 3. * 44. } else { 0. };

/// What the top row has for itself.
pub fn top_width(window: &Window) -> f32 {
    f32::from(window.viewport_size().width) - BUTTONS_W
}

/// Minimise, maximise, close. They lie over everything, so a window can always be closed.
pub fn windows_buttons(focus: bool, window: &Window) -> Option<AnyElement> {
    let button = |id: &'static str, pic: &'static str, area, over: gpui::Hsla| {
        div()
            .id(id)
            .w(px(44.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .window_control_area(area)
            .hover(move |s| s.bg(over))
            .child(icon(pic, theme::body()).size(px(14.)))
    };
    let max = if window.is_maximized() { "copy" } else { "square" };
    cfg!(windows).then(|| {
        div()
            .absolute()
            .top_0()
            .right_0()
            .h(if focus { theme::HEAD_H } else { theme::TOP_H })
            .flex()
            .child(button("win-min", "minus", WindowControlArea::Min, theme::ash()))
            .child(button("win-max", max, WindowControlArea::Max, theme::ash()))
            .child(button("win-close", "x", WindowControlArea::Close, theme::del_fg().opacity(0.4)))
            .into_any_element()
    })
}

/// Lets the user drag the window by this bar where we draw the title bar ourselves.
fn window_bar(d: Stateful<Div>, window: &Window) -> Stateful<Div> {
    if cfg!(windows) {
        // Behind everything in the bar: what is not a button moves the window. The upper edge is
        // left free, it changes the height.
        let edge = if window.is_maximized() { 0. } else { 4. };
        // `occlude`: the page behind takes the keyboard on a click, and gpui then keeps the click
        // from Windows, so the window would not move.
        let empty = div().absolute().top(px(edge)).bottom_0().left_0().right_0().occlude();
        return d.relative().pr(px(BUTTONS_W + 12.)).child(empty.window_control_area(WindowControlArea::Drag));
    }
    let mac = cfg!(target_os = "macos");
    if !mac && !client_decorated(window) {
        return d;
    }
    d.when(mac, |d| d.pl(px(80.))).on_mouse_down(MouseButton::Left, move |ev, window, _| match ev.click_count {
        2 if mac => window.titlebar_double_click(),
        2 => window.zoom_window(),
        _ => window.start_window_move(),
    })
}

/// Linux compositors without server decorations: we are the title bar.
fn client_decorated(window: &Window) -> bool {
    !cfg!(any(target_os = "macos", windows)) && matches!(window.window_decorations(), gpui::Decorations::Client { .. })
}

/// Clicks on a control must not start a window drag.
pub fn keep_click(d: Stateful<Div>) -> Stateful<Div> {
    d.when(cfg!(windows), |d| d.occlude()).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// Names up to this long are never cut in the top line; `main` always stays whole.
const LONG: usize = 12;

/// `[b] main`: one side of what is compared, and the key that changes it.
pub fn side_button(
    id: &'static str,
    key: &'static str,
    name: String,
    tip: String,
    note: Option<String>,
) -> Stateful<Div> {
    let give = if name.chars().count() > LONG { 1. } else { 0. };
    let mut place = keep_click(
        widgets::outlined(div().id(id), false)
            .h(px(28.))
            .min_w_0()
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(8.))
            .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
            .child(div().flex_none().font_weight(FontWeight::BOLD).text_color(theme::frost()).child(key))
            .child(el().font_weight(FontWeight::MEDIUM).text_color(theme::bone()).child(one(name)))
            .when_some(note, |x, s| x.child(el().max_w(px(180.)).child(one(s)))),
    );
    place.style().flex_shrink = Some(give);
    place
}

/// From the old side to the new one.
pub fn arrow() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(1.))
        .text_color(theme::mute())
        .child(div().w(px(18.)).h(px(1.)).bg(theme::mute()))
        .child("▸")
}

pub fn swap_button() -> Stateful<Div> {
    keep_click(
        widgets::outlined(div().id("swap"), false)
            .flex_none()
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(|_, cx| cx.new(|_| widgets::Tip("Swap the two sides  S".into())).into())
            .child(icon("arrow-left-right", theme::frost())),
    )
}

impl Kerf {
    pub fn render_top(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let empty_bar = || div().id("top").h(theme::TOP_H).flex_none().flex().items_center().gap(px(12.)).px(px(16.));
        let bar = window_bar(empty_bar(), window).child(keep_click(
            widgets::outlined(div().id("home"), false)
                .flex_none()
                .size(px(30.))
                .mx(px(-5.))
                .flex()
                .items_center()
                .justify_center()
                .tooltip(|_, cx| cx.new(|_| widgets::Tip("Start page  q".into())).into())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_start(cx)))
                .child(mark()),
        ));
        let end = |bar: Stateful<Div>| -> AnyElement {
            bar.when(client_decorated(window), |d| d.child(window_controls(window))).into_any_element()
        };
        if self.start_visible() {
            // The page itself shows the icon and the name.
            return end(window_bar(empty_bar(), window)
                .child(div().flex_1())
                .when(self.repo_loading, |d| d.child(widgets::spinner())));
        }
        if let Some(id) = self.active_scratch_id() {
            return end(self.compare_row(bar, id, window, cx));
        }
        let repo = self.repo_path.is_some().then(|| {
            keep_click(
                widgets::outlined(div().id("repo-switcher"), false)
                    .flex_none()
                    .max_w(px(220.))
                    .h(px(28.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .tooltip(|_, cx| cx.new(|_| widgets::Tip("Another repository  ⌘P".into())).into())
                    .on_click(cx.listener(|this, _, _, cx| this.open_repo_menu(cx)))
                    .child(icon("folder-git-2", theme::frost()))
                    .child(
                        el().font_weight(FontWeight::BOLD).text_color(theme::bone()).child(one(self.repo_name.clone())),
                    ),
            )
        });
        // `[b] main`: the key that changes it stands in front, as in `[1] files`.
        let side = |id: &'static str, key: &'static str, value: Option<&String>, tip: &'static str| {
            let d = value.map(|v| self.describe(v));
            let name = d.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "choose…".into());
            let tip = if name.chars().count() > LONG {
                format!("{tip}: {name}  {}", &key[1..2])
            } else {
                format!("{tip}  {}", &key[1..2])
            };
            side_button(id, key, name, tip, d.and_then(|d| d.subject))
        };
        let data = self.range_data();
        let unrelated = data.is_some_and(|d| d.cmp.unrelated());
        let since_commit = self.since_commit();
        let view = if since_commit {
            super::work::part_label(self.part)
        } else if unrelated {
            "no shared history"
        } else {
            match self.mode {
                RangeMode::PrMerge => "since they split",
                RangeMode::Compare => "tip to tip",
            }
        };
        let view_color = if unrelated { theme::mod_fg() } else { theme::mute() };
        // In a small window words go first; icons, numbers and names stay.
        let width = top_width(window);
        let (words, view_word) = (width >= 1200., width >= 1000.);
        let fact = |pic: &'static str, n: usize, what: &str| {
            let all = plural(n, what);
            let (num, word) = all.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or_default();
            div()
                .id(pic)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .when(!words, |d| d.tooltip(move |_, cx| cx.new(|_| widgets::Tip(all.clone().into())).into()))
                .child(icon(pic, theme::body()))
                .child(div().font_weight(FontWeight::BOLD).text_color(theme::bone()).child(num))
                .when(words, |d| d.child(word))
        };
        // The two sides are the wrong way round: say so and offer the way out.
        let reversed = data.is_some_and(|r| {
            r.cmp.work.is_none() && r.changes.is_empty() && r.cmp.ahead.is_empty() && !r.cmp.behind.is_empty()
        });
        end(bar
            .children(repo)
            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(theme::line()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        side("base", "[b]", self.base.as_ref(), "Choose base, the old side")
                            .on_click(cx.listener(|this, _, _, cx| this.open_picker(app::Which::Base, cx))),
                    )
                    .child(arrow())
                    .child(
                        side("compare", "[c]", self.compare.as_ref(), "Choose compare, the new side")
                            .on_click(cx.listener(|this, _, _, cx| this.open_picker(app::Which::Compare, cx))),
                    )
                    // What is not committed is always the new side.
                    .when(!self.on_work(), |d| {
                        d.child(swap_button().on_click(cx.listener(|this, _, _, cx| this.swap(cx))))
                    }),
            )
            .child(keep_click(
                widgets::outlined(div().id("views"), false)
                    .flex_none()
                    .h(px(28.))
                    .px(px(6.))
                    .mx(px(-8.))
                    .flex()
                    .items_center()
                    .text_color(view_color)
                    .tooltip(move |_, cx| {
                        let tip = if view_word { String::new() } else { format!("{view}. ") };
                        let what = if since_commit {
                            "Everything, only staged, or not staged"
                        } else {
                            "What counts as a change"
                        };
                        cx.new(|_| widgets::Tip(format!("{tip}{what}  m").into())).into()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.close_overlays();
                        if this.since_commit() {
                            return this.next_part(cx);
                        }
                        this.info_open = true;
                        cx.notify();
                    }))
                    .child(if view_word {
                        view.into_any_element()
                    } else {
                        icon("git-fork", view_color).into_any_element()
                    }),
            ))
            .child(div().flex_1())
            .when(self.repo_loading || matches!(self.range, RangeState::Loading), |d| d.child(widgets::spinner()))
            .when(reversed, |d| {
                // By its key, not its name: a long name would push the message out.
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.))
                        .text_color(theme::bone())
                        .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("[c]"))
                        .child("has nothing new"),
                )
                .child(keep_click(
                    div()
                        .id("swap-back")
                        .flex_none()
                        .h(px(28.))
                        .px(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .border_1()
                        .border_color(theme::frost())
                        .text_color(theme::bone())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::ash()))
                        .on_click(cx.listener(|this, _, _, cx| this.swap(cx)))
                        .child(icon("arrow-left-right", theme::frost()))
                        .child("swap sides")
                        .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("S")),
                ))
            })
            .when_some(data.filter(|_| !reversed), |d, r| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(20.))
                        .when(!since_commit, |d| d.child(fact("git-commit-horizontal", r.cmp.ahead.len(), "commit")))
                        .child(fact("file-diff", r.changes.len(), "file"))
                        .child(counts(Some(r.additions), Some(r.deletions))),
                )
            }))
    }

    /// `change 2 of 5` while n / p stand on one, else how many there are.
    pub fn change_label(&self) -> String {
        let n = self.loaded().map(|l| l.rows.changes.len()).unwrap_or(0);
        match self.chg {
            Some(i) if i < n => format!("change {} of {n}", i + 1),
            _ => plural(n, "change"),
        }
    }

    /// `[x] mark reviewed` for the file on screen.
    pub fn read_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let t = self.current_target()?;
        if t.commit.is_some() || t.scratch.is_some() || t.change.is_generated() {
            return None;
        }
        let read = self.is_read(&t.change.path);
        let label = if read { "[x] reviewed" } else { "[ ] mark reviewed" };
        Some(
            link("mark", label, "Reviewed, and on to the next file  x")
                .text_color(if read { theme::add_fg() } else { theme::bone() })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_read(None, true, cx))),
        )
    }

    /// Everything focus mode keeps besides the code.
    pub fn render_focus_line(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let bar = div()
            .id("focus-line")
            .h(theme::HEAD_H)
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(theme::PAD)
            .bg(theme::crypt());
        let (done, all) = self.progress();
        window_bar(bar, window)
            .when_some(self.current_target(), |d, t| {
                d.child(status_glyph(t.change.status))
                    .child(path_text(&t.change.path))
                    .child(div().flex_none().text_color(theme::mute()).child(self.change_label()))
            })
            .child(div().flex_1())
            .when(self.view_commit.is_none() && all > 0, |d| {
                d.child(div().flex_none().text_color(theme::mute()).child(format!("{done}/{all}")))
            })
            .children(self.read_button(cx).map(keep_click))
            .child(keep_click(
                link("leave-focus", "F leave focus", "Show the lists again  F or Esc")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_part(view_list::Part::Focus, cx))),
            ))
            .when(client_decorated(window), |d| d.child(window_controls(window)))
            .into_any_element()
    }

    fn back_word(&self) -> &'static str {
        if self.active_scratch().is_some() {
            "back to the compare"
        } else {
            "back to the review"
        }
    }

    fn mode_word(&self) -> &'static str {
        if self.shortcuts_open {
            "KEYS"
        } else if self.view_open {
            "VIEW"
        } else if self.input == Input::Command {
            "COMMAND"
        } else if self.overlay_open() {
            "CHOOSE"
        } else if self.finding() {
            "FIND"
        } else if self.input == Input::Filter {
            "FILTER"
        } else if self.start_visible() {
            "START"
        } else if self.active_scratch().is_some() {
            if self.typing {
                "TYPING"
            } else {
                "COMPARE"
            }
        } else if self.view_commit.is_some() {
            "COMMIT"
        } else {
            "REVIEW"
        }
    }

    /// The bottom line. Hidden in focus mode or by choice, but it comes back while it has
    /// something to say or typing goes there.
    pub fn render_foot(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quiet = self.focused || self.persisted.hide.keys;
        if quiet && self.flash.is_none() && !self.finding() && !self.overlay_open() && self.input == Input::None {
            return None;
        }
        let bar = div()
            .id("foot")
            .h(theme::FOOT_H)
            .flex_none()
            .flex()
            .items_center()
            .overflow_hidden()
            .bg(theme::crypt())
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .bg(theme::frost())
                    .text_color(theme::on())
                    .font_weight(FontWeight::BOLD)
                    .child(self.mode_word()),
            );
        if let Some((msg, undo)) = self.flash.clone().filter(|_| self.input != Input::Find) {
            return Some(
                bar.child(el().px(px(10.)).text_color(theme::bone()).child(one(msg)))
                    .when(undo, |d| d.child(key_hint("undo", "u", "undo", Box::new(UndoRead))))
                    .into_any_element(),
            );
        }
        if self.finding() && !self.overlay_open() {
            return Some(self.find_line(bar, cx).into_any_element());
        }
        // Whole hints only: what does not fit is on the keys page, whose own hint always stays.
        let mut room = self.win_w - f32::from(ch(self.mode_word().len() as f32)) - 28.;
        room -= if self.overlay_open() { 0. } else { f32::from(ch(12.)) + 54. };
        room -= if self.ignore_ws { f32::from(ch(18.)) + 20. } else { 0. };
        // Words that calm, but only where nothing else needs the room.
        let note = self.in_compare() && !self.overlay_open() && self.win_w >= 1200.;
        room -= if note { f32::from(ch(18.)) + 20. } else { 0. };
        let mut hints = self.hints();
        let wide = |h: &(&str, &str, Box<dyn gpui::Action>)| {
            f32::from(ch((widgets::keys(h.0).chars().count() + h.1.chars().count()) as f32)) + 28.
        };
        while hints.len() > 1 && hints.iter().map(wide).sum::<f32>() > room {
            hints.remove(hints.len() - 2);
        }
        let review = !self.start_visible() && self.active_scratch().is_none() && !self.overlay_open();
        let compare = self.in_compare() && !self.overlay_open();
        Some(
            bar.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .overflow_hidden()
                    .children(hints.into_iter().enumerate().map(|(i, (k, w, a))| key_hint(("hint", i), k, w, a))),
            )
            .when(self.ignore_ws && (review || compare), |d| {
                d.child(
                    widgets::outlined(div().id("ws-off"), false)
                        .h_full()
                        .px(px(10.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .text_color(theme::mod_fg())
                        .tooltip(|_, cx| cx.new(|_| widgets::Tip("Show white space changes again  w".into())).into())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_part(view_list::Part::Whitespace, cx)))
                        .child("white space hidden"),
                )
            })
            .when(note, |d| {
                d.child(div().flex_none().px(px(10.)).text_color(theme::mute()).child("no file is changed"))
            })
            .when(review, |d| d.child(key_hint("to-focus", "F", "focus", Box::new(ToggleFocus))))
            .when(!self.start_visible() && !self.overlay_open(), |d| {
                d.child(key_hint("to-view", ",", "view", Box::new(OpenView)))
            })
            .into_any_element(),
        )
    }

    fn hints(&self) -> Vec<(&'static str, &'static str, Box<dyn gpui::Action>)> {
        if self.shortcuts_open || self.info_open {
            return vec![("Esc", "close", Box::new(Cancel))];
        }
        if self.view_open {
            return vec![
                ("↑↓", "move", Box::new(Down)),
                ("↵", "switch", Box::new(Confirm)),
                ("Esc", "close", Box::new(Cancel)),
            ];
        }
        if self.overlay_open() {
            let mut v: Vec<(_, _, Box<dyn gpui::Action>)> =
                vec![("↑↓", "move", Box::new(Down)), ("↵", "choose", Box::new(Confirm))];
            if self.picker.is_some() {
                v.push(("⇥", "other side", Box::new(OtherSide)));
            }
            v.push(("Esc", "back", Box::new(Cancel)));
            return v;
        }
        if self.input == Input::Filter {
            return vec![("↵", "open the first", Box::new(Confirm)), ("Esc", "done", Box::new(Cancel))];
        }
        if self.start_visible() {
            let empty = self.start_len() == 0;
            let v: Vec<(_, _, Box<dyn gpui::Action>)> = vec![
                if empty { ("←→", "move", Box::new(Right)) } else { ("↑↓", "move", Box::new(Down)) },
                ("↵", "open", Box::new(Confirm)),
                ("?", "keys", Box::new(ShowShortcuts)),
            ];
            return v
                .into_iter()
                .chain(
                    (self.repo_path.is_some() || self.active_tab.is_some())
                        .then(|| ("q", self.back_word(), Box::new(StartPage) as Box<dyn gpui::Action>)),
                )
                .collect();
        }
        if self.active_scratch().is_some() {
            if self.typing {
                return vec![
                    ("Esc", "stop typing, use keys", Box::new(Cancel)),
                    ("⌘V", "paste", Box::new(Paste)),
                    ("⌘W", "close", Box::new(CloseTab)),
                    // Letters go into the text here, so only keys that work while typing.
                    ("⌘/", "keys", Box::new(ShowShortcuts)),
                ];
            }
            let p = self.active_scratch_id().and_then(|id| self.editors.get(&id));
            let changed = p.is_some_and(|p| !p.facts.changes.is_empty() && p.facts.empty == [false, false]);
            let from_file = p.is_some_and(|p| p.sources.iter().any(Option::is_some));
            let mut v: Vec<(_, _, Box<dyn gpui::Action>)> = Vec::new();
            if changed {
                v.push(("n/p", "change", Box::new(NextHunk)));
            }
            if p.is_some_and(|p| !p.any_not_text() && p.facts.empty != [true, true]) {
                v.push(("/", "find", Box::new(OpenFind)));
            }
            v.push(("b", "old file", Box::new(SetBase)));
            v.push(("c", "new file", Box::new(SetCompare)));
            v.push(("1/2", "type in old, new", Box::new(TypeOld)));
            v.push(("S", "swap", Box::new(Swap)));
            if from_file {
                v.push(("r", "read files again", Box::new(Refresh)));
            }
            v.push(("w", "white space", Box::new(ToggleWhitespace)));
            if self.repo_path.is_some() {
                v.push(("Esc", "back", Box::new(Cancel)));
            }
            v.push(("?", "keys", Box::new(ShowShortcuts)));
            return v;
        }
        if self.pane == Pane::Commits {
            return vec![
                ("j/k", "commit", Box::new(Down)),
                ("n/p", "change", Box::new(NextHunk)),
                ("x", "read", Box::new(MarkRead)),
                ("b", "set base", Box::new(SetBase)),
                ("c", "set compare", Box::new(SetCompare)),
                ("y", "copy hash", Box::new(CopyItem)),
                ("Esc", "all changes", Box::new(Cancel)),
                ("?", "keys", Box::new(ShowShortcuts)),
            ];
        }
        let split = self.layout == crate::diff::Layout::Split;
        let mut v: Vec<(_, _, Box<dyn gpui::Action>)> = vec![
            ("n/p", "change", Box::new(NextHunk)),
            ("[ ]", "file", Box::new(NextFile)),
            ("x", if self.view_commit.is_some() { "read" } else { "reviewed" }, Box::new(MarkRead)),
            ("U", if self.since_commit() { "back" } else { "not committed" }, Box::new(ToggleWork)),
            ("s", if split { "one column" } else { "split" }, Box::new(ToggleSplit)),
            ("/", "find", Box::new(OpenFind)),
            (":", "command", Box::new(OpenCommand)),
        ];
        if self.view_commit.is_some() {
            v.push(("Esc", "all changes", Box::new(Cancel)));
        }
        v.push(("?", "keys", Box::new(ShowShortcuts)));
        v
    }

    fn find_line(&self, bar: Stateful<Div>, cx: &mut Context<Self>) -> Stateful<Div> {
        let f = &self.find;
        let (n, typing) = (self.found(), self.input == Input::Find);
        let hint = if f.of.is_some() { "find in both sides" } else { "find in every changed file" };
        let (count, color) = if f.query.is_empty() {
            (String::new(), theme::body())
        } else if f.working {
            ("searching…".into(), theme::mute())
        } else if n == 0 {
            ("not found".into(), theme::del_fg())
        } else {
            (format!("{} of {}", f.at + 1, widgets::thousands(n as u64)), theme::body())
        };
        bar.child(
            div()
                .id("find-text")
                .h_full()
                .flex_1()
                .min_w_0()
                .max_w(px(420.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_text()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.input = Input::Find;
                    cx.notify();
                }))
                .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("/"))
                .child(typed(&f.query, hint, typing)),
        )
        .child(div().flex_none().px(px(10.)).text_color(color).child(count))
        .when(f.of.is_none() && self.index_cut(), |d| {
            d.child(div().flex_none().text_color(theme::mod_fg()).child("very large files are not searched"))
        })
        .child(key_hint("find-next", "↵", "next", Box::new(Confirm)))
        .child(key_hint("find-prev", "⇧↵", "previous", Box::new(ConfirmBack)))
        .child(key_hint("find-close", "Esc", "close", Box::new(Cancel)))
    }

    /// Space between the lists and the code: drag to resize, double click for the usual size.
    pub fn render_grip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("grip")
            .w(theme::PAD)
            .flex_none()
            .h_full()
            .flex()
            .justify_center()
            .cursor_col_resize()
            .tooltip(|_, cx| cx.new(|_| widgets::Tip("Drag to resize, double click to reset".into())).into())
            .group("grip")
            .child(
                div()
                    .w(px(2.))
                    .h_full()
                    .when(self.resizing, |d| d.bg(theme::frost()))
                    .group_hover("grip", |s| s.bg(theme::frost())),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if ev.click_count == 2 {
                        this.sidebar_w = theme::SIDEBAR_W;
                        this.persisted.sidebar_w = None;
                        this.persisted.save();
                    } else {
                        this.resizing = true;
                    }
                    cx.notify();
                }),
            )
    }

    /// The panel that lies over the screen, if one is open.
    pub fn render_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = if self.shortcuts_open {
            self.render_shortcuts(cx)
        } else if self.info_open {
            self.render_info(cx)
        } else if self.view_open {
            self.render_view_list(cx)
        } else if self.repo_menu_open {
            self.render_repo_menu(cx)
        } else if self.input == Input::Command {
            self.render_command(cx)
        } else {
            self.render_picker(cx)?
        };
        Some(
            div()
                .id("backdrop")
                // Modal: swallow mouse and wheel so the view behind never scrolls or reacts.
                .occlude()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom(theme::FOOT_H)
                .bg(gpui::hsla(0., 0., 0., 0.45))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.close_overlays();
                    cx.notify();
                }))
                .child(panel)
                .into_any_element(),
        )
    }
}

/// Folder in a quiet colour, then the name. When it does not fit the folder gives way.
pub fn path_text(path: &str) -> Div {
    let (dir, name) = match path.rfind(['/', '\\']) {
        Some(i) => (path[..=i].to_string(), &path[i + 1..]),
        None => (String::new(), path),
    };
    div()
        .flex()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .when(!dir.is_empty(), |d| {
            let mut folder = el().text_color(theme::mute()).child(one(dir));
            folder.style().flex_shrink = Some(1000.);
            d.child(folder)
        })
        .child(el().font_weight(FontWeight::MEDIUM).text_color(theme::bone()).child(one(name.to_string())))
}

/// Text being typed, with its caret, or a hint while it is empty.
pub fn typed(text: &str, hint: &'static str, typing: bool) -> Div {
    let d = div().flex_1().min_w_0().flex().items_center().overflow_hidden().whitespace_nowrap();
    if text.is_empty() {
        return d.when(typing, |d| d.child(caret().mr(px(-2.)))).child(el().text_color(theme::mute()).child(one(hint)));
    }
    d.child(div().flex_none().text_color(theme::bone()).child(SharedString::from(text.to_string())))
        .when(typing, |d| d.child(caret()))
}

/// A panel in the middle of the screen, for reading (keys, what counts as a change).
pub fn center_panel(id: &'static str, title: &'static str, width: f32) -> Stateful<Div> {
    boxed(true)
        .id(id)
        .w(px(width))
        .max_w(gpui::relative(0.96))
        .shadow_lg()
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(widgets::on_top().text_color(theme::frost()).child(title))
}

/// Minimise / maximise / close, for Linux windows without server-side decorations.
fn window_controls(window: &Window) -> impl IntoElement {
    let button = |id: &'static str, glyph: &'static str| {
        keep_click(
            widgets::outlined(div().id(id), false)
                .w(px(34.))
                .h(px(26.))
                .flex()
                .items_center()
                .justify_center()
                .child(glyph),
        )
    };
    div()
        .flex()
        .flex_none()
        .child(button("win-min", "–").on_click(|_, window, _| window.minimize_window()))
        .child(
            button("win-max", if window.is_maximized() { "❐" } else { "□" })
                .on_click(|_, window, _| window.zoom_window()),
        )
        .child(button("win-close", "✕").on_click(|_, window, _| window.remove_window()))
}
