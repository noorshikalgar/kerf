//! Two files or two texts: their own top row and tabs, and how the start page lists them.
//! The texts themselves are in `scratch.rs`.

use super::app::{Kerf, Scratch, Target, Which};
use super::frame::keep_click;
use super::icons::icon;
use super::one_line::one;
use super::scratch::tilde;
use super::widgets::{self, counts, el, link, plural};
use super::*;
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, MouseButton, Stateful, Window};
use std::path::Path;

const TYPED: &str = "typed text";

/// Name of the folder a file is in, `prod/`.
pub fn folder(path: &Path) -> String {
    path.parent().and_then(Path::file_name).map(|n| format!("{}/", n.to_string_lossy())).unwrap_or_default()
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string())
}

/// Two names that tell the files apart: the folder comes along when the names are the same.
pub fn names(left: &Path, right: &Path) -> (String, String) {
    let (l, r) = (file_name(left), file_name(right));
    if l == r {
        (format!("{}{l}", folder(left)), format!("{}{r}", folder(right)))
    } else {
        (l, r)
    }
}

impl Kerf {
    /// Two files or texts are on screen, not covered by the start page.
    pub fn in_compare(&self) -> bool {
        self.active_scratch_id().is_some() && !self.start_visible()
    }

    /// What stands on each side; `None` while it is empty.
    pub fn compare_names(&self, id: u64) -> [Option<String>; 2] {
        let Some(p) = self.editors.get(&id) else { return [None, None] };
        if let [Some(l), Some(r)] = &p.sources {
            let (l, r) = names(&l.path, &r.path);
            return [Some(l), Some(r)];
        }
        [0, 1].map(|i| match &p.sources[i] {
            Some(s) => Some(file_name(&s.path)),
            None => (!p.facts.empty[i]).then(|| TYPED.to_string()),
        })
    }

    pub fn compare_title(&self, id: u64) -> String {
        match self.compare_names(id) {
            [None, None] => "new compare".into(),
            [Some(l), Some(r)] if l == TYPED && r == TYPED => "two texts".into(),
            [l, r] => format!("{} → {}", l.unwrap_or("…".into()), r.unwrap_or("…".into())),
        }
    }

    /// Both files, when both sides came from one.
    pub fn compare_files(&self, id: u64) -> Option<(PathBuf, PathBuf)> {
        match &self.editors.get(&id)?.sources {
            [Some(l), Some(r)] => Some((l.path.clone(), r.path.clone())),
            _ => None,
        }
    }

    /// The open compare of these two files.
    pub fn compare_of(&self, left: &Path, right: &Path) -> Option<u64> {
        let is = |id: &u64| self.compare_files(*id).is_some_and(|(l, r)| l == left && r == right);
        self.editors.keys().copied().find(is)
    }

    /// Brings a compare on screen, in its tab or in a new one.
    pub fn show_compare(&mut self, id: u64, cx: &mut Context<Self>) {
        self.open_target(Target::scratch(Scratch { id, left: None, right: None }), true, cx);
        self.refresh_scratch_title(id);
    }

    /// Its tab is closed. A text that is nowhere else stays on the start page.
    pub fn compare_closed(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(p) = self.editors.get(&id) else { return };
        let empty = p.facts.empty == [true, true];
        let on_disk = self.compare_files(id).is_some() && p.facts.edited == [false, false];
        if empty || on_disk {
            self.editors.remove(&id);
        } else {
            self.flash("The text stays on the start page until you close Kerf", cx);
        }
    }

    /// Takes a text off the start page; `u` brings it back.
    pub fn drop_text(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(i) = self.tabs.iter().position(|t| t.target.scratch.as_ref().is_some_and(|s| s.id == id)) {
            self.tabs.remove(i);
            // The start page is in front: nothing else has to come on screen.
            self.active_tab = match self.active_tab {
                Some(a) if a == i => None,
                Some(a) if a > i => Some(a - 1),
                a => a,
            };
        }
        if let Some(p) = self.editors.remove(&id) {
            self.dropped = Some((id, p));
            self.flash_undo("The text is off the list".into(), cx);
        }
    }

