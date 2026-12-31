//! Pictures: the few Lucide icons of the top line, and the app icon drawn from plain shapes.

use crate::theme;
use gpui::{div, prelude::*, px, rgb, svg, AssetSource, Div, Hsla, SharedString, Svg};
use std::borrow::Cow;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const FILES: &[(&str, &[u8])] = &[$(($name, include_bytes!(concat!("../../assets/icons/", $name, ".svg")))),*];
    };
}
icons![
    "folder-git-2",
    "arrow-left-right",
    "git-commit-horizontal",
    "file-diff",
    "git-fork",
    "text",
    "minus",
    "square",
    "copy",
    "x"
];

/// Built into the program, so it stays one file.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES.iter().find(|(n, _)| *n == path).map(|(_, b)| Cow::Borrowed(*b)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES.iter().map(|(n, _)| SharedString::from(*n)).collect())
    }
}

/// An icon takes its colour from here only, not from the text around it.
pub fn icon(name: &'static str, color: Hsla) -> Svg {
    debug_assert!(FILES.iter().any(|(n, _)| *n == name), "no icon {name}");
    svg().path(name).size(px(16.)).flex_none().text_color(color)
}

// The app icon keeps its own colours in every theme (assets/icon/kerf-b2-hairline.svg).
const TILE: u32 = 0x000000;
const TILE_EDGE: u32 = 0x3a3a3a;
const OLD: u32 = 0xe0706c;
const NEW: u32 = 0x8fc49a;
const CUT: u32 = 0xa9c4d9;

fn shape(x: f32, y: f32, w: f32, h: f32, color: u32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).bg(rgb(color))
}

/// Two bars and the cut, for the top line: whole pixels, wider bars than the big one.
pub fn mark() -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(20.))
        .h(px(24.))
        .child(shape(0., 2., 8., 17., OLD).rounded(px(1.)))
        .child(shape(12., 5., 8., 17., NEW).rounded(px(1.)))
        .child(shape(9., 0., 2., 24., CUT))
}

/// The app icon on its black tile.
pub fn app_icon(size: f32) -> Div {
    let k = size / 120.;
    let at = |v: f32| (v * k).round();
    div()
        .relative()
        .flex_none()
        .size(px(size))
        .rounded(px(28. * k))
        .bg(rgb(TILE))
        .border_1()
        .border_color(rgb(TILE_EDGE))
        // Children count from inside the border.
        .child(shape(at(35.) - 1., at(28.) - 1., at(22.), at(58.), OLD).rounded(px(3. * k)))
        .child(shape(at(63.) - 1., at(38.) - 1., at(22.), at(58.), NEW).rounded(px(3. * k)))
        .child(shape((59.25 * k).floor() - 1., at(20.) - 1., 1.5_f32.max(1.5 * k).min(2.), at(84.), CUT))
}

/// A share of a line, on a row filled with the accent.
pub fn progress_on_fill(done: usize, all: usize, width: gpui::Pixels) -> Div {
    let share = if all == 0 { 0. } else { done as f32 / all as f32 };
    div()
        .flex_none()
        .w(width)
        .h(px(8.))
        .bg(theme::on().opacity(0.3))
        .child(div().h_full().w(gpui::relative(share)).bg(theme::on()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_built_in() {
        for (name, bytes) in FILES {
            assert!(bytes.starts_with(b"<svg"), "{name}");
            assert!(Assets.load(name).unwrap().is_some());
        }
        assert!(Assets.load("nothing").unwrap().is_none());
    }
}
