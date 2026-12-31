//! The code: tabs, commit message, file name and the virtualized diff.

use super::app::{DiffState, Kerf, Loaded, Pane, RangeState, Target, Which};
use super::frame::path_text;
use super::one_line::one;
use super::scrollbar::{Bar, MAP_WIDTH, WIDTH as SCROLL_WIDTH};
use super::widgets::{self, boxed, button, bytes, counts, el, link, on_bottom, on_top, status_glyph, thousands};
use crate::diff::{self, Layout, Row, Wrapped};
use crate::git::{short_sha, ChangeStatus, DiffBody, LineKind};
use crate::highlight::Syn;
use crate::theme;
use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, Div, FontStyle, FontWeight, HighlightStyle, Hsla,
    MouseButton, SharedString, StyledText, Window,
};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Space before the sign when line numbers are hidden.
const NO_NUMBERS: f32 = 8.;

impl Kerf {
    /// Width of the rows: the window without the lists, borders, map and scroll bar.
    fn pane_width(&self, window: &Window) -> f32 {
        let mut w = f32::from(window.viewport_size().width) - SCROLL_WIDTH;
        if !self.persisted.hide.map {
            w -= MAP_WIDTH;
        }
        if !self.focused {
            // Space around the boxes and the diff's own border.
            w -= 2. * f32::from(theme::PAD) + 2.;
            if self.side_px > 0. {
                w -= self.side_px + f32::from(theme::PAD);
            }
        }
        w
    }

    /// One column of line numbers; only a little space when they are switched off.
    fn gutter_w(&self, l: &Loaded) -> f32 {
        if self.persisted.hide.numbers {
            NO_NUMBERS
        } else {
            l.gutter_digits as f32 * theme::char_w() + 18.
        }
    }

    /// Column geometry for this frame: split half widths (from the draggable divider) and the
    /// shared horizontal text offset, clamped to what the longest line needs.
    fn geometry(&mut self, l: &Loaded, window: &Window) -> Geo {
        let area = self.pane_width(window);
        let split = self.layout == Layout::Split && l.rows.rows.iter().any(|r| matches!(r, Row::Pair { .. }));
        let gutter = self.gutter_w(l);
        let sign_w = theme::char_w() * 2. + 6.;
        let halves = split.then(|| {
            let lw = ((area - 1.) * self.split_ratio).round();
            (lw, area - 1. - lw)
        });
        let visible = match halves {
            Some((lw, rw)) => lw.min(rw) - gutter - sign_w,
            None => area - gutter * 2. - sign_w,
        }
        .max(40.);
        let content = l.widest_chars as f32 * theme::char_w() + 40.;
        self.hscroll_max = if self.wrap { 0. } else { (content - visible).max(0.) };
        self.hscroll = self.hscroll.clamp(0., self.hscroll_max);
        self.hbar = (area, (visible / content.max(visible) * area).clamp(24., area));
        Geo { split: halves, hscroll: self.hscroll }
    }

    /// Soft-wrap layout for the loaded diff at the current pane width (cached per rows + width).
    fn wrapped_for(&mut self, l: &Arc<Loaded>, window: &Window) -> Option<Arc<Wrapped>> {
        if !self.wrap {
            return None;
        }
        let pane_w = self.pane_width(window);
        let gutter = self.gutter_w(l);
        let split = self.layout == Layout::Split && l.rows.rows.iter().any(|r| matches!(r, Row::Pair { .. }));
        let avail = if split {
            (pane_w - 1.) / 2. - gutter - theme::char_w() * 2. - 8.
        } else {
            pane_w - gutter * 2. - theme::char_w() * 2. - 24.
        };
        let cols = ((avail / theme::char_w()).floor() as usize).max(16);
        let key = Arc::as_ptr(&l.rows) as usize;
        if let Some((k, c, w)) = &self.wrap_cache {
            if *k == key && *c == cols {
                return Some(w.clone());
            }
        }
        let w = Arc::new(diff::wrap_rows(&l.fd, &l.rows, cols));
        self.wrap_cache = Some((key, cols, w.clone()));
        Some(w)
    }

