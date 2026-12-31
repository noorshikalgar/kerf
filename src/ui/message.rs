//! The open commit over its code: first line, facts, and the whole message on request (`i`).

use super::app::Kerf;
use super::one_line::one;
use super::view_list::Part;
use super::widgets::{self, age, el, link};
use crate::git::CommitInfo;
use crate::theme;
use gpui::{div, point, prelude::*, px, Bounds, Context, FontWeight, Pixels, ScrollHandle};
use std::{cell::Cell, rc::Rc};

/// Height of a line of the message. The box holds whole lines only.
const LINE: Pixels = px(20.);
/// Rows a first line may take before the rest of it goes into the text below.
const TITLE_ROWS: usize = 3;

#[derive(Default)]
pub struct Message {
    of: Option<git2::Oid>,
    scroll: ScrollHandle,
    area: Rc<Cell<Bounds<Pixels>>>,
    text: Rc<Cell<Bounds<Pixels>>>,
}

impl Message {
    /// Lines in the box, and lines still below it.
    pub fn lines(&self) -> (usize, usize) {
        let (area, text) = (self.area.get().size.height, self.text.get().size.height);
        let below = (text - area + self.scroll.offset().y).max(px(0.));
        ((area / LINE).round() as usize, (below / LINE).round() as usize)
    }

    fn overflows(&self) -> bool {
        self.text.get().size.height > self.area.get().size.height + px(1.)
    }
}

/// `(title, text below it)`. A first line that would push the code away is cut at a word, and is
/// then whole in the text.
fn split(message: &str, summary: &str, cols: usize) -> (String, String) {
    let body = message.lines().skip(1).skip_while(|l| l.trim().is_empty()).collect::<Vec<_>>().join("\n");
    let body = body.trim_end().to_string();
    let room = cols.max(20) * TITLE_ROWS;
    if summary.chars().count() <= room {
        return (summary.to_string(), body);
    }
    let cut: String = summary.chars().take(room - cols.max(20) / 2).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a).filter(|a| a.len() > cut.len() / 2).unwrap_or(&cut);
    (format!("{cut}…"), format!("{summary}\n\n{body}").trim_end().to_string())
}

/// Lines the writer's editor broke at about 72 letters, joined again, so that they wrap at the width
/// there is. Lists, code and lines that were short on purpose stay as they are.
fn joined(body: &str) -> Vec<String> {
    let indent = |l: &str| l.len() - l.trim_start().len();
    let bullet = |l: &str| {
        let t = l.trim_start();
        let number = t.trim_start_matches(|c: char| c.is_ascii_digit());
        t.starts_with(['-', '*', '+', '•', '>', '#', '|']) || (number.len() < t.len() && number.starts_with(['.', ')']))
    };
    let mut out: Vec<String> = Vec::new();
    // The line above as it was written.
    let mut above = "";
    // Text of a list item goes on under its first word; four spaces and more are code.
    let mut inside = 0;
    for l in body.lines() {
        let word = l.split_whitespace().next().unwrap_or("").chars().count();
        let was_full = above.chars().count() + 1 + word > 68;
        let same = indent(l) == inside && !l.trim().is_empty() && !above.trim().is_empty();
        match out.last_mut() {
            Some(last) if same && was_full && !bullet(l) && !is_trailer(l) && inside < 4 => {
                last.push(' ');
                last.push_str(l.trim());
            }
            _ => {
                inside = indent(l) + if bullet(l) { 2 } else { 0 };
                out.push(l.to_string());
            }
        }
        above = l;
    }
    out
}

/// `Signed-off-by: …`, `Closes #44`: for tools more than for the reader.
fn is_trailer(line: &str) -> bool {
    let Some((key, rest)) = line.split_once([':', ' ']) else { return false };
    let word = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphabetic() || c == '-');
    let closes = matches!(key.to_lowercase().as_str(), "closes" | "fixes" | "resolves" | "refs");
    word && ((closes && rest.trim_start().starts_with('#'))
        || (key.contains('-') && line[key.len()..].starts_with(':')))
}

/// First line of the last paragraph, when that holds only such lines.
fn trailers_from(lines: &[&str]) -> usize {
    let from = lines.iter().rposition(|l| l.trim().is_empty()).map(|i| i + 1).unwrap_or(0);
    if lines[from..].iter().all(|l| is_trailer(l)) {
        from
    } else {
        lines.len()
    }
}

impl Kerf {
    /// `I`: the next lines of a long message; after the last ones, the first again.
    pub fn message_down(&mut self, cx: &mut Context<Self>) {
        if !self.persisted.full_msg {
            if self.view_commit.is_some() {
                self.toggle_part(Part::Message, cx);
            }
            return;
        }
        let (rows, below) = self.message.lines();
        let y = self.message.scroll.offset().y;
        let to = if below == 0 { px(0.) } else { y - LINE * below.min(rows.saturating_sub(1).max(1)) };
        self.message.scroll.set_offset(point(px(0.), to));
        cx.notify();
    }

