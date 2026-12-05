//! The scroll bar every scrolling view shows (Stele
//! `architecture/ui-patterns-are-primitives`): a thumb sized and placed from
//! the view's offset and the view and content sizes, over the view's edge.
//! It shows whenever the content overflows, so the view always says where it
//! is; it widens and brightens under the pointer and while dragged. Dragging
//! the thumb follows the pointer anywhere in the window; a click on the track
//! glides there. It records what was asked and the owner's scroller applies
//! it on its next frame (`apply`), so owners only draw it.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    AnyElement, App, Bounds, ElementId, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Window, canvas, div, prelude::*, px,
};

/// Something to find along the content (a change, a problem), marked on the
/// track where it lies: `start..end` in content units, like the offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BarMark {
    pub start: f32,
    pub end: f32,
    pub color: Hsla,
}

/// A mark's shortest length on the track.
const MARK_MIN: f32 = 2.;

use crate::{Theme, scroll::SmoothScroll};

/// The thumb never gets shorter than this.
const MIN_THUMB: f32 = 24.;
/// The band along the edge that takes the pointer.
const HIT: f32 = 12.;
/// The thumb's thickness at rest and under the pointer.
const THIN: f32 = 4.;
const WIDE: f32 = 8.;
/// Its distance from the view's edge.
const INSET: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

/// Where the user asked the view to go, as a scroll offset.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Request {
    /// Follow the pointer (a drag).
    Jump(f32),
    /// Glide there (a click on the track).
    Glide(f32),
}

#[derive(Default)]
struct State {
    /// The bar's bounds last frame, in window coordinates.
    bounds: Cell<Option<Bounds<Pixels>>>,
    /// A drag under way: where the pointer and the offset were when it began.
    drag: Cell<Option<(f32, f32)>>,
    request: Cell<Option<Request>>,
}

/// One scroll bar of a view. Cheap to clone; clones share the bar.
#[derive(Clone)]
pub struct ScrollBar {
    axis: Axis,
    state: Rc<State>,
}

/// The thumb's start and length along a track `view` long, for content
/// `content` long scrolled to `offset`.
fn thumb(offset: f32, view: f32, content: f32) -> (f32, f32) {
    let len = (view * view / content).clamp(MIN_THUMB.min(view), view);
    let max = (content - view).max(1.);
    let start = (offset / max).clamp(0., 1.) * (view - len);
    (start, len)
}

/// The offset that puts the thumb's start at `start` along the track.
fn offset_at(start: f32, view: f32, content: f32) -> f32 {
    let (_, len) = thumb(0., view, content);
    let travel = (view - len).max(1.);
    (start / travel).clamp(0., 1.) * (content - view).max(0.)
}

impl ScrollBar {
    pub fn new(axis: Axis) -> Self {
        Self { axis, state: Rc::default() }
    }

    pub fn vertical() -> Self {
        Self::new(Axis::Vertical)
    }

    pub fn horizontal() -> Self {
        Self::new(Axis::Horizontal)
    }

    /// Applies what the user asked since the last frame. Call before the
    /// scroller's `tick`; true when the view moves.
    pub fn apply(&self, scroll: &mut SmoothScroll) -> bool {
        match self.state.request.take() {
            Some(Request::Jump(y)) => scroll.jump_to(y),
            Some(Request::Glide(y)) => scroll.glide_to(y, Instant::now()),
            None => return false,
        }
        true
    }

    /// Whether a drag is under way (the owner keeps the bar lit and its
    /// view still).
    pub fn dragging(&self) -> bool {
        self.state.drag.get().is_some()
    }

    fn along(&self, p: gpui::Point<Pixels>) -> f32 {
        match self.axis {
            Axis::Vertical => p.y.as_f32(),
            Axis::Horizontal => p.x.as_f32(),
        }
    }

    /// The bar over the view's edge (right, or bottom), to add as the last
    /// child of a `relative` view: `offset`, `view` and `content` along the
    /// axis. Nothing when the content fits.
    pub fn render(&self, id: impl Into<ElementId>, theme: &Theme, offset: f32, view: f32, content: f32) -> Option<AnyElement> {
        self.render_marked(id, theme, offset, view, content, &[])
    }