    pub fn render_diff_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(sc) = self.active_scratch() {
            return div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(self.compare_tabs(sc.id, cx))
                .children(self.compare_note(sc.id, cx))
                .child(div().h(px(16.)).flex_none())
                .child(self.render_live(&sc, cx))
                .into_any_element();
        }
        if matches!(self.diff, DiffState::Ready(_)) {
            self.settle();
        }
        let content = self.render_content(window, cx);
        if self.focused {
            return div().flex_1().min_h_0().flex().flex_col().child(content).into_any_element();
        }
        let title = match &self.view_commit {
            Some(v) => format!("[3] commit {}", v.info.short()),
            None => "[3] diff".into(),
        };
        // Where in the file this is: only worth saying when there is more than fits.
        let more = self.bar_metrics(super::scrollbar::Bar::Diff).scrollable();
        let line = self.loaded().filter(|_| more).and_then(|l| {
            // The change n / p stand on, else the first line on screen.
            let top = match self.chg.and_then(|c| l.rows.changes.get(c)) {
                Some(row) => *row,
                None => self.to_logical(self.top_visual()),
            };
            (top..l.rows.rows.len()).find_map(|r| super::app::row_line(l, r)).and_then(|(o, n)| n.or(o))
        });
        let foot = self.loaded().filter(|l| !l.rows.rows.is_empty()).map(|_| {
            on_bottom()
                .child(self.change_label())
                .when_some(line, |d, n| d.child(div().text_color(theme::mute()).child(format!("line {n}"))))
        });
        boxed(self.pane == Pane::Diff)
            .flex_1()
            .min_w_0()
            .h_full()
            .child(div().flex_1().min_h_0().mt(px(12.)).mb(px(10.)).flex().flex_col().child(content))
            .child(
                on_top().text_color(if self.pane == Pane::Diff { theme::frost() } else { theme::body() }).child(
                    link("box-diff", title, "Arrow keys scroll the code  3")
                        .on_click(cx.listener(|this, _, _, cx| this.set_pane(Pane::Diff, cx))),
                ),
            )
            .children(foot)
            .into_any_element()
    }

    fn render_content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let mut pane = div().flex_1().min_h_0().flex().flex_col();
        if self.tabs.iter().filter(|t| t.target.scratch.is_none()).count() > 1 && !self.focused {
            pane = pane.child(self.render_tab_bar(cx));
        }
        let (target, loaded, slow, error) = match &self.diff {
            DiffState::Empty => (None, None, false, None),
            DiffState::Loading { target, prev, since } => {
                // Keep showing the previous diff (dimmed once slow): never a blank flash.
                (Some(target.clone()), prev.clone(), since.elapsed() > Duration::from_millis(150), None)
            }
            DiffState::Ready(l) => (Some(l.target.clone()), Some(l.clone()), false, None),
            DiffState::Error { target, message } => (Some(target.clone()), None, false, Some(message.clone())),
        };
        if let Some(c) =
            target.as_ref().and_then(|t| t.commit.clone()).or(self.view_commit.as_ref().map(|v| v.info.clone()))
        {
            pane = pane.child(self.render_message(&c, self.pane_width(window), window.viewport_size().height, cx));
        }
        let Some(target) = target else { return pane.child(self.render_nothing(cx)) };
        if !self.focused {
            let w = self.pane_width(window);
            pane = pane.child(self.render_file_head(&target, loaded.as_ref(), slow, w, cx));
        }
        if let Some(msg) = error {
            return pane.child(notice("This file could not be compared", &msg, theme::del_fg()));
        }
        let Some(l) = loaded else { return pane.child(div().flex_1()) };
        // Another file's diff while this one loads.
        let stale = l.target.key() != target.key();
        let wrapped = self.wrapped_for(&l, window);
        let geo = self.geometry(&l, window);
        if let Some(row) = self.pending_top_row.take() {
            let v = wrapped.as_ref().map(|w| w.starts[row.min(w.starts.len() - 1)]).unwrap_or(row);
            self.diff_scroll.scroll_to_item_strict(v, gpui::ScrollStrategy::Top);
        }
        pane.child(
            div()
                .flex_1()
                .min_h_0()
                .when(stale && slow, |d| d.opacity(0.5))
                .child(self.render_body(&l, wrapped, geo, cx)),
        )
    }

    /// Open files. Only there when more than one is open: the first is simply the diff.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        div()
            .id("tab-bar")
            .h(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(theme::line())
            .overflow_x_scroll()
            .children(self.tabs.iter().enumerate().filter(|(_, t)| t.target.scratch.is_none()).map(|(i, t)| {
                let on = self.active_tab == Some(i);
                let c = &t.target.change;
                let name = c.path.rsplit('/').next().unwrap_or(&c.path).to_string();
                let commit = t.target.commit.as_ref().map(|c| c.short());
                let mut tip = match &commit {
                    Some(sha) => format!("{} in commit {sha}", c.path),
                    None => c.path.clone(),
                };
                if !t.pinned {
                    tip.push_str(", replaced by the next file. Double click keeps it");
                }
                div()
                    .id(("tab", i))
                    .group("tab")
                    .h_full()
                    .max_w(px(260.))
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
                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() >= 2 {
                            if let Some(t) = this.tabs.get_mut(i) {
                                t.pinned = true;
                            }
                        }
                        this.activate_tab(i, cx);
                    }))
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| this.close_tab(i, cx)))
                    .child(status_glyph(c.status))
                    .child(el().when(!t.pinned, |d| d.italic()).child(one(name)))
                    .children(commit.map(|sha| div().flex_none().text_color(theme::mod_fg()).child(sha)))
                    .child(
                        link(("tab-close", i), "✕", "Close  ⌘W")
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
    }

    /// No file on screen: say why, and offer the way on.
    fn render_nothing(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = |title: String, detail: String| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .text_center()
                .gap(px(10.))
                .p(px(24.))
                .child(
                    div()
                        .text_size(theme::TEXT_TITLE)
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::bone())
                        .child(title),
                )
                .child(div().max_w(px(560.)).child(detail))
        };
        let choose = |id: &'static str, key: &str, label: &'static str, which: Which, cx: &mut Context<Self>| {
            button(id, key, label).on_click(cx.listener(move |this, _, _, cx| this.open_picker(which, cx)))
        };
        let both = |cx: &mut Context<Self>| {
            div()
                .mt(px(10.))
                .flex()
                .gap(px(12.))
                .child(choose("no-base", "⌘1", "choose base", Which::Base, cx))
                .child(choose("no-compare", "⌘2", "choose compare", Which::Compare, cx))
        };
        if let Some(v) = &self.view_commit {
            return match (&v.changes, &v.error) {
                (_, Some(e)) => page("This commit could not be read".into(), e.clone()).into_any_element(),
                (None, _) => div().flex_1().into_any_element(),
                _ => {
                    page("This commit changed no files".into(), "It only carries a message.".into()).into_any_element()
                }
            };
        }
        match &self.range {
            RangeState::Loading => div().flex_1().into_any_element(),
            RangeState::Error(e) => {
                page("These two could not be compared".into(), e.clone()).child(both(cx)).into_any_element()
            }
            RangeState::Idle if self.repo_error.is_some() => page(
                "Nothing to compare yet".into(),
                format!("{}. Press Ctrl+R after the first commit.", self.repo_error.clone().unwrap_or_default())
                    .replace("Ctrl+", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }),
            )
            .into_any_element(),
            RangeState::Idle => page("Choose two sides".into(), "A branch, a tag or a commit on each side.".into())
                .child(both(cx))
                .into_any_element(),
            RangeState::Ready(d) if self.since_commit() && d.changes.is_empty() => {
                use crate::git::work::Part;
                let left = d.cmp.work.as_ref().is_some_and(|w| !w.asides.is_empty());
                let last = self.commits.iter().find(|c| c.oid == d.cmp.compare).map(|c| c.summary.clone());
                let (title, text) = match self.part {
                    _ if left => ("Nothing to read yet", "What changed is in the list on the left.".to_string()),
                    Part::All => (
                        "Everything is committed",
                        format!(
                            "The folder is the same as the last commit, {} {}",
                            short_sha(d.cmp.compare),
                            last.unwrap_or_default()
                        ),
                    ),
                    Part::Staged => ("Nothing is staged", "Press m for everything that is not committed.".into()),
                    Part::Unstaged => ("Nothing left to stage", "Press m for everything that is not committed.".into()),
                };
                page(title.into(), text)
                    .when(!left, |d| {
                        d.child(
                            div().text_color(theme::mute()).child("When you save a file, it shows up here by itself."),
                        )
                    })
                    .when_some(self.home.clone(), |d, h| {
                        let to = format!("back to {} ─▸ {}", self.display_ref(&h.base), self.display_ref(&h.compare));
                        d.child(
                            button("work-back", "Esc", to)
                                .mt(px(10.))
                                .on_click(cx.listener(|this, _, _, cx| this.leave_work(cx))),
                        )
                    })
                    .into_any_element()
            }
            RangeState::Ready(d) if d.cmp.identical() => page(
                "Both sides are the same commit".into(),
                format!("[b] and [c] both point at {}.", short_sha(d.cmp.base)),
            )
            .child(both(cx))
            .into_any_element(),
            RangeState::Ready(d) if d.changes.is_empty() => {
                page("Nothing to read here".into(), "[c] changed no file compared with [b].".into())
                    .child(both(cx))
                    .into_any_element()
            }
            RangeState::Ready(_) => page("No file open".into(), "Choose one on the left, or go on reading.".into())
                .child(
                    button("no-file", "X", "next file to read")
                        .mt(px(10.))
                        .on_click(cx.listener(|this, _, _, cx| this.next_unread(cx))),
                )
                .into_any_element(),
        }
    }

    fn render_file_head(
        &self,
        target: &Target,
        loaded: Option<&Arc<Loaded>>,
        slow: bool,
        width: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = &target.change;
        let loaded = loaded.filter(|l| l.target.key() == target.key());
        let (add, del) = match loaded {
            Some(l) if matches!(l.fd.body, DiffBody::Text) => {
                (Some(l.fd.additions() as u64), Some(l.fd.deletions() as u64))
            }
            _ => (c.additions.map(u64::from), c.deletions.map(u64::from)),
        };
        let note = |text: String, color: Hsla| div().flex_none().text_color(color).child(text);
        let old = c.old_path.clone().filter(|_| matches!(c.status, ChangeStatus::Renamed | ChangeStatus::Copied));
        let in_range = target.commit.is_none();
        let changed = in_range && self.read_before(&c.path).is_some();
        let since = changed && self.since.contains(&c.path);
        let has_gap = loaded.is_some_and(|l| l.rows.rows.iter().any(|r| matches!(r, Row::Gap { .. })));
        div()
            .id("file-head")
            .h(theme::HEAD_H)
            .flex_none()
            .px(theme::PAD)
            .flex()
            .items_center()
            .gap(px(12.))
            .overflow_hidden()
            .bg(theme::crypt())
            .child(status_glyph(c.status))
            .child(path_text(&c.path))
            .when_some(old, |d, o| d.child(el().text_color(theme::mute()).child(one(format!("was {o}")))))
            .when(c.mode_changed(), |d| {
                d.child(note(format!("mode {:o} ─▸ {:o}", c.old_mode, c.new_mode), theme::mod_fg()))
            })
            .when(loaded.is_some_and(|l| l.fd.non_utf8), |d| d.child(note("not UTF-8".into(), theme::mod_fg())))
            .child(counts(add, del))
            .when(
                in_range
                    && self.since_commit()
                    && self.part == crate::git::work::Part::All
                    && self.work().is_some_and(|w| w.staged.contains(&c.path)),
                |d| d.child(note("staged".into(), theme::mute())),
            )
            .when(slow, |d| d.child(widgets::spinner()))
            .child(div().flex_1())
            .when(changed, |d| {
                let (text, tip) = if since {
                    ("v whole change", "Show the whole change again  v")
                } else {
                    ("v only what is new", "It changed since you read it. Show only that part  v")
                };
                d.child(
                    link("since", text, tip)
                        .text_color(theme::mod_fg())
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_since(cx))),
                )
            })
            .when((has_gap || self.shows_all_lines()) && width > 640., |d| {
                let text = if self.shows_all_lines() { "e only changes" } else { "e all lines" };
                d.child(
                    link("all-lines", text, "Every line of the file, or only the changes  e")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_all_lines(cx))),
                )
            })
            .children(self.read_button(cx))
    }

    fn render_body(
        &self,
        l: &Arc<Loaded>,
        wrapped: Option<Arc<Wrapped>>,
        geo: Geo,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fd = &l.fd;
        match &fd.body {
            DiffBody::Binary => {
                return notice(
                    "Binary file",
                    &format!("{} before, {} now. There are no lines to show.", bytes(fd.old_size), bytes(fd.new_size)),
                    theme::bone(),
                )
                .into_any_element()
            }
            DiffBody::Submodule { old, new } => {
                let s = |o: &Option<git2::Oid>| o.map(short_sha).unwrap_or_else(|| "nothing".into());
                return notice("Submodule", &format!("Moved from {} to {}.", s(old), s(new)), theme::bone())
                    .into_any_element();
            }
            DiffBody::TooLarge => {
                return gate(
                    "Very large file",
                    &format!(
                        "{} before, {} now. Files over {} wait until you ask.",
                        bytes(fd.old_size),
                        bytes(fd.new_size),
                        bytes(20 * 1024 * 1024)
                    ),
                    "load it",
                    cx,
                )
                .into_any_element()
            }
            DiffBody::Text => {}
        }
        if self.showing_collapsed_generated()
            && l.target.key() == self.current_target().map(|t| t.key()).unwrap_or_default()
        {
            return gate(
                "Generated file",
                &format!(
                    "+{} −{}. Lock files and build output stay closed and do not count as files to review.",
                    thousands(fd.additions() as u64),
                    thousands(fd.deletions() as u64)
                ),
                "show it",
                cx,
            )
            .into_any_element();
        }
        if fd.lines.is_empty() {
            let why = if l.target.change.mode_changed() {
                "Only the file mode changed."
            } else if self.ignore_ws {
                "Only white space changed, and that is hidden now. Press w to see it."
            } else if fd.old_size == 0 && fd.new_size == 0 {
                "The file is empty."
            } else {
                "The text is the same."
            };
            return notice("No line changed", why, theme::bone()).into_any_element();
        }

        let count = wrapped.as_ref().map(|w| w.map.len()).unwrap_or(l.rows.rows.len());
        let here = self.chg.and_then(|c| l.rows.changes.get(c).copied()).map(|from| {
            let n = l.rows.rows[from..].iter().take_while(|r| diff::is_changed(fd, r)).count();
            from..from + n
        });
        let find = (!self.find.query.is_empty()).then(|| {
            let at = self.find.hits.get(self.find.at).filter(|h| h.path == l.target.change.path);
            (self.find.query.clone(), at.map(|h| (h.old_no, h.new_no, h.nth)))
        });
        let ctx = Rc::new(RowCx { l: l.clone(), geo, gutter: self.gutter_w(l), here, find });
        let wrap = wrapped.clone();
        let list = uniform_list(
            "diff",
            count,
            cx.processor(move |_this, range: Range<usize>, _, cx| {
                range
                    .map(|ix| match &wrap {
                        Some(w) => {
                            let (row, seg) = w.map[ix];
                            ctx.row(ix, row as usize, Some((seg as usize, w.cols)), cx)
                        }
                        None => ctx.row(ix, ix, None, cx),
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(self.diff_scroll.clone())
        .w_full();
        let list = match widgets::whole_rows(self.diff_area.get(), theme::ROW_CODE) {
            Some(h) => list.h(h),
            None => list.h_full(),
        };
        let newline = match (fd.old_no_newline, fd.new_no_newline) {
            (true, true) => Some("neither side ends with a new line"),
            (true, false) => Some("the old side did not end with a new line"),
            (false, true) => Some("the new side does not end with a new line"),
            _ => None,
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .id("code")
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .overflow_hidden()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            if this.pane != Pane::Diff {
                                                this.pane = Pane::Diff;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    // Area bounds, for whole rows and divider / bottom bar drags.
                                    .child(widgets::measure(&self.diff_area))
                                    .when_some(geo.split, |d, (lw, _)| {
                                        d.child(
                                            div()
                                                .absolute()
                                                .top_0()
                                                .bottom_0()
                                                .left(px(lw))
                                                .w(px(1.))
                                                .bg(theme::line()),
                                        )
                                    })
                                    .child(list)
                                    .when_some(geo.split, |d, (lw, _)| d.child(self.render_divider(lw, cx))),
                            )
                            .when(self.hscroll_max > 0., |d| d.child(self.render_hbar(cx))),
                    )
                    .when(!self.persisted.hide.map, |d| d.child(self.render_minimap(l, wrapped.as_deref(), cx)))
                    .child(self.render_scrollbar(Bar::Diff, cx)),
            )
            .children(newline.map(|t| {
                div()
                    .h(theme::ROW_CODE)
                    .flex_none()
                    .px(theme::PAD)
                    .flex()
                    .items_center()
                    .text_color(theme::mute())
                    .child(t)
            }))
            .into_any_element()
    }

    /// Split divider: drag to resize the halves (remembered).
    fn render_divider(&self, left_w: f32, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("split-divider")
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(left_w - 3.))
            .w(px(7.))
            .cursor_col_resize()
            .flex()
            .justify_center()
            .child(div().w(px(if self.split_drag { 2. } else { 1. })).h_full().bg(if self.split_drag {
                theme::frost()
            } else {
                gpui::transparent_black()
            }))
            .hover(|s| s.bg(theme::line_hi().opacity(0.5)))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.split_drag = true;
                    cx.notify();
                }),
            )
    }

    /// Bottom horizontal scrollbar for the diff text (gutters stay put).
    fn render_hbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (track, thumb) = self.hbar;
        let travel = (track - thumb).max(0.);
        let left = if self.hscroll_max > 0. { self.hscroll / self.hscroll_max * travel } else { 0. };
        let active = self.hbar_drag.is_some();
        div()
            .id("hbar")
            .h(px(12.))
            .flex_none()
            .relative()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let x: f32 = (ev.position.x - this.diff_area.get().origin.x).into();
                    let grab = if x >= left && x <= left + thumb { x - left } else { thumb / 2. };
                    this.hbar_drag = Some(grab);
                    this.drag_hbar_to(ev.position.x.into(), cx);
                }),
            )
            .child(
                div()
                    .absolute()
                    .top(px(4.))
                    .bottom(px(4.))
                    .left(px(left))
                    .w(px(thumb))
                    .bg(if active { theme::thumb_active() } else { theme::thumb() })
                    .hover(|s| s.bg(theme::thumb_hover())),
            )
    }

    /// Minimap column: consecutive changed rows merge into one block, coloured by content.
    fn render_minimap(&self, l: &Arc<Loaded>, wrapped: Option<&Wrapped>, cx: &mut Context<Self>) -> AnyElement {
        let blocks = change_blocks(l);
        let total = wrapped.map(|w| w.map.len()).unwrap_or(l.rows.rows.len());
        let marks = blocks
            .into_iter()
            .map(|(start, len, kind)| match wrapped {
                // Blocks are in logical rows; place them in visual rows when wrapping.
                Some(w) => (w.starts[start], w.starts[start + len] - w.starts[start], kind),
                None => (start, len, kind),
            })
            .map(|(start, len, kind)| (start, len, kind == LineKind::Added));
        self.render_map(self.map_marks(marks, total), cx)
    }
}

