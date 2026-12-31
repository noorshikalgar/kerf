//! All keys on one page (`?`).

use super::app::Kerf;
use super::widgets::{ch, keys, link, on_bottom};
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight};

type Keys = (&'static str, &'static [(&'static str, &'static str)]);

/// Three columns, filled so they end at about the same height.
const COLUMNS: [&[Keys]; 3] = [
    &[
        (
            "read",
            &[
                ("n p", "next, previous change"),
                ("] [", "next, previous file"),
                ("j k", "move in the active box"),
                ("Space", "page down, Shift goes up"),
                ("g G", "top, bottom"),
                ("e", "all lines of the file"),
                ("↵", "keep it in its own tab"),
            ],
        ),
        (
            "review",
            &[
                ("x", "mark reviewed, go on"),
                ("X", "next file to read"),
                ("u", "undo the last mark"),
                ("v", "only what is new"),
            ],
        ),
        (
            "two files or texts",
            &[
                ("t d", "two texts, two files"),
                ("b c", "choose old, new file"),
                ("1 2", "type in old, new"),
                ("e", "only changes, or all lines"),
                ("r", "read the files again"),
            ],
        ),
    ],
    &[
        (
            "compare",
            &[
                ("b c", "base, compare"),
                ("U", "not committed yet, and back"),
                ("S", "swap them"),
                ("m", "what counts as a change"),
                ("⌘R", "read everything again"),
            ],
        ),
        (
            "look",
            &[
                ("F", "focus, only the code"),
                (",", "parts and colours"),
                ("\\", "side panel"),
                ("H", "hide reviewed files"),
                ("i I", "full commit message, its next lines"),
                ("s z w", "split, wrap, white space"),
                (".", "files in folders"),
            ],
        ),
    ],
    &[
        (
            "go",
            &[
                ("/", "find in the changes"),
                ("f", "filter files"),
                (":", "any command or file"),
                ("1 2 3", "files, commits, diff"),
                ("o", "commit order"),
                ("y", "copy path or hash"),
                ("q", "start page"),
                ("⌘P", "another repository"),
                ("Esc", "one step back"),
            ],
        ),
        ("tabs and windows", &[("⌃⇥", "next tab"), ("⌘W", "close tab"), ("⌘⇧N", "new window")]),
    ],
];

fn group((title, rows): &Keys, key_w: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .child(div().h(px(26.)).font_weight(FontWeight::BOLD).text_color(theme::frost()).child(*title))
        .children(rows.iter().map(|(k, what)| {
            div()
                .min_h(px(24.))
                .flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(ch(key_w))
                        .flex_none()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::bone())
                        .child(keys(k)),
                )
                .child(div().flex_none().whitespace_nowrap().child(*what))
        }))
}

impl Kerf {
    pub fn render_shortcuts(&self, cx: &mut Context<Self>) -> AnyElement {
        let panel = super::frame::center_panel("shortcuts", "keys", 1120.)
            .max_h(gpui::relative(0.94))
            .child(
                div()
                    .id("keys")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pt(px(24.))
                    .pb(px(26.))
                    .flex()
                    .justify_between()
                    .gap(px(20.))
                    .children(COLUMNS.iter().map(|groups| {
                        // As wide as the longest key in the column, so three columns fit the
                        // smallest window without a second line.
                        let keys_of = groups.iter().flat_map(|g| g.1).map(|(k, _)| keys(k).chars().count());
                        let w = keys_of.max().unwrap_or(0) as f32;
                        div().flex_none().flex().flex_col().gap(px(18.)).children(groups.iter().map(|g| group(g, w)))
                    })),
            )
            .child(on_bottom().child(
                link("keys-close", "Esc close", "").on_click(cx.listener(|this, _, _, cx| this.close_input(cx))),
            ));
        div().size_full().flex().items_center().justify_center().child(panel).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key on the page is really bound: the page can not promise what does not work.
    #[test]
    fn every_listed_key_is_bound() {
        let bound: Vec<String> = super::super::app_bindings()
            .iter()
            .map(|b| b.keystrokes().iter().map(|k| k.inner().unparse()).collect::<Vec<_>>().join(" "))
            .collect();
        let as_bound = |k: &str| -> String {
            match k {
                "Space" => return "space".into(),
                "↵" => return "enter".into(),
                "Esc" => return "escape".into(),
                "⌃⇥" => return "ctrl-tab".into(),
                _ => {}
            }
            let secondary = if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" };
            let mut s = String::new();
            for (sign, name) in [('⌘', secondary), ('⌥', "alt-"), ('⇧', "shift-")] {
                if k.contains(sign) {
                    s.push_str(name);
                }
            }
            let last = k.chars().last().unwrap();
            let single = k.chars().count() == 1;
            if single && last.is_uppercase() {
                s.push_str("shift-");
            }
            s.push(last.to_ascii_lowercase());
            s
        };
        for (_, rows) in COLUMNS.iter().flat_map(|c| c.iter()) {
            for (keys, what) in rows.iter() {
                for k in keys.split(' ') {
                    assert!(bound.contains(&as_bound(k)), "{k} ({what}) is not bound; bound: {bound:?}");
                }
            }
        }
    }
}