    pub fn render_message(
        &mut self,
        c: &CommitInfo,
        width: f32,
        window_h: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.message.of != Some(c.oid) {
            self.message.of = Some(c.oid);
            self.message.scroll.set_offset(point(px(0.), px(0.)));
        }
        let title_char = theme::char_w() * (theme::TEXT_TITLE / theme::TEXT_CODE);
        let (title, body) = split(&c.message, &c.summary, ((width - 190.) / title_char).max(20.) as usize);
        let full = self.persisted.full_msg;
        let sha = c.oid.to_string();
        let at = self.commit_sel.and_then(|s| {
            let order: Vec<usize> = (0..self.commit_rows.len())
                .filter(|&i| matches!(self.commit_rows[i], super::app::CommitRow::Commit { .. }))
                .collect();
            order.iter().position(|&i| i == s).map(|i| format!("{} of {}", i + 1, order.len()))
        });
        let read = self.commit_read(c.oid);
        let more = match body.lines().filter(|l| !l.trim().is_empty()).count() {
            _ if full => "i less".to_string(),
            n => format!("i {} more", widgets::plural(n, "line")),
        };
        div()
            .flex_none()
            .px(theme::PAD)
            .pt(px(4.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_b_1()
            .border_color(theme::line())
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::TEXT_TITLE)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::bone())
                            .child(title),
                    )
                    .child(
                        link("leave-commit", "Esc all changes", "Back to every change between the two sides")
                            .on_click(cx.listener(|this, _, _, cx| this.leave_commit(cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .text_color(theme::mute())
                    .child(
                        link("sha", c.short(), "Copy the whole hash  y")
                            .text_color(theme::mod_fg())
                            .on_click(cx.listener(move |this, _, _, cx| this.copy(sha.clone(), cx))),
                    )
                    .child(el().child(one(c.author.clone())))
                    .child(div().flex_none().child(format!("{} ago", age(c.time))))
                    .children(at.filter(|_| width > 620.).map(|a| div().flex_none().child(a)))
                    .when(c.is_merge() && width > 900., |d| {
                        d.child(el().child(one("merge, compared with its first parent")))
                    })
                    .child(div().flex_1())
                    .when(!body.is_empty(), |d| {
                        d.child(
                            link("full", more, "Whole message or first line  i")
                                .text_color(theme::body())
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_part(Part::Message, cx))),
                        )
                    })
                    .child(
                        link(
                            "read-commit",
                            if read { "[x] read" } else { "[ ] mark read" },
                            "Mark this commit as read  x",
                        )
                        .text_color(if read { theme::add_fg() } else { theme::bone() })
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_read(None, true, cx))),
                    ),
            )
            .when(full && !body.is_empty(), |d| d.child(self.render_message_text(&body, window_h, cx)))
    }

    /// The text in a box of its own: at most a third of the window, the code stays in view.
    fn render_message_text(&self, body: &str, window_h: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let m = &self.message;
        let max = LINE * (window_h / 3. / LINE).floor().max(4.);
        let lines = joined(body);
        let trailers = trailers_from(&lines.iter().map(String::as_str).collect::<Vec<_>>());
        let (_, below) = m.lines();
        let next = match below {
            0 => "that was all, back to the first line".to_string(),
            n => format!("{} more", widgets::plural(n, "line")),
        };
        div()
            .pt(px(8.))
            .flex()
            .flex_col()
            .child(
                div()
                    .relative()
                    .child(
                        div().id("message").max_h(max).overflow_y_scroll().track_scroll(&m.scroll).child(
                            div()
                                .relative()
                                // Lines longer than this are hard to follow.
                                .max_w(widgets::ch(100.))
                                .line_height(LINE)
                                .child(widgets::measure(&m.text))
                                .children(lines.iter().enumerate().map(|(i, l)| {
                                    div()
                                        .min_h(LINE)
                                        .text_color(if i >= trailers { theme::mute() } else { theme::body() })
                                        .child(l.clone())
                                })),
                        ),
                    )
                    .child(div().absolute().inset_0().child(widgets::measure(&m.area))),
            )
            .when(m.overflows(), |d| {
                d.child(
                    div()
                        .id("message-more")
                        .mt(px(4.))
                        .mx(-theme::PAD)
                        .mb(px(-10.))
                        .px(theme::PAD)
                        .h(px(24.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .bg(theme::crypt())
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::ash()))
                        .tooltip(|_, cx| cx.new(|_| widgets::Tip("Next lines of the message  I".into())).into())
                        .on_click(cx.listener(|this, _, _, cx| this.message_down(cx)))
                        .child(div().text_color(theme::frost()).child("···"))
                        .child(next)
                        .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("I")),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_line_that_is_a_whole_text_is_cut_but_not_lost() {
        assert_eq!(split("one\n\ntwo\n", "one", 60), ("one".into(), "two".into()));
        let long = "word ".repeat(100).trim_end().to_string();
        let (title, body) = split(&format!("{long}\n\nrest"), &long, 40);
        assert!(title.ends_with("word…") && title.chars().count() <= 120, "{title}");
        assert_eq!(body, format!("{long}\n\nrest"));
        // No space anywhere: still cut, and no crash inside a wide letter.
        assert!(split(&"é".repeat(500), &"é".repeat(500), 40).0.chars().count() <= 121);
    }

    #[test]
    fn broken_lines_are_joined_and_lists_and_code_are_not() {
        let full = "x".repeat(66);
        assert_eq!(joined(&format!("{full}\nand more\nend")), [format!("{full} and more"), "end".into()]);
        let list = format!("- {full}\n  goes on\n- next");
        assert_eq!(joined(&list), [format!("- {full} goes on"), "- next".into()]);
        for kept in [format!("    {full}\n    code"), format!("{full}\n\nnew"), format!("{full}\n  deeper")] {
            assert_eq!(joined(&kept).join("\n"), kept);
        }
        assert_eq!(joined("short\nlines"), ["short", "lines"]);
        assert_eq!(joined(&format!("{full}\nCloses #44")).len(), 2);
    }

    #[test]
    fn only_a_last_paragraph_of_trailers_is_quiet() {
        let t = |s: &str| trailers_from(&s.lines().collect::<Vec<_>>());
        assert_eq!(t("Text\n\nCloses #44\nSigned-off-by: A <a@b.c>"), 2);
        assert_eq!(t("Text\n\nWhat changed: all\nCloses #44"), 4);
        assert_eq!(t("Text"), 1);
        assert_eq!(t("Reviewed-by: A"), 0);
    }
}