/// Runs of changed rows: (first row, row count, kind). Mixed pairs in split view count as Added.
fn change_blocks(l: &Loaded) -> Vec<(usize, usize, LineKind)> {
    let mut out: Vec<(usize, usize, LineKind)> = Vec::new();
    for (i, row) in l.rows.rows.iter().enumerate() {
        let kind = match row {
            Row::Line { idx, .. } => l.fd.lines[*idx].kind,
            Row::Pair { left, right } => {
                let r = right.as_ref().map(|c| l.fd.lines[c.idx].kind);
                let lk = left.as_ref().map(|c| l.fd.lines[c.idx].kind);
                match (lk, r) {
                    (_, Some(LineKind::Added)) => LineKind::Added,
                    (Some(LineKind::Removed), _) => LineKind::Removed,
                    _ => LineKind::Context,
                }
            }
            _ => LineKind::Context,
        };
        if kind == LineKind::Context {
            continue;
        }
        match out.last_mut() {
            Some((s, n, k)) if *k == kind && *s + *n == i => *n += 1,
            _ => out.push((i, 1, kind)),
        }
    }
    out
}

fn notice(title: &str, detail: &str, color: Hsla) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_center()
        .gap(px(10.))
        .p(px(24.))
        .child(
            div().text_size(theme::TEXT_TITLE).font_weight(FontWeight::BOLD).text_color(color).child(title.to_string()),
        )
        .child(div().max_w(px(560.)).child(detail.to_string()))
}

