//! Shared building blocks.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{Div, ElementId, ScrollEvent, Stateful, Styled, TouchPhase, Window, canvas, div, prelude::*, px};

use crate::{Theme, scroll::SmoothScroll, theme::metrics};

/// A view of content of any height that scrolls like the editor: the same
/// `SmoothScroll` glide and line snapping. Views whose rows are not fixed
/// (agent transcripts, Markdown) use it; fixed rows drive `SmoothScroll`
/// directly.
pub struct ScrollArea {
    pub scroll: SmoothScroll,
    line_h: f32,
    /// Heights from the last layout: the view's and its content's.
    view_h: Rc<Cell<f32>>,
    content_h: Rc<Cell<f32>>,
}

impl ScrollArea {
    pub fn new(line_h: f32) -> Self {
        Self { scroll: SmoothScroll::new(line_h), line_h, view_h: Rc::default(), content_h: Rc::default() }
    }

    /// The furthest the content scrolls, as last laid out.
    pub fn max(&self) -> f32 {
        (self.content_h.get() - self.view_h.get()).max(0.)
    }

    /// The view's height, as last laid out.
    pub fn view_height(&self) -> f32 {
        self.view_h.get()
    }

    /// Feeds a wheel or touchpad event. Returns how far it asked to move,
    /// positive down.
    pub fn wheel(&mut self, e: &ScrollEvent) -> f32 {
        let dy = -e.delta.pixel_delta(px(self.line_h)).y.as_f32();
        if dy != 0. {
            self.scroll.scroll_by(dy, e.delta.precise(), Instant::now());
        }
        if e.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
        }
        dy
    }

    /// Advances the glide. Call at the start of each render.
    pub fn tick(&mut self, window: &mut Window, reduce_motion: bool) {
        self.scroll.set_max(self.max());
        if self.scroll.tick(Instant::now()) {
            if reduce_motion {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
    }

    /// The view: `content` drawn at the scroll offset, clipped. Add the
    /// `on_scroll` listener that calls `wheel`.
    pub fn render(&self, id: impl Into<ElementId>, window: &Window, content: impl IntoElement) -> Stateful<Div> {
        let (view_h, content_h) = (self.view_h.clone(), self.content_h.clone());
        // Whole device pixels, so text stays crisp mid-glide.
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        div()
            .id(id)
            .relative()
            .overflow_hidden()
            .child(canvas(move |b, _, _| view_h.set(b.size.height.as_f32()), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .right(px(0.))
                    .top(px(-offset))
                    .child(content)
                    .child(canvas(move |b, _, _| content_h.set(b.size.height.as_f32()), |_, _, _, _| {}).absolute().size_full()),
            )
    }
}

/// Lucide `plus` (ISC).
pub const PLUS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"#;

/// A square button with one centred SVG icon. `size` is one of the
/// `metrics::ICON_BUTTON*` tokens; the icon scales with it. `lit`: active.
pub fn icon_button(theme: &Theme, id: impl Into<ElementId>, icon: &'static [u8], size: f32, lit: bool) -> Stateful<Div> {
    let t = *theme;
    div()
        .id(id)
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(metrics::ROW_RADIUS.min(size / 3.)))
        .cursor_pointer()
        .hover(move |d| d.bg(t.card_hover))
        .when(lit, |d| d.bg(t.accent_fill))
        .child(gpui::svg().data(icon).size(px((size * metrics::ICON_SCALE).round())).text_color(if lit { t.text } else { t.text_muted }))
}

/// A glass island: translucent fill, 1 px hairline, dark-mode top highlight,
/// neutral shadow, panel radius. Children go inside with `.child(..)`.
pub fn glass(theme: &Theme) -> Div {
    div()
        .relative()
        .rounded(px(metrics::PANEL_RADIUS))
        .bg(theme.glass)
        .border_1()
        .border_color(theme.hairline)
        .shadow_md()
        .overflow_hidden()
        .child(
            // Top highlight: a brighter 1 px line just inside the edge.
            div()
                .absolute()
                .top(px(0.))
                .left(px(metrics::PANEL_RADIUS))
                .right(px(metrics::PANEL_RADIUS))
                .h(px(1.))
                .bg(theme.highlight),
        )
}
