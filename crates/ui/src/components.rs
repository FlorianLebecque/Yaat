//! Shared building blocks.

use crate::tracked::{label_text};
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::Instant,
};

use gpui::{AnimationExt as _, App, Div, ElementId, ScrollEvent, Stateful, Styled, TouchPhase, Window, canvas, div, prelude::*, px};

use crate::{Shadow, Theme, motion::Unfold, scroll::SmoothScroll, scrollbar::ScrollBar, theme::{Corners, fonts, metrics, space}};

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

/// What a button is for, which sets its colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// Text that fills only under the pointer: toolbars, actions in a row,
    /// the title bar.
    Ghost,
    /// On a card's fill: actions in a bar or a card (Keep, Revert, chips).
    Filled,
    /// The one action to take: the accent's fill.
    Primary,
}

/// How big a button is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonSize {
    /// Inline, in a line of text or a header: a row less two insets tall.
    Small,
    /// In a bar, a card or the title bar: a row tall.
    Medium,
}

/// A button's shell: its height, padding, radius, colours, hover and
/// pointer from the theme, its content laid out in a row. Add the content
/// (or use [`button`]) and `on_click`.
pub fn button_base(theme: &Theme, id: impl Into<ElementId>, kind: ButtonKind, size: ButtonSize) -> Stateful<Div> {
    let t = theme;
    let (h, pad, radius) = match size {
        ButtonSize::Small => (t.style.row_h - 2. * t.style.row_inset, space::S6, t.style.small_radius),
        ButtonSize::Medium => (t.style.row_h, space::S10, t.style.inner_radius()),
    };
    // A ghost's text brightens under the pointer, with the fill.
    let (bg, hover, text, hover_text) = match kind {
        ButtonKind::Ghost => (None, t.card_hover, t.text_muted, t.text),
        ButtonKind::Filled => (Some(t.card), t.card_hover, t.text, t.text),
        ButtonKind::Primary => (Some(t.accent_fill_strong), t.accent_fill_strong, t.text, t.text),
    };
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(space::S6))
        .h(px(h))
        .px(px(pad))
        .rounded(px(radius))
        .cursor_pointer()
        .text_color(text)
        .when_some(bg, |d, bg| d.bg(bg))
        .hover(move |d| d.bg(hover).text_color(hover_text))
}

/// A button's shell while it can do nothing yet (Submit before every
/// question is answered): a filled one's, with faint text, the arrow
/// pointer and no hover. Give it no `on_click`.
pub fn disabled_button(theme: &Theme, id: impl Into<ElementId>, size: ButtonSize) -> Stateful<Div> {
    let t = *theme;
    button_base(theme, id, ButtonKind::Filled, size).cursor_default().text_color(t.text_faint).hover(move |d| d.bg(t.card).text_color(t.text_faint))
}

/// A button whose content is a label, in the theme's label font.
pub fn button(theme: &Theme, id: impl Into<ElementId>, kind: ButtonKind, size: ButtonSize, label: &str) -> Stateful<Div> {
    button_base(theme, id, kind, size).font_family(theme.style.font_label).child(label_text(theme, label))
}

/// A row of a list in a panel (sessions, terminals, projects, files): a
/// row tall, inset from the list's sides, its content from the panel's gap
/// plus `indent`, the row radius, laid out in a row. Headings and notes use
/// it as it is; rows to click on use [`list_row`].
pub fn list_row_base(theme: &Theme, indent: f32) -> Div {
    let s = &theme.style;
    div()
        .h(px(s.row_h))
        .mx(px(s.row_inset))
        .pl(px(metrics::GAP - s.row_inset + indent))
        .pr(px(s.row_inset))
        .rounded(px(s.row_radius))
        .flex()
        .items_center()
}

/// A list row to click on: the pointer, the hover fill, and the accent's
/// fill while `selected` (the current one, or the keyboard's).
pub fn list_row(theme: &Theme, id: impl Into<ElementId>, indent: f32, selected: bool) -> Stateful<Div> {
    let t = *theme;
    list_row_base(theme, indent)
        .id(id)
        .cursor_pointer()
        .hover(move |d| d.bg(t.card_hover))
        .when(selected, |d| d.bg(t.accent_fill))
}