fn gate(title: &str, detail: &str, action: &'static str, cx: &mut Context<Kerf>) -> Div {
    notice(title, detail, theme::bone()).child(
        button("gate-action", "↵", action).mt(px(10.)).on_click(cx.listener(|this, _, _, cx| this.force_load(cx))),
    )
}

fn syn_style(s: Syn) -> HighlightStyle {
    let (color, weight, style) = match s {
        Syn::Keyword => (theme::syn_keyword(), Some(FontWeight::BOLD), None),
        Syn::Function => (theme::syn_function(), None, None),
        Syn::Type => (theme::syn_type(), None, None),
        Syn::String => (theme::syn_string(), None, None),
        Syn::Number => (theme::syn_number(), None, None),
        Syn::Comment => (theme::syn_comment(), None, Some(FontStyle::Italic)),
        Syn::Punct => (theme::syn_punct(), None, None),
        Syn::Attr => (theme::syn_attr(), None, None),
    };
    HighlightStyle { color: Some(color), font_weight: weight, font_style: style, ..Default::default() }
}

fn line_bg(kind: LineKind) -> Hsla {
    match kind {
        LineKind::Added => theme::add_bg(),
        LineKind::Removed => theme::del_bg(),
        LineKind::Context => theme::void(),
    }
}

fn sign(kind: LineKind) -> Div {
    let (s, c) = match kind {
        LineKind::Added => ("+", theme::add_fg()),
        LineKind::Removed => ("−", theme::del_fg()),
        LineKind::Context => (" ", theme::mute()),
    };
    div().w(px(theme::char_w() * 2.)).pl(px(1.)).flex_none().text_color(c).child(s)
}