    pub fn restore_text(&mut self, cx: &mut Context<Self>) {
        if let Some((id, p)) = self.dropped.take() {
            self.editors.insert(id, p);
            self.note_compare(id);
            self.flash("The text is back", cx);
        }
    }

    // ───────────────────────────── top row ─────────────────────────────

    /// `compare │ [b] .env ──▸ [c] .env.example ⇄ … 3 changes +3 −3 │ back to kerf`
    pub fn compare_row(
        &self,
        bar: Stateful<gpui::Div>,
        id: u64,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let width = super::frame::top_width(window);
        let [left, right] = self.compare_names(id);
        let pair = self.editors.get(&id);
        let side = |which: Which, name: Option<String>, cx: &mut Context<Self>| {
            let (key, dom, i, what) = match which {
                Which::Base => ("[b]", "old-file", 0, "Open another file as the old side"),
                Which::Compare => ("[c]", "new-file", 1, "Open another file as the new side"),
            };
            let path = pair.and_then(|p| p.sources[i].as_ref()).map(|s| tilde(&s.path.display().to_string()));
            let tip = match path {
                Some(p) => format!("{what}  {}. Now: {p}", &key[1..2]),
                None => format!("{what}  {}", &key[1..2]),
            };
            super::frame::side_button(dom, key, name.unwrap_or_else(|| "choose a file…".into()), tip, None)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_side(which, cx)))
        };
        let result: AnyElement = match pair {
            // The page below says it in full.
            Some(p) if p.any_not_text() => div().flex_none().child("not text").into_any_element(),
            Some(p) if p.facts.empty == [true, true] => div().into_any_element(),
            Some(p) if p.facts.empty[0] || p.facts.empty[1] => {
                let which = if p.facts.empty[0] { "the old side is empty" } else { "the new side is empty" };
                div().flex_none().child(which).into_any_element()
            }
            Some(p) => match &p.aligned {
                Some(a) if a.identical() => {
                    let color = if p.facts.same == "no difference" { theme::bone() } else { theme::mod_fg() };
                    div().flex_none().text_color(color).child(p.facts.same).into_any_element()
                }
                Some(a) => {
                    let n = p.facts.changes.len();
                    let text = match p.at {
                        Some(i) => format!("change {} of {n}", i + 1),
                        None => plural(n, "change"),
                    };
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(12.))
                        .child(div().text_color(theme::bone()).child(text))
                        .child(counts(Some(a.additions as u64), Some(a.deletions as u64)))
                        .into_any_element()
                }
                None => widgets::spinner().into_any_element(),
            },
            None => div().into_any_element(),
        };
        let line = || div().flex_none().w(px(1.)).h(px(20.)).bg(theme::line());
        let (base, compare) = (side(Which::Base, left, cx), side(Which::Compare, right, cx));
        bar.child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .child(icon("file-diff", theme::frost()))
                .when(width >= 1000., |d| {
                    d.child(div().font_weight(FontWeight::BOLD).text_color(theme::bone()).child("compare"))
                }),
        )
        .child(line())
        .child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(px(4.))
                .child(base)
                .child(super::frame::arrow())
                .child(compare)
                .child(super::frame::swap_button().on_click(cx.listener(|this, _, _, cx| this.swap_scratch(cx)))),
        )
        .child(div().flex_1())
        .child(result)
        .when(self.repo_path.is_some(), |d| {
            let name = self.repo_name.clone();
            let tip = format!("Back to the review of {name}  Esc");
            d.child(line()).child(keep_click(
                widgets::outlined(div().id("back"), false)
                    .flex_none()
                    .h(px(28.))
                    .px(px(6.))
                    .mx(px(-6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_review(cx)))
                    .child(icon("folder-git-2", theme::frost()))
                    .when(width >= 1200., |d| d.child("back to"))
                    .child(
                        el().max_w(px(160.)).font_weight(FontWeight::BOLD).text_color(theme::bone()).child(one(name)),
                    ),
            ))
        })
    }

    // ───────────────────────────── tabs ─────────────────────────────

    /// `[x] only changes e  [x] wrap z`, at the end of the tabs.
    fn compare_switches(&self, cx: &mut Context<Self>) -> gpui::Div {
        let switch = |id: &'static str, on: bool, label: &'static str, key: &'static str, tip: &'static str| {
            widgets::outlined(div().id(id), false)
                .h(px(24.))
                .px(px(6.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(7.))
                .whitespace_nowrap()
                .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.into())).into())
                .child(div().text_color(if on { theme::frost() } else { theme::mute() }).child(if on {
                    "[x]"
                } else {
                    "[ ]"
                }))
                .child(label)
                .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child(key))
        };
        let (fold, wrap) = (!self.persisted.compare_all, !self.persisted.compare_long);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .pl(theme::PAD)
            .child(
                switch("only-changes", fold, "only changes", "e", "Fold lines that are the same, or show them all  e")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_compare_lines(cx))),
            )
            .child(
                switch("wrap-lines", wrap, "wrap", "z", "Long lines go on in the next row  z")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_compare_wrap(cx))),
            )
    }

    pub fn compare_tabs(&self, shown: u64, cx: &mut Context<Self>) -> gpui::Div {
        // Only where they change something: with a text on both sides.
        let both = self.editors.get(&shown).is_some_and(|p| p.both());
        div()
            .h(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme::line())
            .child(self.compare_tab_list(cx))
            .when(both, |d| d.child(self.compare_switches(cx)))
    }

    fn compare_tab_list(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let tabs: Vec<(usize, u64)> =
            self.tabs.iter().enumerate().filter_map(|(i, t)| Some((i, t.target.scratch.as_ref()?.id))).collect();
        div()
            .id("compare-tabs")
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .children(tabs.into_iter().map(|(i, id)| {
                let on = self.active_tab == Some(i);
                let title = self.compare_title(id);
                let typed = title == "two texts";
                let snippet = self.editors.get(&id).map(|p| p.facts.snippet.clone()).filter(|s| typed && !s.is_empty());
                let tip = match self.compare_files(id) {
                    Some((l, r)) => {
                        format!("{} → {}", tilde(&l.display().to_string()), tilde(&r.display().to_string()))
                    }
                    None => title.clone(),
                };
                div()
                    .id(("compare-tab", i))
                    .group("tab")
                    .h_full()
                    .max_w(px(320.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .pl(theme::PAD)
                    .pr(px(4.))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(if on { theme::bone() } else { theme::body() })
                    .when(on, |d| d.bg(theme::slate()).font_weight(FontWeight::MEDIUM))
                    .when(!on, |d| d.hover(|s| s.bg(theme::ash())))
                    .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
                    .on_click(cx.listener(move |this, _, _, cx| this.activate_tab(i, cx)))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.close_tab(i, cx)))
                    .child(el().child(one(title)))
                    .children(snippet.map(|s| el().max_w(px(140.)).text_color(theme::mute()).child(one(s))))
                    .child(
                        link(("compare-close", i), "✕", "Close  ⌘W")
                            .mx_0()
                            .px(px(6.))
                            .text_color(theme::mute())
                            .when(!on, |d| d.invisible().group_hover("tab", |s| s.visible()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, cx);
                            })),
                    )
            }))
            .child(
                link("compare-new", "+", "Another compare  t")
                    .mx_0()
                    .ml(px(4.))
                    .px(px(10.))
                    .h(px(26.))
                    .text_color(theme::bone())
                    .on_click(cx.listener(|this, _, _, cx| this.new_scratch(cx))),
            )
    }
}
