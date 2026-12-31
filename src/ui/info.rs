//! "What counts as a change": the two ways to compare, drawn, and chosen here (`m` / F1).

use super::app::Kerf;
use super::widgets::{keys, link, on_bottom};
use crate::git::RangeMode;
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight};

/// The commits that count are drawn double.
const SPLIT: [&str; 5] = ["base     o──o", "        ╱", "   ──o", "        ╲", "compare  o══●"];
const TIPS: [&str; 5] = ["base     o══●", "        ╱   ║", "   ──o      ║", "        ╲   ║", "compare  o══●"];

impl Kerf {
    pub fn render_info(&self, cx: &mut Context<Self>) -> AnyElement {
        let base = self.base.as_deref().map(|b| self.display_ref(b)).unwrap_or_else(|| "base".into());
        let compare = self.compare.as_deref().map(|c| self.display_ref(c)).unwrap_or_else(|| "compare".into());
        let unrelated = self.range_data().is_some_and(|d| d.cmp.unrelated());
        let mode = if unrelated { RangeMode::Compare } else { self.mode };
        let behind = self.range_data().map(|d| d.cmp.behind.len()).unwrap_or(0);
        let reversed = match behind {
            0 => format!("{base} has no commits of its own now, so both ways show the same."),
            n => format!("The {} only on {base} show up backwards, as removed.", super::widgets::plural(n, "commit")),
        };
        let row = |m: RangeMode,
                   art: [&'static str; 5],
                   title: &'static str,
                   text: [String; 3],
                   cx: &mut Context<Self>| {
            let on = m == mode;
            let blocked = unrelated && m == RangeMode::PrMerge;
            div()
                .id(m.short())
                .px(px(24.))
                .py(px(14.))
                .flex()
                .gap(px(28.))
                .when(on, |d| d.bg(theme::ash()))
                .when(!blocked, |d| {
                    d.cursor_pointer().hover(|s| s.bg(theme::slate())).on_click(cx.listener(move |this, _, _, cx| {
                        this.close_overlays();
                        if this.mode != m {
                            this.toggle_mode(cx);
                        }
                        cx.notify();
                    }))
                })
                .child(
                    div()
                        .flex_none()
                        .w(super::widgets::ch(16.))
                        .flex()
                        .flex_col()
                        .text_color(if on { theme::frost() } else { theme::mute() })
                        .children(art.map(|l| div().h(px(18.)).whitespace_nowrap().child(l))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::bone())
                                .child(format!("{} {title}", if on { "(•)" } else { "( )" })),
                        )
                        .children(text.map(|t| div().child(t)))
                        .when(blocked, |d| {
                            d.child(
                                div().text_color(theme::mod_fg()).child("Not possible here: the two share no history."),
                            )
                        }),
                )
        };
        let panel = super::frame::center_panel("info", "what counts as a change", 760.)
            .child(
                div()
                    .py(px(18.))
                    .flex()
                    .flex_col()
                    .child(row(
                        RangeMode::PrMerge,
                        SPLIT,
                        "since they split",
                        [
                            format!("Only the work done on {compare}, like the files page of a pull request."),
                            format!("New commits on {base} are left out."),
                            RangeMode::PrMerge.git().into(),
                        ],
                        cx,
                    ))
                    .child(row(
                        RangeMode::Compare,
                        TIPS,
                        "tip to tip",
                        [
                            format!("Every difference between {base} and {compare} as they are now."),
                            reversed,
                            RangeMode::Compare.git().into(),
                        ],
                        cx,
                    )),
            )
            .child(on_bottom().child(div().text_color(theme::mute()).child(keys("m switches"))).child(
                link("info-close", "Esc close", "").on_click(cx.listener(|this, _, _, cx| this.close_input(cx))),
            ));
        div().size_full().flex().items_center().justify_center().child(panel).into_any_element()
    }
}