/// Per-frame column geometry for diff rows.
#[derive(Clone, Copy)]
pub struct Geo {
    /// Split view: (left, right) half widths.
    split: Option<(f32, f32)>,
    /// Horizontal text offset shared by all rows.
    hscroll: f32,
}

/// Line numbers and match number of the find result the user stands on.
type HitAt = (Option<u32>, Option<u32>, usize);

/// Everything a row needs to draw itself.
struct RowCx {
    l: Arc<Loaded>,
    geo: Geo,
    gutter: f32,
    /// Rows of the change n / p stand on.
    here: Option<Range<usize>>,
    /// Text to mark, and the match the user stands on.
    find: Option<(String, Option<HitAt>)>,
}

impl RowCx {
    /// Line number cell. `first`: the first column, which carries the mark of the current change.
    fn number(&self, n: Option<u32>, kind: LineKind) -> Div {
        let n = n.filter(|_| self.gutter > NO_NUMBERS);
        div()
            .w(px(self.gutter))
            .h_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .pr(px(8.))
            .text_color(match kind {
                LineKind::Added => theme::add_fg(),
                LineKind::Removed => theme::del_fg(),
                LineKind::Context => theme::mute(),
            })
            .child(n.map(|n| n.to_string()).unwrap_or_default())
    }