/// A row in a raised surface's list (a menu, completions): a row tall,
/// concentric with the surface, laid out in a row. The menu lights its own
/// rows; other lists use [`popover_row`].
pub fn popover_row_base(theme: &Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(theme.style.row_h))
        .px(px(space::S10))
        .flex()
        .items_center()
        .rounded(px(theme.style.raised_row_radius()))
}

/// A raised list's row to click on: the pointer, the hover fill, the
/// accent's fill while `selected`.
pub fn popover_row(theme: &Theme, id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    let t = *theme;
    popover_row_base(theme, id).cursor_pointer().hover(move |d| d.bg(t.card_hover)).when(selected, |d| d.bg(t.accent_fill))
}

/// A text field's box (a setting, a search): the card fill, the row radius,
/// a hairline edge that takes the accent while `focused`. Put the field's
/// editor in it; the editor shows its own placeholder.
pub fn field_box(theme: &Theme, focused: bool) -> Div {
    let t = theme;
    div()
        .relative()
        .px(px(space::S10))
        .py(px(space::S4))
        .surface(t, Surface {
            radius: t.style.row_radius,
            fill: t.card,
            edge: (t.style.border_width, if focused { t.accent_fill_strong } else { t.hairline }),
            shadow: (Shadow::None, ShadowSize::Panel),
            hover: None,
        })
}

/// A list's heading (Open, History, Recent): a row tall, in the faint
/// label face, its content from the panel's gap; a button added after the
/// label sits at the right, its edge in line with the rows' hover fill.
pub fn section_header(theme: &Theme, label: &str) -> Div {
    let t = theme;
    div()
        .h(px(t.style.row_h))
        .pl(px(metrics::GAP))
        .pr(px(t.style.row_inset))
        .flex()
        .justify_between()
        .items_center()
        .font_family(t.style.font_label)
        .text_size(px(crate::theme::fonts::BODY - 1.))
        .text_color(t.text_faint)
        .child(label_text(t, label))
}

/// What a chip says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipTone {
    /// A tag (a question's topic): on a card, with a hairline edge.
    Neutral,
    /// Something the user added (an attached file): on the accent's fill.
    Accent,
}

/// A chip: a short tag in a line. Its content goes in (a label, or a name
/// through `line` and a remove button); it shortens rather than spill out.
pub fn chip(theme: &Theme, tone: ChipTone) -> Div {
    let t = theme;
    let d = div()
        .flex()
        .items_center()
        .max_w_full()
        .min_w_0()
        .gap(px(space::S6))
        .px(px(space::S6))
        .py(px(space::S2 / 2.))
        .rounded(px(t.style.small_radius))
        .text_color(t.text_muted);
    match tone {
        ChipTone::Neutral => d.bg(t.card).border(px(t.style.border_width)).border_color(t.hairline),
        ChipTone::Accent => d.bg(t.accent_fill),
    }
}

/// A check mark's shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// Several may be checked: a box with a tick.
    Check,
    /// One of a set: a round mark with a dot.
    Radio,
}

/// A checkbox or radio mark, `size` square: its edge in the accent while
/// `checked`, the tick or dot inside.
pub fn check_mark(theme: &Theme, kind: MarkKind, checked: bool, size: f32) -> Div {
    let t = theme;
    let d = div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if checked { t.accent } else { t.text_faint });
    match kind {
        MarkKind::Check => d.rounded(px((t.style.small_radius - 1.).max(0.))).when(checked, |d| {
            d.bg(t.accent_fill_strong).child(gpui::svg().data(TICK_ICON).size(px((size * 0.7).round())).text_color(t.accent))
        }),
        MarkKind::Radio => d.rounded_full().when(checked, |d| d.child(div().size(px(metrics::DOT)).rounded_full().bg(t.accent))),
    }
}

/// Lucide `check` (ISC), heavy: the tick inside a checked box.
pub const TICK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;

/// A segmented control's track (User | Project, Default | Auto | Plan):
/// the card's fill, its segments in a row (wrapping when many).
pub fn segmented(theme: &Theme) -> Div {
    div().flex().flex_wrap().p(px(theme.style.row_inset)).rounded(px(theme.style.row_radius)).bg(theme.card)
}

