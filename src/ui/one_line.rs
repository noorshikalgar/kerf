//! One line of text that takes the width it is given and ends in "…" when that is too little.
//!
//! gpui's own ellipsis only works while the width is known at the first measurement: in a row
//! that shrinks it either cuts the text without "…" or keeps the size of an earlier try.

use gpui::{
    px, relative, size, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId, HighlightStyle,
    InspectorElementId, IntoElement, LayoutId, Pixels, SharedString, Style, TextRun, TextStyle, Window,
};
use std::ops::Range;

pub struct OneLine {
    text: SharedString,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
}

pub fn one(text: impl Into<SharedString>) -> OneLine {
    let mut text: SharedString = text.into();
    if text.contains(['\n', '\r']) {
        text = text.replace(['\n', '\r'], " ").into();
    }
    OneLine { text, highlights: Vec::new() }
}

impl OneLine {
    /// Ranges in order, not overlapping.
    pub fn with_highlights(mut self, h: Vec<(Range<usize>, HighlightStyle)>) -> Self {
        self.highlights = h;
        self
    }

    fn runs(&self, style: &TextStyle) -> Vec<TextRun> {
        let (mut runs, mut at) = (Vec::new(), 0);
        for (r, h) in &self.highlights {
            if at < r.start {
                runs.push(style.clone().to_run(r.start - at));
            }
            runs.push(style.clone().highlight(*h).to_run(r.len()));
            at = r.end;
        }
        if at < self.text.len() {
            runs.push(style.to_run(self.text.len() - at));
        }
        runs
    }
}

impl IntoElement for OneLine {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for OneLine {
    /// Style of the place it stands in, and the width of the whole text.
    type RequestLayoutState = (TextStyle, Pixels);
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let text = window.text_style();
        let font_size = text.font_size.to_pixels(window.rem_size());
        let height = text.line_height_in_pixels(window.rem_size());
        let line = window.text_system().shape_line(self.text.clone(), font_size, &self.runs(&text), None);
        // Whole pixels, or rounding could shorten a text that fits exactly.
        let full = line.width.ceil() + px(1.);
        let mut style = Style { max_size: size(relative(1.).into(), gpui::Length::Auto), ..Default::default() };
        style.min_size.width = px(0.).into();
        let id = window.request_measured_layout(style, move |known, available, _, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => full.min(w),
                AvailableSpace::MinContent => px(0.),
                AvailableSpace::MaxContent => full,
            });
            size(width, height)
        });
        (id, (text, full))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (style, full): &mut Self::RequestLayoutState,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut runs = self.runs(style);
        let mut text = self.text.clone();
        if bounds.size.width + px(1.) < *full {
            let mut wrapper = window.text_system().line_wrapper(style.font(), font_size);
            text = wrapper.truncate_line(text, bounds.size.width, "…", &mut runs);
        }
        let line = window.text_system().shape_line(text, font_size, &runs, None);
        line.paint(bounds.origin, bounds.size.height, window, cx).ok();
    }
}