    /// Styled text of one line: cut at the limit, tabs spread, syntax, changed words, matches.
    /// `seg`: `(segment, cols)` draws only that wrapped part.
    fn text(&self, idx: usize, emph: &[Range<usize>], seg: Option<(usize, usize)>) -> StyledText {
        let l = &self.l;
        let line = &l.fd.lines[idx];
        let raw = l.fd.line_text(line);
        let (shown, hidden) = diff::truncate(raw);
        let limit = shown.len();
        let bg = |c: Hsla| HighlightStyle { background_color: Some(c), ..Default::default() };
        let emph_bg = match line.kind {
            LineKind::Added => theme::add_emph(),
            LineKind::Removed => theme::del_emph(),
            LineKind::Context => theme::ash(),
        };
        let fit = |r: &Range<usize>| (r.start < limit).then(|| r.start..r.end.min(limit));
        let syntax: Vec<(Range<usize>, HighlightStyle)> = match &l.hl {
            Some(hl) => hl[idx].iter().filter_map(|(r, s)| Some((fit(r)?, syn_style(*s)))).collect(),
            None => Vec::new(),
        };
        let words: Vec<_> = emph.iter().filter_map(|r| Some((fit(r)?, bg(emph_bg)))).collect();
        let mut styled: Vec<(Range<usize>, HighlightStyle)> = gpui::combine_highlights(syntax, words).collect();
        if let Some((query, at)) = &self.find {
            let at = at.filter(|(o, n, _)| *o == line.old_no && *n == line.new_no).map(|(_, _, nth)| nth);
            let found: Vec<_> = super::find::matches_in(raw, query)
                .iter()
                .enumerate()
                .filter_map(|(i, r)| {
                    let style = if at == Some(i) {
                        HighlightStyle { color: Some(theme::on()), ..bg(theme::frost()) }
                    } else {
                        HighlightStyle { color: Some(theme::bone()), ..bg(theme::frost().opacity(0.32)) }
                    };
                    Some((fit(r)?, style))
                })
                .collect();
            styled = gpui::combine_highlights(styled, found).collect();
        }
        let (mut text, map) = diff::expand_tabs(shown);
        if let Some(m) = map {
            styled = styled.into_iter().map(|(r, s)| (m[r.start]..m[r.end], s)).collect();
        }
        if hidden > 0 {
            let start = text.len();
            text.push_str(&format!("  … {hidden} more chars"));
            styled.push((start..text.len(), HighlightStyle { color: Some(theme::mute()), ..Default::default() }));
        }
        if let Some((seg, cols)) = seg {
            let r = diff::segment_range(&text, seg, cols);
            let part = styled
                .into_iter()
                .filter(|(h, _)| h.end > r.start && h.start < r.end)
                .map(|(h, st)| (h.start.max(r.start) - r.start..h.end.min(r.end) - r.start, st))
                .collect::<Vec<_>>();
            return StyledText::new(SharedString::from(text[r].to_string())).with_highlights(part);
        }
        StyledText::new(SharedString::from(text)).with_highlights(styled)
    }

