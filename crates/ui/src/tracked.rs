//! Text with letter spacing, which GPUI's text lacks: one line shaped as
//! usual, each glyph then painted a fixed step further right than the one
//! before. Labels and display text take the theme's tracking through
//! [`label_text`] and [`display_text`]; with no tracking they are plain text.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels,
    SharedString, ShapedLine, Window, point, relative, size,
};

use crate::theme::{Style, Theme};

/// One line of text whose glyphs sit `tracking` em further apart than the
/// font sets them, in the inherited font, size and colour. It does not wrap
/// or truncate: a parent that is too narrow clips it.
pub struct Tracked {
    text: SharedString,
    tracking: f32,
}

impl Tracked {
    pub fn new(text: impl Into<SharedString>, tracking: f32) -> Self {
        Self { text: text.into(), tracking }
    }
}

/// What layout measured, for paint: the shaped line, its line height and colour.
pub struct Shaped {
    line: ShapedLine,
    line_h: Pixels,
    color: gpui::Hsla,
    step: Pixels,
}

impl Element for Tracked {
    type RequestLayoutState = Shaped;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Shaped) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let line_h = style.line_height_in_pixels(rem);
        let run = style.to_run(self.text.len());
        let line = window.text_system().shape_line(self.text.clone(), font_size, &[run], None);
        let step = font_size * self.tracking;
        let glyphs: usize = line.runs.iter().map(|r| r.glyphs.len()).sum();
        let width = line.width + step * glyphs.saturating_sub(1) as f32;
        let mut layout = gpui::Style::default();
        layout.size = size(width.into(), line_h.into());
        layout.flex_shrink = 0.;
        layout.min_size.width = relative(0.).into();
        let id = window.request_layout(layout, [], cx);
        (id, Shaped { line, line_h, color: style.color, step })
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Shaped,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shaped: &mut Shaped,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        let line = &shaped.line;
        let baseline = (shaped.line_h - line.ascent - line.descent) / 2. + line.ascent;
        let mask = window.content_mask().bounds;
        let mut i = 0.;
        for run in &line.runs {
            for glyph in &run.glyphs {
                let origin = bounds.origin + point(glyph.position.x + shaped.step * i, baseline + glyph.position.y);
                i += 1.;
                if origin.x > mask.right() || origin.x + line.font_size * 2. < mask.left() {
                    continue;
                }
                // A glyph that cannot be drawn is skipped, as GPUI's own text does.
                let _ = if glyph.is_emoji {
                    window.paint_emoji(origin, run.font_id, glyph.id, line.font_size)
                } else {
                    window.paint_glyph(origin, run.font_id, glyph.id, line.font_size, shaped.color)
                };
            }
        }
    }
}

/// `text` with `tracking` em between letters; plain text without.
fn tracked(text: SharedString, tracking: f32) -> AnyElement {
    if tracking.abs() < 1e-3 { text.into_any_element() } else { Tracked::new(text, tracking).into_any_element() }
}

/// A label (a tab title, a section header, a button) as the style sets it:
/// in capitals when it says, with its label tracking. Give the element the
/// label font.
pub fn label_text(theme: &Theme, text: &str) -> AnyElement {
    tracked(theme.style.label(text).into_owned().into(), theme.style.label_tracking)
}

/// A title or heading with the style's display tracking. Give the element
/// the display font.
pub fn display_text(theme: &Theme, text: impl Into<SharedString>) -> AnyElement {
    tracked(text.into(), theme.style.display_tracking)
}

impl Style {
    /// How much wider `text` is drawn at `font_size` with `tracking` em
    /// between its letters: what to add to its measured width.
    pub fn tracking_extra(text: &str, font_size: f32, tracking: f32) -> f32 {
        let gaps = text.chars().count().saturating_sub(1) as f32;
        gaps * font_size * tracking
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_widens_by_a_step_between_letters() {
        assert_eq!(Style::tracking_extra("LABEL", 10., 0.08), 4. * 10. * 0.08);
        assert_eq!(Style::tracking_extra("A", 10., 0.08), 0.);
        assert_eq!(Style::tracking_extra("", 10., 0.08), 0.);
        assert!(Style::tracking_extra("Title", 20., -0.01) < 0.);
    }
}