/// One segment of a [`segmented`] track. The one `on` is lit, its fill
/// fading in: strongly when `strong` (a value chosen), softly when not (a
/// default in force); the others take the pointer and run `on_click`.
pub fn segment(
    theme: &Theme,
    id: impl Into<ElementId>,
    on: bool,
    strong: bool,
    label: impl IntoElement,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let t = *theme;
    let id = id.into();
    let d = div().id(id.clone()).px(px(space::S10)).py(px(space::S4)).rounded(px(t.style.inner_radius())).child(label);
    if on {
        let (fill, text) = if strong { (t.accent_fill_strong, t.text) } else { (t.card_hover, t.text_muted) };
        d.text_color(text)
            .with_animation(
                ElementId::Name(format!("{id:?}-on").into()),
                gpui::Animation::new(crate::motion::FADE_IN).with_easing(crate::motion::emph_decel()),
                move |d, p| d.bg(fill.opacity(p)),
            )
            .into_any_element()
    } else {
        d.text_color(t.text_muted).cursor_pointer().hover(move |d| d.bg(t.card_hover)).on_click(on_click).into_any_element()
    }
}

/// A meter's bar, and a step slider's stops: their length and thickness.
const METER_W: f32 = 30.;
const METER_H: f32 = 4.;
const STOP_W: f32 = 10.;
const STOP_GAP: f32 = 2.;

/// A labelled bar for a percentage (context use, plan limits), in the
/// warning colour from 80 %; "–" while unknown.
pub fn meter(theme: &Theme, label: &'static str, value: Option<f64>) -> Div {
    let t = theme;
    let v = value.unwrap_or(0.).clamp(0., 100.);
    let color = if v >= 80. { t.warning } else { t.text_muted };
    div()
        .flex()
        .items_center()
        .gap(px(space::S4))
        .child(div().text_color(t.text_faint).child(label))
        .child(
            div()
                .w(px(METER_W))
                .h(px(METER_H))
                .rounded_full()
                .bg(t.card)
                .child(div().h_full().rounded_full().w(px(METER_W * v as f32 / 100.)).bg(color)),
        )
        .child(div().text_color(t.text_muted).child(match value {
            Some(v) => format!("{v:.0}\u{202f}%"),
            None => "–".into(),
        }))
}

/// A slider of `count` stops, filled up to stop `at`: pressing a stop, or
/// dragging along them, runs `on_set` with its index.
pub fn step_slider(
    theme: &Theme,
    id: &'static str,
    count: usize,
    at: Option<usize>,
    on_set: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> Div {
    let t = *theme;
    let on_set = std::rc::Rc::new(on_set);
    div().flex().items_center().gap(px(STOP_GAP)).children((0..count).map(move |i| {
        let fill = if at.is_some_and(|a| i <= a) { t.accent } else { t.card };
        let (down, drag) = (on_set.clone(), on_set.clone());
        div()
            .id((id, i))
            .py(px(space::S4))
            .cursor_pointer()
            .child(div().w(px(STOP_W)).h(px(METER_H)).rounded_full().bg(fill))
            .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| down(i, window, cx))
            .on_mouse_move(move |e: &gpui::MouseMoveEvent, window, cx| {
                if e.pressed_button == Some(gpui::MouseButton::Left) {
                    drag(i, window, cx);
                }
            })
    }))
}

/// The on/off switch's track and knob; a number stepper's buttons and field.
const TOGGLE_W: f32 = 34.;
const TOGGLE_H: f32 = 20.;
const TOGGLE_KNOB: f32 = 16.;
const STEP_BUTTON_W: f32 = 26.;
const STEP_BUTTON_H: f32 = 24.;
const NUMBER_W: f32 = 52.;

