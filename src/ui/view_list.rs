//! View list (`,`): one switch for every part of the screen that can be hidden, how the code
//! is shown, and the colours. The letters beside the switches also work while it is open.

use super::app::{Input, Kerf, Pane};
use super::widgets::{ch, link, on_bottom, section};
use crate::diff::Layout;
use crate::theme::{self, palette_of, ThemeId};
use gpui::{div, prelude::*, px, rgb, AnyElement, Context, FontWeight, Hsla, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Focus,
    Side,
    Files,
    Commits,
    Reviewed,
    Message,
    Map,
    Numbers,
    Keys,
    Split,
    Wrap,
    Whitespace,
    Tree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Part(Part, &'static str, &'static str),
    Theme(ThemeId),
}

const PARTS: [Item; 9] = [
    Item::Part(Part::Focus, "focus, only the code", "F"),
    Item::Part(Part::Side, "side panel", "\\"),
    Item::Part(Part::Files, "files box", "1"),
    Item::Part(Part::Commits, "commits box", "2"),
    Item::Part(Part::Reviewed, "reviewed files", "H"),
    Item::Part(Part::Message, "full commit message", "i"),
    Item::Part(Part::Map, "map of changes", ""),
    Item::Part(Part::Numbers, "line numbers", ""),
    Item::Part(Part::Keys, "keys at the bottom", ""),
];

const CODE: [Item; 4] = [
    Item::Part(Part::Split, "old and new side by side", "s"),
    Item::Part(Part::Wrap, "wrap long lines", "z"),
    Item::Part(Part::Whitespace, "hide white space changes", "w"),
    Item::Part(Part::Tree, "files in folders", "."),
];

fn items() -> Vec<Item> {
    PARTS.into_iter().chain(CODE).chain(ThemeId::ALL.into_iter().map(Item::Theme)).collect()
}

/// Place of an item among the lines of the list, headings included.
pub fn child_of(item: usize) -> usize {
    item + 1 + usize::from(item >= PARTS.len()) + usize::from(item >= PARTS.len() + CODE.len())
}

pub fn len() -> usize {
    items().len()
}

impl Kerf {
    pub fn part_on(&self, part: Part) -> bool {
        let h = &self.persisted.hide;
        match part {
            Part::Focus => self.focus_mode,
            Part::Side => !h.side,
            Part::Files => !h.files,
            Part::Commits => !h.commits,
            Part::Reviewed => !h.reviewed,
            Part::Message => self.persisted.full_msg,
            Part::Map => !h.map,
            Part::Numbers => !h.numbers,
            Part::Keys => !h.keys,
            Part::Split => self.layout == Layout::Split,
            Part::Wrap if self.in_compare() => !self.persisted.compare_long,
            Part::Wrap => self.wrap,
            Part::Whitespace => self.ignore_ws,
            Part::Tree => self.tree,
        }
    }

    pub fn toggle_part(&mut self, part: Part, cx: &mut Context<Self>) {
        let h = &mut self.persisted.hide;
        match part {
            Part::Focus => {
                if !self.focus_mode && (self.start_visible() || self.active_scratch().is_some()) {
                    return self.flash("Focus works on the changes of a repository", cx);
                }
                self.focus_mode = !self.focus_mode;
                return cx.notify();
            }
            Part::Side => {
                h.side = !h.side;
                // Showing a panel with nothing in it helps nobody.
                if !h.side && h.files && h.commits {
                    (h.files, h.commits) = (false, false);
                }
                if h.side && self.pane != Pane::Diff {
                    self.pane = Pane::Diff;
                }
            }
            Part::Files => return self.fold_box(Pane::Files, cx),
            Part::Commits => return self.fold_box(Pane::Commits, cx),
            Part::Reviewed => {
                h.reviewed = !h.reviewed;
                let msg = if h.reviewed { "Reviewed files are hidden" } else { "Reviewed files are shown" };
                self.rebuild_rows();
                if !self.view_open {
                    self.flash(msg, cx);
                }
            }
            Part::Message => {
                self.persisted.full_msg = !self.persisted.full_msg;
                if self.view_commit.is_none() && !self.view_open {
                    self.flash("Commit messages now open in full, or folded. Choose a commit to see it", cx);
                }
            }
            Part::Map => h.map = !h.map,
            Part::Numbers => h.numbers = !h.numbers,
            Part::Keys => {
                h.keys = !h.keys;
                if h.keys && !self.view_open {
                    self.flash("Keys hidden. Press , to show them again", cx);
                }
            }
            Part::Split => {
                let next = if self.layout == Layout::Split { Layout::Unified } else { Layout::Split };
                self.set_layout(next, cx);
            }
            Part::Wrap if self.in_compare() => self.toggle_compare_wrap(cx),
            Part::Wrap => self.toggle_wrap(cx),
            Part::Whitespace => self.toggle_ws(cx),
            Part::Tree => {
                self.tree = !self.tree;
                self.persisted.tree = self.tree;
                self.rebuild_rows();
                if let Some(p) = self.current_target().map(|t| t.change.path.clone()) {
                    self.open_path(&p, cx);
                }
            }
        }
        self.persisted.save();
        cx.notify();
    }