    /// `render`, with `marks` drawn along the track under the thumb: where
    /// they lie in the whole content, so the bar is also its overview.
    pub fn render_marked(
        &self,
        id: impl Into<ElementId>,
        theme: &Theme,
        offset: f32,
        view: f32,
        content: f32,
        marks: &[BarMark],
    ) -> Option<AnyElement> {
        if content <= view + 0.5 || view <= 0. {
            return None;
        }
        let axis_marks = marks.iter().map(|m| {
            let at = m.start / content * view;
            let len = ((m.end - m.start) / content * view).max(MARK_MIN);
            let d = div().absolute().bg(m.color.opacity(0.85));
            match self.axis {
                Axis::Vertical => d.top(px(at)).h(px(len)).right(px(INSET)).w(px(WIDE)),
                Axis::Horizontal => d.left(px(at)).w(px(len)).bottom(px(INSET)).h(px(WIDE)),
            }
        });
        let axis_marks: Vec<_> = axis_marks.collect();
        let t = theme;
        let (start, len) = thumb(offset, view, content);
        let dragging = self.dragging();
        let state = self.state.clone();
        let axis = self.axis;
        let group: gpui::SharedString = format!("scroll-bar-{:?}", self.axis).into();
        let rest = t.text_faint.opacity(0.45);
        let lit = t.text_muted.opacity(0.75);
        // The thumb, along the far edge of the band.
        let thumb_el = {
            let d = div().absolute().rounded_full().bg(if dragging { lit } else { rest });
            let d = match axis {
                Axis::Vertical => d.top(px(start)).h(px(len)).right(px(INSET)).w(px(if dragging { WIDE } else { THIN })),
                Axis::Horizontal => d.left(px(start)).w(px(len)).bottom(px(INSET)).h(px(if dragging { WIDE } else { THIN })),
            };
            d.group_hover(group.clone(), move |s| match axis {
                Axis::Vertical => s.w(px(WIDE)).bg(lit),
                Axis::Horizontal => s.h(px(WIDE)).bg(lit),
            })
        };
        // Pointer moves and the release are heard window-wide while dragging.
        let listen = {
            let state = state.clone();
            let bar = self.clone();
            canvas(
                move |b, _, _| state.bounds.set(Some(b)),
                move |_, _, window, _| {
                    if bar.state.drag.get().is_none() {
                        return;
                    }
                    let drag = bar.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, _, window, _| {
                        let (Some((from, at)), Some(b)) = (drag.state.drag.get(), drag.state.bounds.get()) else { return };
                        let track = match drag.axis {
                            Axis::Vertical => b.size.height.as_f32(),
                            Axis::Horizontal => b.size.width.as_f32(),
                        };
                        let (thumb_start, _) = thumb(at, track, content);
                        let start = thumb_start + drag.along(e.position) - from;
                        drag.state.request.set(Some(Request::Jump(offset_at(start, track, content))));
                        window.refresh();
                    });
                    let end = bar.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                        if end.state.drag.take().is_some() {
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let down = {
            let bar = self.clone();
            move |e: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                let Some(b) = bar.state.bounds.get() else { return };
                let origin = match bar.axis {
                    Axis::Vertical => b.origin.y.as_f32(),
                    Axis::Horizontal => b.origin.x.as_f32(),
                };
                let p = bar.along(e.position) - origin;
                if p >= start && p <= start + len {
                    bar.state.drag.set(Some((bar.along(e.position), offset)));
                } else {
                    // The thumb's middle goes where the track was clicked.
                    bar.state.request.set(Some(Request::Glide(offset_at(p - len / 2., view, content))));
                }
                window.refresh();
            }
        };
        let band = div().id(id).group(group).absolute().occlude().cursor_default();
        let band = match axis {
            Axis::Vertical => band.top_0().bottom_0().right_0().w(px(HIT)),
            Axis::Horizontal => band.left_0().right_0().bottom_0().h(px(HIT)),
        };
        Some(band.child(listen).children(axis_marks).child(thumb_el).on_mouse_down(MouseButton::Left, down).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_the_view_s_share_and_place() {
        // A view a quarter of the content: a quarter-long thumb.
        assert_eq!(thumb(0., 100., 400.), (0., 25.));
        // Scrolled to the end: the thumb at the end of the track.
        assert_eq!(thumb(300., 100., 400.), (75., 25.));
        // Halfway.
        assert_eq!(thumb(150., 100., 400.), (37.5, 25.));
        // A long content keeps a thumb the pointer can take.
        assert_eq!(thumb(0., 100., 100_000.).1, MIN_THUMB);
    }

    #[test]
    fn dragging_the_thumb_maps_back_to_the_offset() {
        for offset in [0., 120., 300.] {
            let (start, _) = thumb(offset, 100., 400.);
            assert!((offset_at(start, 100., 400.) - offset).abs() < 0.01);
        }
        // Past the track's ends: clamped.
        assert_eq!(offset_at(-50., 100., 400.), 0.);
        assert_eq!(offset_at(500., 100., 400.), 300.);
    }
}