/// An on/off switch: the track in the accent while `on`, the knob sliding
/// to its side.
pub fn toggle(
    theme: &Theme,
    id: impl Into<ElementId>,
    on: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui::AnyElement {
    let t = theme;
    let id = id.into();
    let (from, to) = if on { (2., 16.) } else { (16., 2.) };
    div()
        .id(id.clone())
        .w(px(TOGGLE_W))
        .h(px(TOGGLE_H))
        .rounded_full()
        .relative()
        .cursor_pointer()
        .bg(if on { t.accent_fill_strong } else { t.card_hover })
        .border_1()
        .border_color(t.hairline)
        .on_click(on_click)
        .child(
            div()
                .absolute()
                .top(px(1.))
                .size(px(TOGGLE_KNOB))
                .rounded_full()
                .bg(if on { t.accent } else { t.text_muted })
                .with_animation(
                    ElementId::Name(format!("{id:?}-{}", if on { "on" } else { "off" }).into()),
                    gpui::Animation::new(crate::motion::RESIZE).with_easing(crate::motion::emph_decel()),
                    move |d, p| d.left(px(from + (to - from) * p - 1.)),
                ),
        )
        .into_any_element()
}

/// A click's handler, boxed.
pub type OnClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut App)>;

/// A number field with − and + beside it: `field` is its editor, its edge
/// showing while `focused`. A button with no click (the end of the range)
/// is faint and does nothing.
pub fn number_stepper(
    theme: &Theme,
    id: &str,
    field: impl IntoElement,
    focused: bool,
    on_less: Option<OnClick>,
    on_more: Option<OnClick>,
) -> Div {
    let t = *theme;
    let button = |part: &str, glyph: &'static str, click: Option<OnClick>| {
        let d = div()
            .id(ElementId::Name(format!("{id}-{part}").into()))
            .w(px(STEP_BUTTON_W))
            .h(px(STEP_BUTTON_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(t.style.inner_radius()))
            .child(glyph);
        match click {
            Some(click) => d.text_color(t.text_muted).cursor_pointer().hover(move |d| d.bg(t.card_hover).text_color(t.text)).on_click(click),
            None => d.text_color(t.text_faint),
        }
    };
    div()
        .flex()
        .items_center()
        .p(px(space::S2))
        .rounded(px(t.style.row_radius))
        .bg(t.card)
        .child(button("less", "−", on_less))
        .child(
            div()
                .w(px(NUMBER_W))
                .relative()
                .px(px(space::S6))
                .py(px(space::S2))
                .rounded(px(t.style.inner_radius()))
                .border(px(t.style.border_width))
                .border_color(if focused { t.accent_fill_strong } else { gpui::transparent_black() })
                .child(field),
        )
        .child(button("more", "+", on_more))
}

/// A surface's look: its radius, fill, edge (width, colour) and shadow.
#[derive(Clone, Copy)]
pub struct Surface {
    pub radius: f32,
    pub fill: gpui::Hsla,
    pub edge: (f32, gpui::Hsla),
    pub shadow: (Shadow, ShadowSize),
    /// The fill under the pointer, for a surface to click, bevelled (a
    /// rounded one takes it from the element's own `hover` style).
    pub hover: Option<gpui::Hsla>,
}

/// Fills, edges and shadows shaped by the style's corners. Rounded, they
/// are the element's own background, border and box shadow. Bevelled,
/// GPUI having no such corner, a first child paints them as an octagon
/// under the content (so give the surface before the children); a soft
/// shadow stays a box shadow, a hard one is the octagon offset. Content is
/// clipped square, so it keeps clear of the corners by the radius.
pub trait Shape: Styled + ParentElement + Sized {
    fn surface(self, theme: &Theme, s: Surface) -> Self {
        let (width, edge) = s.edge;
        match theme.style.corners {
            Corners::Round => self
                .rounded(px(s.radius))
                .bg(s.fill)
                .border(px(width))
                .border_color(edge)
                .shadow(shadows(theme, s.shadow.0, s.shadow.1)),
            Corners::Bevel => {
                let soft = if s.shadow.0 == Shadow::Soft { shadows(theme, Shadow::Soft, s.shadow.1) } else { Vec::new() };
                let hard = match s.shadow.0 {
                    Shadow::Hard { x, y } => Some((x, y, theme.shadow)),
                    _ => None,
                };
                self.shadow(soft).child(bevel(s, hard))
            }
        }
    }
}

impl<E: Styled + ParentElement> Shape for E {}