    /// Text moves sideways inside its column; numbers stay.
    fn code(&self, t: StyledText) -> Div {
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .overflow_hidden()
            .text_color(theme::bone())
            .child(div().flex_none().ml(px(-self.geo.hscroll)).pr(px(24.)).child(t))
    }

    /// `vis` = visual row (element id), `ix` = logical row, `seg` = wrapped part to draw.
    fn row(&self, vis: usize, ix: usize, seg: Option<(usize, usize)>, cx: &mut Context<Kerf>) -> AnyElement {
        let l = &self.l;
        let first = seg.map(|(s, _)| s == 0).unwrap_or(true);
        let here = self.here.as_ref().is_some_and(|r| r.contains(&ix));
        let base = div()
            .id(vis)
            .h(theme::ROW_CODE)
            .min_w_full()
            .relative()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .text_size(theme::TEXT_CODE)
            .on_scroll_wheel(cx.listener(Kerf::on_diff_wheel));
        let mark = || div().absolute().left_0().top_0().bottom_0().w(px(3.)).bg(theme::frost());
        match &l.rows.rows[ix] {
            Row::Note => {
                let (text, color) = match l.fd.unchanged {
                    Some(crate::git::Unchanged::WhitespaceOnly) => {
                        ("only white space differs, and that is hidden. Press w to see it", theme::mod_fg())
                    }
                    _ => ("no difference. This is the whole file", theme::body()),
                };
                base.px(theme::PAD).text_size(theme::TEXT_LIST).text_color(color).child(text).into_any_element()
            }
            Row::Gap { hidden, hunk } => {
                let context = hunk.map(|h| l.fd.hunks[h].context.clone()).unwrap_or_default();
                base.px(theme::PAD)
                    .gap(px(12.))
                    .text_size(theme::TEXT_LIST)
                    // Solid: it covers the line between old and new.
                    .bg(theme::crypt())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::ash()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_all_lines(cx)))
                    .tooltip(|_, cx| cx.new(|_| widgets::Tip("Show every line of the file  e".into())).into())
                    .child(div().flex_none().text_color(theme::frost()).child("···"))
                    .child(div().flex_none().child(widgets::plural(*hidden as usize, "unchanged line")))
                    .child(el().text_color(theme::mute()).child(one(context)))
                    .into_any_element()
            }
            Row::Line { idx, emph } => {
                let line = &l.fd.lines[*idx];
                // Wrapped parts keep the colour but drop numbers and sign.
                base.bg(line_bg(line.kind))
                    .child(self.number(line.old_no.filter(|_| first), line.kind))
                    .child(self.number(line.new_no.filter(|_| first), line.kind))
                    .child(sign(if first { line.kind } else { LineKind::Context }))
                    .child(self.code(self.text(*idx, emph, seg)))
                    .when(here, |d| d.child(mark()))
                    .into_any_element()
            }
            Row::Pair { left, right } => {
                let (lw, rw) = self.geo.split.unwrap_or((400., 400.));
                let half = |cell: &Option<diff::Cell>, old: bool| {
                    let base = div()
                        .w(px(if old { lw } else { rw }))
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .overflow_hidden();
                    let Some(c) = cell else { return base.bg(theme::crypt().opacity(0.6)) };
                    let line = &l.fd.lines[c.idx];
                    let no = if old { line.old_no } else { line.new_no };
                    // The shorter side of a wrapped pair keeps its colour, without text.
                    let own = seg
                        .map(|(_, cols)| diff::wrap_breaks(&diff::display_text(l.fd.line_text(line)), cols).len())
                        .unwrap_or(1);
                    let past_end = seg.is_some_and(|(s, _)| s >= own);
                    base.bg(line_bg(line.kind))
                        .child(self.number(no.filter(|_| first), line.kind))
                        .child(sign(if first { line.kind } else { LineKind::Context }))
                        .when(!past_end, |d| d.child(self.code(self.text(c.idx, &c.emph, seg))))
                };
                base.child(half(left, true))
                    .child(div().w(px(1.)).h_full().flex_none().bg(theme::line()))
                    .child(half(right, false))
                    .when(here, |d| d.child(mark()))
                    .into_any_element()
            }
        }
    }
}

