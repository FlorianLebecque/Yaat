//! Shared building blocks.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{App, Div, ElementId, ScrollEvent, Stateful, Styled, TouchPhase, Window, canvas, div, prelude::*, px};

use crate::{Shadow, Theme, scroll::SmoothScroll, scrollbar::ScrollBar, theme::metrics};

/// Text in a row that stays on one line: it gives way to its neighbours and
/// ends in "…" when there is no room. Text put straight into a flex row
/// never shrinks below its full width and runs over what follows it, so
/// text of any length goes into a row through this or [`wrapped`].
pub fn line(text: impl IntoElement) -> Div {
    div().min_w_0().truncate().child(text)
}

/// Text in a row that wraps to the room its neighbours leave it.
pub fn wrapped(text: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(text)
}

/// A view of content of any height that scrolls like the editor: the same
/// `SmoothScroll` glide and line snapping. Views whose rows are not fixed
/// (agent transcripts, Markdown) use it; fixed rows drive `SmoothScroll`
/// directly.
pub struct ScrollArea {
    pub scroll: SmoothScroll,
    bar: ScrollBar,
    /// This frame's theme, for the bar (from `tick`).
    theme: Option<Theme>,
    line_h: f32,
    /// Heights from the last layout: the view's and its content's.
    view_h: Rc<Cell<f32>>,
    content_h: Rc<Cell<f32>>,
}

impl ScrollArea {
    pub fn new(line_h: f32) -> Self {
        Self {
            scroll: SmoothScroll::new(line_h),
            bar: ScrollBar::vertical(),
            theme: None,
            line_h,
            view_h: Rc::default(),
            content_h: Rc::default(),
        }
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

    /// Advances the glide, and applies the scroll bar's drag or click. Call
    /// at the start of each render.
    pub fn tick(&mut self, window: &mut Window, cx: &App) {
        let reduce_motion = cx.reduce_motion();
        self.theme = Some(*cx.global::<Theme>());
        self.scroll.set_max(self.max());
        if self.bar.apply(&mut self.scroll) {
            window.request_animation_frame();
        }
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
            .children(self.bar_element())
    }

    /// Whether the scroll bar's thumb is being dragged.
    pub fn dragging(&self) -> bool {
        self.bar.dragging()
    }

    /// The scroll bar, as last laid out; nothing when the content fits.
    fn bar_element(&self) -> Option<gpui::AnyElement> {
        let t = self.theme.as_ref()?;
        self.bar.render("scroll-bar", t, self.scroll.offset(), self.view_h.get(), self.content_h.get())
    }
}

impl ScrollArea {
    /// The view, `height` tall: `content` stays in the layout (it sets the
    /// view's width, as a menu's widest row does) and is drawn at the scroll
    /// offset, clipped. Add the `on_scroll` listener that calls `wheel`.
    pub fn render_in_flow(&self, id: impl Into<ElementId>, window: &Window, height: f32, content: impl IntoElement) -> Stateful<Div> {
        let (view_h, content_h) = (self.view_h.clone(), self.content_h.clone());
        view_h.set(height);
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        div().id(id).relative().overflow_hidden().h(px(height)).child(
            div()
                .relative()
                .mt(px(-offset))
                .child(content)
                .child(canvas(move |b, _, _| content_h.set(b.size.height.as_f32()), |_, _, _, _| {}).absolute().size_full()),
        )
        .children(self.bar_element())
    }
}

/// Lucide `plus` (ISC).
pub const PLUS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"#;

/// A square button with one centred SVG icon. `size` is `metrics::ICON_BUTTON`
/// or `Style::icon_button_small`; the icon scales with it. `lit`: active.
pub fn icon_button(theme: &Theme, id: impl Into<ElementId>, icon: &'static [u8], size: f32, lit: bool) -> Stateful<Div> {
    let t = *theme;
    div()
        .id(id)
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(t.style.row_radius.min(size / 3.)))
        .cursor_pointer()
        .hover(move |d| d.bg(t.card_hover))
        .when(lit, |d| d.bg(t.accent_fill))
        .child(gpui::svg().data(icon).size(px((size * metrics::ICON_SCALE).round())).text_color(if lit { t.text } else { t.text_muted }))
}

/// How big a soft shadow is: a panel's or a raised surface's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShadowSize {
    /// About `shadow_md`.
    Panel,
    /// About `shadow_lg`: menus, popovers, modals.
    Raised,
}

/// The box shadows for `shadow` on `theme`, for `.shadow(…)`: `Soft` at the
/// given size, the hue of `theme.shadow` at the faint alpha of GPUI's
/// `shadow_md`/`shadow_lg` (so glass looks as before); `Hard` one unblurred
/// offset copy in `theme.shadow`; `None` empty.
pub fn shadows(theme: &Theme, shadow: Shadow, size: ShadowSize) -> Vec<gpui::BoxShadow> {
    let soft = |y: f32, blur: f32, spread: f32| gpui::BoxShadow {
        color: gpui::Hsla { a: 0.1, ..theme.shadow },
        offset: gpui::point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    };
    match (shadow, size) {
        (Shadow::None, _) => Vec::new(),
        (Shadow::Soft, ShadowSize::Panel) => vec![soft(4., 6., -1.), soft(2., 4., -2.)],
        (Shadow::Soft, ShadowSize::Raised) => vec![soft(10., 15., -3.), soft(4., 6., -4.)],
        (Shadow::Hard { x, y }, _) => vec![gpui::BoxShadow {
            color: theme.shadow,
            offset: gpui::point(px(x), px(y)),
            blur_radius: px(0.),
            spread_radius: px(0.),
            inset: false,
        }],
    }
}

/// A glass island: the theme's panel fill, `panel_border` outline, panel
/// radius and panel shadow, and the top highlight where the style has one.
/// Children go inside with `.child(..)`. Its own shadow is not clipped by its
/// `overflow_hidden`, only by an ancestor's.
pub fn glass(theme: &Theme) -> Div {
    let radius = theme.style.panel_radius;
    div()
        .relative()
        .rounded(px(radius))
        .bg(theme.glass)
        .border(px(theme.style.panel_border))
        .border_color(theme.hairline)
        .overflow_hidden()
        .shadow(shadows(theme, theme.style.panel_shadow, ShadowSize::Panel))
        .when(theme.style.highlight(), |d| {
            // Top highlight: a brighter 1 px line just inside the edge.
            d.child(div().absolute().top(px(0.)).left(px(radius)).right(px(radius)).h(px(1.)).bg(theme.highlight))
        })
}