/// The corners of a `w` × `h` box cut `cut` deep, inset by `inset`,
/// clockwise from the top edge's left end.
pub fn octagon(w: f32, h: f32, cut: f32, inset: f32) -> [(f32, f32); 8] {
    let cut = cut.min(w / 2.).min(h / 2.).max(0.);
    // An inset line parallel to a 45° cut moves in by inset·(√2 − 1) along each edge.
    let c = (cut - inset * (std::f32::consts::SQRT_2 - 1.)).max(0.);
    let (l, t, r, b) = (inset, inset, w - inset, h - inset);
    [(l + c, t), (r - c, t), (r, t + c), (r, b - c), (r - c, b), (l + c, b), (l, b - c), (l, t + c)]
}

/// A bevelled surface's paint, filling its parent: the hard shadow, the
/// fill, then the edge.
fn bevel(s: Surface, hard: Option<(f32, f32, gpui::Hsla)>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
            let o = bounds.origin;
            let at = |p: [(f32, f32); 8], dx: f32, dy: f32| p.map(|(x, y)| o + gpui::point(px(x + dx), px(y + dy)));
            let polygon = |points: [gpui::Point<gpui::Pixels>; 8], mut builder: gpui::PathBuilder| {
                builder.add_polygon(&points, true);
                builder.build().ok()
            };
            if let Some((dx, dy, color)) = hard
                && let Some(path) = polygon(at(octagon(w, h, s.radius, 0.), dx, dy), gpui::PathBuilder::fill())
            {
                window.paint_path(path, color);
            }
            // The element's own hover style would fill it square: the
            // octagon takes the hover fill instead.
            let fill = match s.hover {
                Some(hover) if bounds.contains(&window.mouse_position()) => hover,
                _ => s.fill,
            };
            if fill.a > 0.
                && let Some(path) = polygon(at(octagon(w, h, s.radius, 0.), 0., 0.), gpui::PathBuilder::fill())
            {
                window.paint_path(path, fill);
            }
            let (width, edge) = s.edge;
            if width > 0.
                && edge.a > 0.
                && let Some(path) = polygon(at(octagon(w, h, s.radius, width / 2.), 0., 0.), gpui::PathBuilder::stroke(px(width)))
            {
                window.paint_path(path, edge);
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The surfaces that float above the window's panels.
pub trait Surfaces: Styled + ParentElement + Sized {
    /// A popover, tooltip, menu or modal: the raised fill, a hairline edge,
    /// the raised radius and shadow (frosted: Stele
    /// `architecture/raised-surfaces-are-frosted`). Give it before the children.
    fn raised(self, theme: &Theme) -> Self {
        self.raised_edged(theme, theme.hairline)
    }

    /// A raised surface whose edge is `edge` (a dragged tab's, in the accent).
    fn raised_edged(self, theme: &Theme, edge: gpui::Hsla) -> Self {
        self.surface(theme, Surface {
            radius: theme.style.raised_radius,
            fill: theme.glass_raised,
            edge: (theme.style.border_width, edge),
            shadow: (theme.style.raised_shadow, ShadowSize::Raised),
            hover: None,
        })
    }

    /// A card in a view (a subagent's, a code block, a diagram's source):
    /// the card fill, a hairline edge, the row radius.
    fn card(self, theme: &Theme) -> Self {
        self.card_waiting(theme, false)
    }

    /// A card that waits for the user while `waiting` (a permission
    /// request, questions): raised, its edge in the accent; a card once
    /// answered.
    fn card_waiting(self, theme: &Theme, waiting: bool) -> Self {
        let (fill, edge) = if waiting { (theme.glass_raised, theme.accent_fill_strong) } else { (theme.card, theme.hairline) };
        self.surface(theme, Surface {
            radius: theme.style.row_radius,
            fill,
            edge: (theme.style.border_width, edge),
            shadow: (Shadow::None, ShadowSize::Panel),
            hover: None,
        })
    }

    /// A card that opens or does a thing on a click: the pointer and the
    /// hover fill on the card's own shape.
    fn clickable_card(self, theme: &Theme) -> Self
    where
        Self: gpui::InteractiveElement,
    {
        let hover = theme.card_hover;
        let d = self.cursor_pointer().surface(theme, Surface {
            radius: theme.style.row_radius,
            fill: theme.card,
            edge: (theme.style.border_width, theme.hairline),
            shadow: (Shadow::None, ShadowSize::Panel),
            hover: Some(hover),
        });
        // Bevelled, an empty hover style still redraws the card as the
        // pointer crosses it, for its octagon to take the hover fill.
        if theme.style.corners == Corners::Round { d.hover(move |d| d.bg(hover)) } else { d.hover(|d| d) }
    }
}

impl<E: Styled + ParentElement> Surfaces for E {}

/// Lucide `plus` (ISC).
pub const PLUS_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></svg>"#;

/// A square button with one centred SVG icon. `size` is `metrics::ICON_BUTTON`
/// or `Style::icon_button_small`; the icon scales with it. `lit`: active.
pub fn icon_button(theme: &Theme, id: impl Into<ElementId>, icon: &'static [u8], size: f32, lit: bool) -> Stateful<Div> {
    let t = *theme;
    icon_button_base(theme, id, size, IconShape::Square, false)
        .when(lit, |d| d.bg(t.accent_fill))
        .child(gpui::svg().data(icon).size(px((size * metrics::ICON_SCALE).round())).text_color(if lit { t.text } else { t.text_muted }))
}

/// An icon button's outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconShape {
    /// A radius for its size (toolbars, a tab's close button).
    Square,
    /// A circle (the prompt's attach and send).
    Round,
}

/// An icon button's shell, `size` square: its content centred (an icon, a
/// glyph, a mark of one's own), the pointer, the hover fill; `primary` on
/// the accent's fill. Add the content and `on_click`.
pub fn icon_button_base(theme: &Theme, id: impl Into<ElementId>, size: f32, shape: IconShape, primary: bool) -> Stateful<Div> {
    let t = *theme;
    let d = div()
        .id(id)
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(t.text_muted);
    let d = match shape {
        IconShape::Square => d.rounded(px(t.style.row_radius.min(size / 3.))),
        IconShape::Round => d.rounded_full(),
    };
    if primary { d.bg(t.accent_fill_strong) } else { d.hover(move |d| d.bg(t.card_hover).text_color(t.text)) }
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
    panel(theme, theme.glass)
}

/// A panel filled with `fill` (the glass, or the editor's surface): the
/// `panel_border` outline, panel radius and panel shadow, and the top
/// highlight where the style has one. Flush panels are tiled, so never
/// bevelled.
pub fn panel(theme: &Theme, fill: gpui::Hsla) -> Div {
    let radius = theme.style.panel_radius;
    let mut t = *theme;
    if t.style.flush() {
        t.style.corners = Corners::Round;
    }
    div()
        .relative()
        .surface(&t, Surface {
            radius,
            fill,
            edge: (theme.style.panel_border, theme.hairline),
            shadow: (theme.style.panel_shadow, ShadowSize::Panel),
            hover: None,
        })
        .overflow_hidden()
        .when(theme.style.highlight(), |d| {
            // Top highlight: a brighter 1 px line just inside the edge.
            d.child(div().absolute().top(px(0.)).left(px(radius)).right(px(radius)).h(px(1.)).bg(theme.highlight))
        })
}

/// A tooltip that says one thing: what an icon button does.
pub struct TextTip(gpui::SharedString);

impl Render for TextTip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        div()
            .px(px(space::S8))
            .py(px(space::S4))
            .raised(&t)
            .font_family(t.style.font_ui)
            .text_size(px(crate::theme::fonts::CAPTION))
            .text_color(t.text)
            .child(self.0.clone())
    }
}