    pub fn set_theme(&mut self, id: ThemeId, cx: &mut Context<Self>) {
        theme::set_current(id);
        self.persisted.theme = Some(id.key().to_string());
        self.persisted.save();
        cx.refresh_windows();
        cx.notify();
    }

    pub fn open_view_list(&mut self, cx: &mut Context<Self>) {
        self.close_overlays();
        self.view_open = true;
        self.view_sel = 0;
        self.sheet_scroll = Default::default();
        self.input = Input::View;
        cx.notify();
    }

    /// A letter typed while the list is open.
    pub fn view_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if key == "," {
            return self.close_input(cx);
        }
        if key == " " {
            return self.view_pick(self.view_sel, window, cx);
        }
        let at = items().iter().position(|i| matches!(i, Item::Part(_, _, k) if *k == key));
        if let Some(i) = at {
            self.view_sel = i;
            self.sheet_scroll.scroll_to_item(child_of(i));
            self.view_pick(i, window, cx);
        }
    }

    pub fn view_pick(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) {
        match items().get(ix) {
            Some(Item::Part(p, _, _)) => {
                self.toggle_part(*p, cx);
                // Focus is about seeing only the code, so the list goes too.
                if *p == Part::Focus && self.focus_mode {
                    self.close_overlays();
                }
            }
            Some(Item::Theme(id)) => self.set_theme(*id, cx),
            None => {}
        }
        cx.notify();
    }

    pub fn render_view_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = |ix: usize, item: Item, cx: &mut Context<Self>| {
            let here = ix == self.view_sel;
            let (on, label, key) = match item {
                Item::Part(p, label, key) => (self.part_on(p), label, key),
                Item::Theme(id) => (theme::current() == id, id.name(), ""),
            };
            let one_of = matches!(item, Item::Theme(_));
            let sign = match (on, one_of) {
                (true, false) => "[x]",
                (false, false) => "[ ]",
                (true, true) => "(•)",
                (false, true) => "( )",
            };
            div()
                .id(("view", ix))
                .h(theme::ROW_LIST)
                .flex_none()
                .px(theme::PAD)
                .flex()
                .items_center()
                .gap(px(12.))
                .cursor_pointer()
                .text_color(theme::bone())
                .when(here, |d| d.bg(theme::slate()))
                .when(!here, |d| d.hover(|s| s.bg(theme::ash())))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.view_sel = ix;
                    this.view_pick(ix, window, cx);
                }))
                .child(
                    div().w(ch(3.)).flex_none().text_color(if on { theme::frost() } else { theme::mute() }).child(sign),
                )
                .child(div().flex_1().child(label))
                .when_some(
                    match item {
                        Item::Theme(id) => Some(palette_of(id)),
                        _ => None,
                    },
                    |d, p| {
                        let chip = |hex: u32| {
                            div().w(px(12.)).h(px(12.)).border_1().border_color(theme::line()).bg(Hsla::from(rgb(hex)))
                        };
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .gap(px(3.))
                                .children([p.void, p.bone, p.frost, p.add_fg, p.del_fg].map(chip)),
                        )
                    },
                )
                .child(
                    div()
                        .w(ch(2.))
                        .flex()
                        .justify_end()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::frost())
                        .child(key),
                )
        };
        let all = items();
        let group = |from: usize, n: usize, cx: &mut Context<Self>| -> Vec<AnyElement> {
            (from..from + n).map(|i| row(i, all[i], cx).into_any_element()).collect()
        };
        let (a, b) = (PARTS.len(), CODE.len());
        let panel = super::frame::center_panel("view-list", "view", 420.)
            .max_h_full()
            .child(
                div()
                    .id("view-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.sheet_scroll)
                    .flex()
                    .flex_col()
                    .py(px(12.))
                    .child(section("parts"))
                    .children(group(0, a, cx))
                    .child(section("code"))
                    .children(group(a, b, cx))
                    .child(section("colours"))
                    .children(group(a + b, all.len() - a - b, cx)),
            )
            .child(on_bottom().child(
                link("view-close", "Esc close", "").on_click(cx.listener(|this, _, _, cx| this.close_input(cx))),
            ));
        div()
            .absolute()
            .top(px(14.))
            .bottom(px(16.))
            .right(theme::PAD)
            .flex()
            .flex_col()
            .justify_end()
            .child(panel)
            .into_any_element()
    }
}