impl Kerf {
    /// Horizontal wheel / trackpad (or shift+wheel) scrolls the text; vertical passes to the list.
    fn on_diff_wheel(&mut self, ev: &gpui::ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(theme::ROW_CODE);
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if dy != 0. && self.bar_metrics(super::scrollbar::Bar::Diff).scrollable() {
            // Scrolled by hand: n / p start from what is on screen now.
            self.chg = None;
        }
        let dx = if ev.modifiers.shift && dx == 0. { dy } else { dx };
        if self.hscroll_max <= 0. || (dx.abs() <= dy.abs() && !ev.modifiers.shift) {
            return;
        }
        self.hscroll = (self.hscroll - dx).clamp(0., self.hscroll_max);
        cx.stop_propagation();
        cx.notify();
    }

    /// Bottom scrollbar drag: pointer x (window) → text offset.
    pub fn drag_hbar_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(grab) = self.hbar_drag else { return };
        let (track, thumb) = self.hbar;
        let travel = (track - thumb).max(1.);
        let left = x - f32::from(self.diff_area.get().origin.x) - grab;
        self.hscroll = (left / travel).clamp(0., 1.) * self.hscroll_max;
        cx.notify();
    }

    /// Divider drag: pointer x (window) → split ratio.
    pub fn drag_split_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let b = self.diff_area.get();
        let w: f32 = b.size.width.into();
        if w > 0. {
            self.split_ratio = ((x - f32::from(b.origin.x)) / w).clamp(0.2, 0.8);
            cx.notify();
        }
    }
}