/// `.tooltip(tip("Pull"))`: a text tooltip.
pub fn tip(text: impl Into<gpui::SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| TextTip(text.clone())).into()
}

/// Lucide `chevron-right` (ISC).
const CHEVRON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m9 18 6-6-6-6"/></svg>"#;

/// A tree folder's disclosure chevron, in a column `width` wide: `turn` 0
/// points right (closed), 1 down (open); [`crate::motion::Unfold::turn`]
/// gives it in between.
pub fn disclosure(theme: &Theme, width: f32, turn: f32) -> Div {
    div().w(px(width)).flex_none().flex().items_center().child(
        gpui::svg()
            .data(CHEVRON)
            .size(px(crate::theme::fonts::MICRO))
            .text_color(theme.text_faint)
            .with_transformation(gpui::Transformation::rotate(gpui::radians(turn * std::f32::consts::FRAC_PI_2))),
    )
}

/// A tree row being shown by an unfold: fades in, settling from a little
/// above. `p` is [`crate::motion::Unfold::enter`].
pub fn entering<E: Styled>(row: E, p: f32) -> E {
    row.opacity(p).relative().top(px(-space::S4 * (1. - p)))
}

/// A grouped list's first line (Problems, References): what it holds, in
/// the faint face; content added to it follows in a row.
pub fn list_summary(theme: &Theme) -> Div {
    div()
        .h(px(theme.style.row_h))
        .px(px(metrics::GAP))
        .flex()
        .items_center()
        .gap(px(space::S8))
        .text_size(px(fonts::BODY - 1.))
        .text_color(theme.text_faint)
}

