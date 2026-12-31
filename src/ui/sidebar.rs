//! The two boxes on the left: files and commits.

use super::app::{CommitRow, Group, Input, Kerf, ListRow, Pane};
use super::frame::{path_text, typed};
use super::one_line::one;
use super::scrollbar::Bar;
use super::view_list::Part;
use super::widgets::{self, age, boxed, ch, count_columns, el, link, on_bottom, on_top, on_top_right, plural};
use crate::theme;
use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Div, FontWeight, MouseButton, SharedString, Stateful,
};

impl Kerf {
    pub fn render_sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.side_px))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(self.render_files(cx))
            .child(self.render_commits(cx))
    }

    /// `[1] files −`: the number key goes to the box, the sign folds it.
    fn box_title(&self, pane: Pane, label: String, open: bool, cx: &mut Context<Self>) -> Div {
        let (n, name) = if pane == Pane::Files { ("1", "files") } else { ("2", "commits") };
        let tip = if open { format!("Fold {name}  {n}") } else { format!("Open {name}  {n}") };
        on_top()
            .text_color(if self.pane == pane && open { theme::frost() } else { theme::body() })
            .child(
                link(SharedString::from(format!("box-{name}")), label, format!("Arrow keys move here  {n}"))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_pane(pane, cx))),
            )
            .child(
                link(SharedString::from(format!("fold-{name}")), if open { "−" } else { "+" }, tip)
                    .px(px(6.))
                    .text_color(theme::mute())
                    .on_click(cx.listener(move |this, _, _, cx| this.fold_box(pane, cx))),
            )
    }

    fn render_files(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let open = !self.persisted.hide.files;
        let of_commit = self.view_commit.as_ref().map(|v| v.info.short());
        let label = match &of_commit {
            Some(sha) => format!("[1] files of {sha}"),
            None => "[1] files".into(),
        };
        let title = self.box_title(Pane::Files, label, open, cx);
        let (done, all) = self.progress();
        let foot: AnyElement = match &self.view_commit {
            Some(v) => v.changes.as_ref().map(|c| plural(c.len(), "file")).unwrap_or_default().into_any_element(),
            // Nothing is known yet: say nothing, not "0 files".
            None if self.range_data().is_none() => div().into_any_element(),
            None if all == 0 => {
                plural(self.range_data().map(|d| d.changes.len()).unwrap_or(0), "file").into_any_element()
            }
            None => div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(widgets::progress(done, all, 12.))
                .child(format!("{done}/{all} reviewed"))
                .into_any_element(),
        };
        if !open {
            return folded(title, foot);
        }
        let known = match &self.view_commit {
            Some(v) => v.changes.is_some(),
            None => self.range_data().is_some(),
        };
        let typing = self.input == Input::Filter;
        let filtering = typing || !self.filter.is_empty();
        let hidden = if self.persisted.hide.reviewed && of_commit.is_none() { done } else { 0 };
        let selected = self.pane == Pane::Files;
        let mut b = boxed(selected).flex_1().min_h_0();
        b.style().flex_grow = Some(1.7);
        b.when(filtering, |d| {
            let shown = self.rows.iter().filter(|r| matches!(r, ListRow::File { .. })).count();
            let total = self.view_changes().map(|(_, c)| c.len()).unwrap_or(0);
            d.child(
                div()
                    .id("filter")
                    .flex_none()
                    .mt(px(12.))
                    .h(px(26.))
                    .px(theme::PAD)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.input = Input::Filter;
                        cx.notify();
                    }))
                    .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("f"))
                    .child(typed(&self.filter, "part of a path", typing))
                    .child(div().flex_none().text_color(theme::mute()).child(format!("{shown} of {total}")))
                    .child(link("filter-clear", "clear", "Show every file again  Esc").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.filter.clear();
                            this.input = Input::None;
                            this.input_changed_filter(cx);
                        },
                    ))),
            )
        })
        .child(self.list_area(Bar::Files, cx))
        .child(title)
        .when(!filtering, |d| {
            d.child(
                on_top_right()
                    .text_color(theme::body())
                    .when(hidden > 0, |d| {
                        d.child(
                            link("hidden", format!("{hidden} hidden"), "Show reviewed files again  H")
                                .text_color(theme::mute())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_part(Part::Reviewed, cx))),
                        )
                    })
                    .child(link("to-filter", "f filter", "Show only files with this in their path  f").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.pane = Pane::Files;
                            this.input = Input::Filter;
                            cx.notify();
                        }),
                    )),
            )
        })
        .when(known, |d| d.child(on_bottom().child(foot)))
        .into_any_element()
    }

    pub fn input_changed_filter(&mut self, cx: &mut Context<Self>) {
        self.rebuild_rows();
        if let Some(p) = self.current_target().map(|t| t.change.path.clone()) {
            self.open_path(&p, cx);
        }
        cx.notify();
    }

    fn render_commits(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let open = !self.persisted.hide.commits;
        let title = self.box_title(Pane::Commits, "[2] commits".into(), open, cx);
        let (ahead, behind) = self.range_data().map(|d| (d.cmp.ahead.len(), d.cmp.behind.len())).unwrap_or_default();
        let count = div().text_color(theme::mute()).child(if self.range_data().is_none() {
            String::new()
        } else if behind > 0 {
            format!("{ahead} ahead, {behind} behind")
        } else {
            format!("{ahead} ahead")
        });
        if !open {
            return folded(title, count.into_any_element());
        }
        let order = if self.persisted.newest_first { "newest first" } else { "oldest first" };
        boxed(self.pane == Pane::Commits)
            .flex_1()
            .min_h_0()
            // Below the title, so the title covers the frame.
            .children(self.render_work_row(cx))
            .child(self.list_area(Bar::Commits, cx))
            .child(title)
            .child(
                on_bottom()
                    .child(
                        link("order", order, "Change the order  o")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_order(cx))),
                    )
                    .when(self.range_data().is_some(), |d| d.child(count)),
            )
            .into_any_element()
    }

    /// A list of whole rows. Its scroll bar runs in the space right of the text.
    fn list_area(&mut self, bar: Bar, cx: &mut Context<Self>) -> impl IntoElement {
        let files = bar == Bar::Files;
        let (id, n, scroll, area) = if files {
            ("files", self.rows.len(), self.list_scroll.clone(), self.files_area.clone())
        } else {
            ("commits", self.commit_rows.len(), self.commit_scroll.clone(), self.commits_area.clone())
        };
        let height = widgets::whole_rows(area.get(), theme::ROW_LIST);
        let list = uniform_list(
            id,
            n,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| if files { this.render_file_row(ix, cx) } else { this.render_commit_row(ix, cx) })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(scroll)
        .w_full();
        div()
            .flex_1()
            .min_h_0()
            .mt(px(if files && (self.input == Input::Filter || !self.filter.is_empty()) { 2. } else { 10. }))
            .mb(px(12.))
            .relative()
            .child(widgets::measure(&area))
            .child(match height {
                Some(h) => list.h(h),
                None => list.h_full(),
            })
            .child(div().absolute().top_0().bottom_0().right_0().child(self.render_scrollbar(bar, cx)))
    }

    fn row_base(&self, id: &'static str, ix: usize, selected: bool, pane: Pane) -> Stateful<Div> {
        let filled = selected && self.pane == pane;
        div()
            .id((id, ix))
            .h(theme::ROW_LIST)
            .w_full()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(theme::PAD)
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(if filled { theme::on() } else { theme::body() })
            .when(filled, |d| d.bg(theme::frost()))
            .when(selected && !filled, |d| d.bg(theme::slate()))
            .when(!selected, |d| d.hover(|s| s.bg(theme::ash())))
    }

    fn render_file_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix) else { return div().into_any_element() };
        let selected = self.selected == Some(ix);
        let on = selected && self.pane == Pane::Files;
        let color = |c: gpui::Hsla| if on { theme::on() } else { c };
        let base = self.row_base("row", ix, selected, Pane::Files);
        // `[x] ` column: names of files and folders start at the same place.
        let marks = !self.commit_open();
        let mark_w = ch(3.);
        let step = |depth: usize| px(depth as f32 * f32::from(ch(2.)));
        let click = cx.listener(move |this: &mut Self, ev: &gpui::ClickEvent, _, cx| {
            // Double click keeps the file in its own tab.
            this.pin_next = ev.click_count() >= 2;
            if this.pin_next && this.selected == Some(ix) {
                this.pin_active(cx);
            }
            this.click_row(ix, cx);
            this.pin_next = false;
        });
        match row {
            ListRow::Notice(n) => div()
                .h(theme::ROW_LIST)
                .px(theme::PAD)
                .flex()
                .items_center()
                .text_color(theme::mute())
                .child(el().child(one(n.clone())))
                .into_any_element(),
            ListRow::Quiet { count, open } => base
                .on_click(click)
                .tooltip(|_, cx| {
                    cx.new(|_| widgets::Tip("Lock files and build output. They do not count as files to review".into()))
                        .into()
                })
                .child(div().w(mark_w).flex_none().text_color(color(theme::frost())).child(if *open {
                    "▾"
                } else {
                    "▸"
                }))
                .child(el().flex_1().text_color(color(theme::mute())).child(one("generated, not counted")))
                .child(div().flex_none().text_color(color(theme::mute())).child(count.to_string()))
                .into_any_element(),
            ListRow::Aside(i) => {
                let Some(a) = self.work().and_then(|w| w.asides.get(*i)) else { return base.into_any_element() };
                let note = super::work::aside_note(a);
                let opens = a.why == crate::git::work::Why::Many;
                let tip =
                    format!("{}: {note}. Not counted{}", a.path, if opens { ". Click to list its files" } else { "" });
                base.on_click(click)
                    .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
                    .child(div().w(mark_w).flex_none().text_color(color(theme::frost())).child(if opens {
                        "▸"
                    } else {
                        ""
                    }))
                    .child(el().flex_1().child(one(a.path.clone())))
                    .child(div().flex_none().text_color(color(theme::mute())).child(note))
                    .into_any_element()
            }
            ListRow::Dir { name, depth, collapsed, files, .. } => base
                .on_click(click)
                // A folder has no `[ ]`: its arrow stands there, so only nesting indents the name.
                .child(
                    div()
                        .when(marks, |d| d.w(mark_w))
                        .flex_none()
                        .text_color(color(theme::frost()))
                        .child(if *collapsed { "▸" } else { "▾" }),
                )
                .child(el().flex_1().pl(step(*depth)).child(one(format!("{name}/"))))
                .child(div().flex_none().text_color(color(theme::mute())).child(files.to_string()))
                .into_any_element(),
            ListRow::File { change, depth } => {
                let Some((_, changes)) = self.view_changes() else { return base.into_any_element() };
                let Some(c) = changes.get(*change) else { return base.into_any_element() };
                let in_tree = self.tree && self.filter.is_empty() && !c.is_generated();
                let read = marks && self.is_read(&c.path);
                let stale = marks && !read && self.read.contains_key(&c.path);
                let mut tip = format!("{}, {}", c.path, widgets::status_word(c.status));
                if let Some(old) = &c.old_path {
                    tip.push_str(&format!(" from {old}"));
                }
                if stale {
                    tip.push_str(", changed since you read it");
                }
                let path = c.path.clone();
                let name = if in_tree { c.path.rsplit('/').next().unwrap_or(&c.path) } else { &c.path };
                let text = if on || read {
                    el().text_color(color(theme::mute()))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(one(name.to_string()))
                } else {
                    path_text(name)
                };
                base.on_click(click)
                    .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
                    .when(marks && !c.is_generated(), |d| {
                        let (sign, c) = match (read, stale) {
                            (true, _) => ("[x]", theme::add_fg()),
                            (_, true) => ("[!]", theme::mod_fg()),
                            _ => ("[ ]", theme::mute()),
                        };
                        d.child(
                            widgets::outlined(div().id(("mark", ix)), on)
                                .w(mark_w)
                                .flex_none()
                                .text_color(color(c))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_read(Some(path.clone()), false, cx);
                                }))
                                .child(sign),
                        )
                    })
                    .when(marks && c.is_generated(), |d| d.child(div().w(mark_w).flex_none()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .pl(step(*depth))
                            .flex()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(widgets::status_color(c.status)))
                                    .child(c.status.glyph()),
                            )
                            .child(text),
                    )
                    .child(count_columns(c.additions, c.deletions, c.binary, on))
                    .into_any_element()
            }
        }
    }

    pub fn commit_open(&self) -> bool {
        self.view_commit.is_some()
    }

    fn render_commit_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let note = |text: String| {
            div()
                .h(theme::ROW_LIST)
                .px(theme::PAD)
                .flex()
                .items_center()
                .text_color(theme::mute())
                .child(el().child(one(text)))
                .into_any_element()
        };
        let Some(CommitRow::Commit { group, idx }) = self.commit_rows.get(ix).copied() else {
            return note(match self.commit_rows.get(ix) {
                Some(CommitRow::OnlyInBase) => "only in [b], the old side".into(),
                _ => "No commits ahead".into(),
            });
        };
        let Some(c) = self.commit(group, idx) else { return note(String::new()) };
        let open = self.view_commit.as_ref().is_some_and(|v| v.info.oid == c.oid);
        let selected = open || (self.pane == Pane::Commits && self.commit_sel == Some(ix));
        let on = selected && self.pane == Pane::Commits;
        let color = |c: gpui::Hsla| if on { theme::on() } else { c };
        let read = self.commit_read(c.oid);
        let tip = format!("{}  {}, {}", c.summary, c.author, age(c.time));
        self.row_base("commit", ix, selected, Pane::Commits)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.pane = Pane::Commits;
                this.select_commit_row(ix, cx);
            }))
            .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
            .child(
                div()
                    .w(ch(3.))
                    .flex_none()
                    .text_color(color(if read { theme::add_fg() } else { theme::mute() }))
                    .child(if read { "[x]" } else { "[ ]" }),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(color(if group == Group::Ahead { theme::mod_fg() } else { theme::mute() }))
                    .child(c.short()),
            )
            .child(
                el().flex_1()
                    .text_color(color(if read { theme::mute() } else { theme::bone() }))
                    .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                    .child(one(c.summary.clone())),
            )
            .when(c.is_merge(), |d| d.child(div().flex_none().text_color(color(theme::mute())).child("merge")))
            .child(div().w(ch(4.)).flex_none().flex().justify_end().text_color(color(theme::mute())).child(age(c.time)))
            .into_any_element()
    }
}

/// A folded box is only its title and its summary on one line.
fn folded(title: Div, foot: AnyElement) -> AnyElement {
    div()
        .relative()
        .flex_none()
        .h(px(2.))
        .mb(px(8.))
        // First child, so the title covers it (see `boxed`).
        .child(div().absolute().top_0().left_0().right_0().h(px(1.)).bg(theme::line()))
        .child(title)
        .child(on_top_right().text_size(theme::TEXT_CONTROL).child(foot))
        .into_any_element()
}