/// The chevron's column in a file group's header, and the gap after it.
const GROUP_CHEVRON: f32 = space::S10;

/// A list grouped by file under headers that fold (Problems, References):
/// which files are folded, and the motion of the last fold. A header's
/// chevron turns and the rows it shows settle in, as trees unfold.
#[derive(Default)]
pub struct FileGroups {
    folded: HashSet<PathBuf>,
    unfold: Unfold,
}

impl FileGroups {
    /// Folds or unfolds `path`'s group.
    pub fn toggle(&mut self, path: &Path, cx: &App) {
        let open = self.folded.remove(path);
        if !open {
            self.folded.insert(path.to_path_buf());
        }
        if !cx.reduce_motion() {
            self.unfold.toggled(path, open);
        }
    }

    pub fn is_open(&self, path: &Path) -> bool {
        !self.folded.contains(path)
    }

    /// Every group open again (a new search's results).
    pub fn clear(&mut self) {
        self.folded.clear();
    }

    /// A fold is moving: the view asks for another frame.
    pub fn running(&self) -> bool {
        self.unfold.running()
    }

    /// `path`'s header: its chevron, file name, folder (`shown` is the path
    /// as the list shows it) and `count`. Clicking it is the view's: call
    /// [`Self::toggle`].
    pub fn header(&self, theme: &Theme, id: impl Into<ElementId>, path: &Path, shown: &str, count: usize) -> Stateful<Div> {
        let t = theme;
        let (dir, name) = shown.rsplit_once('/').unwrap_or(("", shown));
        list_row(t, id, 0., false)
            .gap(px(space::S8))
            .child(disclosure(t, GROUP_CHEVRON, self.unfold.turn(path, self.is_open(path))))
            .child(div().flex_none().text_color(t.text).child(name.to_string()))
            .child(line(dir.to_string()).flex_1().text_color(t.text_faint))
            .child(div().flex_none().text_color(t.text_faint).child(count.to_string()))
    }

    /// A row of `path`'s open group, its content in line with the header's
    /// file name, settling in as the group opens.
    pub fn row(&self, theme: &Theme, id: impl Into<ElementId>, path: &Path) -> Stateful<Div> {
        entering(list_row(theme, id, GROUP_CHEVRON + space::S8, false).gap(px(space::S8)), self.unfold.enter_in(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_octagon_cuts_its_corners_by_the_radius() {
        let p = octagon(100., 40., 8., 0.);
        assert_eq!(p[0], (8., 0.));
        assert_eq!(p[2], (100., 8.));
        assert_eq!(p[6], (0., 32.));
        // An inset outline runs parallel to the cut, inside it.
        let q = octagon(100., 40., 8., 1.);
        assert_eq!(q[0].1, 1.);
        let along = |(x, y): (f32, f32)| x + y;
        assert!((along(q[7]) - along(q[0])).abs() < 1e-4 && along(q[0]) > along(p[0]));
        // A cut never passes the middle.
        assert_eq!(octagon(10., 6., 20., 0.)[0], (3., 0.));
    }
}
