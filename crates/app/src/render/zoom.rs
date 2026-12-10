//! Zooming through diagrams, shared by the C4 tab and the agent graph: the
//! camera that maps a laid-out diagram to the screen, how one view sits
//! inside a card of another (a drill-down), the rig that glides the camera
//! and eases it through a drill-down and back, and the step a drill-down
//! returns to. It draws nothing, but runs on the design's motion tokens
//! (`yaat_ui::motion`), so it lives above `ui`, not in `crates/graph`.

use std::time::{Duration, Instant};

use yaat_graph::Rect;
use yaat_ui::motion;

pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 3.;
/// Space `Camera::fit` leaves around a diagram, on screen.
const FIT_MARGIN: f32 = 32.;
/// A drill-down zooms into the card for this long; Back zooms out of it.
pub const ZOOM_IN: Duration = Duration::from_millis(460);
pub const ZOOM_OUT: Duration = Duration::from_millis(380);
/// Any other switch of views.
pub const CROSSFADE: Duration = Duration::from_millis(220);
/// How far through a switch the view leaving has gone.
const OUT_BY: f32 = 0.6;

/// Screen = diagram × zoom + (x, y), in the canvas's own pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub x: f32,
    pub y: f32,
}

impl Camera {
    /// The whole diagram in view, centred, never past 1:1.
    pub fn fit(w: f32, h: f32, view_w: f32, view_h: f32) -> Camera {
        let zoom = ((view_w - 2. * FIT_MARGIN) / w).min((view_h - 2. * FIT_MARGIN) / h).clamp(MIN_ZOOM, 1.);
        Camera { zoom, x: (view_w - w * zoom) / 2., y: (view_h - h * zoom) / 2. }
    }

    pub fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.zoom, self.y + y * self.zoom)
    }

    pub fn rect(&self, r: Rect) -> Rect {
        let (x, y) = self.point(r.x, r.y);
        Rect { x, y, w: r.w * self.zoom, h: r.h * self.zoom }
    }

    /// Zooms by `factor`, keeping the diagram point under (ax, ay) still.
    pub fn zoom_at(&mut self, factor: f32, ax: f32, ay: f32) {
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let f = zoom / self.zoom;
        self.x = ax - (ax - self.x) * f;
        self.y = ay - (ay - self.y) * f;
        self.zoom = zoom;
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
    }

    /// The camera `f` of the way (0 to 1) toward `to`: zoom moves evenly in
    /// log scale, about the one screen point both cameras show the same
    /// diagram point at, so a zoom at the cursor stays on the cursor and a
    /// drill-down zooms into the card. Equal zooms: a straight pan.
    pub fn toward(&self, to: Camera, f: f32) -> Camera {
        let f = f.clamp(0., 1.);
        let zoom = self.zoom * (to.zoom / self.zoom).powf(f);
        if (to.zoom / self.zoom - 1.).abs() < 1e-5 {
            return Camera { zoom, x: self.x + (to.x - self.x) * f, y: self.y + (to.y - self.y) * f };
        }
        let fixed = |a: f32, b: f32| (a * to.zoom - b * self.zoom) / (to.zoom - self.zoom);
        let (sx, sy) = (fixed(self.x, to.x), fixed(self.y, to.y));
        let k = zoom / self.zoom;
        Camera { zoom, x: sx - (sx - self.x) * k, y: sy - (sy - self.y) * k }
    }

    /// Close enough to `to` that one more frame would not show.
    pub fn near(&self, to: Camera) -> bool {
        (to.zoom / self.zoom - 1.).abs() < 1e-4 && (to.x - self.x).abs() < 0.05 && (to.y - self.y).abs() < 0.05
    }
}

/// How one diagram sits inside another: `inner = outer × scale + offset`.
/// From a drill-down, the card that was clicked in the outer diagram holds
/// the whole inner diagram.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Link {
    pub scale: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Link {
    /// The outer diagram's `card` holding the inner diagram's `frame`, centred,
    /// as large as fits.
    pub fn card(card: Rect, frame: Rect) -> Link {
        let scale = (frame.w / card.w).max(frame.h / card.h);
        let (cx, cy) = (card.x + card.w / 2., card.y + card.h / 2.);
        let (fx, fy) = (frame.x + frame.w / 2., frame.y + frame.h / 2.);
        Link { scale, dx: fx - cx * scale, dy: fy - cy * scale }
    }

    /// The other way round: outer from inner.
    pub fn inverse(self) -> Link {
        Link { scale: 1. / self.scale, dx: -self.dx / self.scale, dy: -self.dy / self.scale }
    }

    /// The camera that shows the outer diagram where `inner` shows the inner one.
    pub fn outer(self, inner: Camera) -> Camera {
        Camera { zoom: inner.zoom * self.scale, x: inner.x + inner.zoom * self.dx, y: inner.y + inner.zoom * self.dy }
    }

    /// The camera that shows the inner diagram where `outer` shows the outer one.
    pub fn inner(self, outer: Camera) -> Camera {
        let zoom = outer.zoom / self.scale;
        Camera { zoom, x: outer.x - zoom * self.dx, y: outer.y - zoom * self.dy }
    }
}

/// Where a drill-down came from: the view, its resting camera, and the card
/// it went in through (`None`: not through a card, so Back crossfades).
pub struct Back<V, C> {
    pub view: V,
    pub camera: Option<Camera>,
    pub via: Option<C>,
}

/// A view switch or the first show, under way; `with` is what the view
/// draws along with it (the view leaving, a card waiting for its text).
pub struct Transition<T> {
    pub start: Instant,
    pub duration: Duration,
    /// The camera follows the transition's curve from here to the target;
    /// any pan or zoom hands it back to the glide.
    pub tween_from: Option<Camera>,
    pub with: T,
}

impl<T> Transition<T> {
    pub fn progress(&self, now: Instant) -> f32 {
        (now.saturating_duration_since(self.start).as_secs_f32() / self.duration.as_secs_f32()).min(1.)
    }
}

/// How strongly the view arriving shows, `p` of the way through a switch.
pub fn fade_in(p: f32) -> f32 {
    motion::emph_decel()(p)
}

/// How strongly the view leaving shows: gone by `OUT_BY` of the way.
pub fn fade_out(p: f32) -> f32 {
    1. - motion::emph_decel()((p / OUT_BY).min(1.))
}

/// What waits for the view leaving to go (the text of the card Back
/// shrinks into): 0 until then, 1 at the end.
pub fn after_out(p: f32) -> f32 {
    ((p - OUT_BY) / (1. - OUT_BY)).clamp(0., 1.)
}

/// A view's camera: where it comes to rest, where it is on screen, gliding
/// there, and the transition it is in.
pub struct Rig<T> {
    /// Where the camera comes to rest; `None`: fit the diagram.
    pub target: Option<Camera>,
    /// The camera on screen, gliding to `target`; `None` until first placed.
    pub cam: Option<Camera>,
    pub transition: Option<Transition<T>>,
    /// The fit `target` was last at; while it still is (no pan or zoom
    /// since), it follows the fit as the view resizes.
    fitted: Option<Camera>,
    last_frame: Option<Instant>,
}

impl<T: Default> Default for Rig<T> {
    fn default() -> Self {
        Self { target: None, cam: None, transition: None, fitted: None, last_frame: None }
    }
}

impl<T: Default> Rig<T> {
    /// Starts a transition to `target`: along its curve from `from` when
    /// given, else the camera is there at once.
    pub fn start(&mut self, from: Option<Camera>, target: Camera, duration: Duration, with: T, now: Instant) {
        self.target = Some(target);
        self.cam = Some(from.unwrap_or(target));
        self.transition = Some(Transition { start: now, duration, tween_from: from, with });
    }

    /// Forgets the camera: the next frame fits the diagram again.
    pub fn reset(&mut self) {
        self.target = None;
        self.cam = None;
    }

    /// How far the transition is (1 without one).
    pub fn progress(&self, now: Instant) -> f32 {
        self.transition.as_ref().map_or(1., |t| t.progress(now))
    }

    /// A pan or zoom takes the camera over from a running transition.
    pub fn steer(&mut self) {
        if let Some(t) = &mut self.transition {
            t.tween_from = None;
        }
    }

    /// Zooms about (ax, ay). `at_once`: input that already moves smoothly
    /// (trackpad, pinch); else the camera glides. False without a camera.
    pub fn zoom_by(&mut self, factor: f32, ax: f32, ay: f32, at_once: bool) -> bool {
        let (Some(target), Some(cam)) = (&mut self.target, &mut self.cam) else { return false };
        let before = target.zoom;
        target.zoom_at(factor, ax, ay);
        if at_once {
            cam.zoom_at(target.zoom / before, ax, ay);
        }
        self.steer();
        true
    }

    /// Pans by (dx, dy). `at_once`: a drag or a trackpad; else (wheel
    /// notches) the camera glides there. False without a camera.
    pub fn pan(&mut self, dx: f32, dy: f32, at_once: bool) -> bool {
        let (Some(target), Some(cam)) = (&mut self.target, &mut self.cam) else { return false };
        target.pan(dx, dy);
        if at_once {
            cam.pan(dx, dy);
        }
        self.steer();
        true
    }

    /// Advances the camera and the transition by one frame. `fit`: the
    /// camera that fits the diagram, `None` while there is nothing to show;
    /// the first one placed opens with `motion::OPEN`. Returns true while
    /// anything still moves.
    pub fn step(&mut self, now: Instant, fit: Option<Camera>) -> bool {
        let dt = self.last_frame.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
        if let Some(fit) = fit {
            if self.target.is_none() || (self.target == self.fitted && self.transition.is_none()) {
                self.target = Some(fit);
            }
            if self.target == Some(fit) {
                self.fitted = Some(fit);
            }
            if self.cam.is_none() {
                self.cam = self.target;
                self.transition =
                    Some(Transition { start: now, duration: motion::OPEN, tween_from: None, with: T::default() });
            }
        }
        let (Some(target), Some(cam)) = (self.target, self.cam) else {
            self.last_frame = None;
            return false;
        };
        let mut moving = false;
        let mut tweened = false;
        if let Some(t) = &self.transition {
            let p = t.progress(now);
            if let Some(from) = t.tween_from {
                self.cam = Some(from.toward(target, motion::emph_decel()(p)));
                tweened = true;
            }
            if p >= 1. {
                self.transition = None;
            } else {
                moving = true;
            }
        }
        if !tweened && cam != target {
            let next = cam.toward(target, 1. - (-dt / motion::GLIDE_TAU).exp());
            self.cam = Some(if next.near(target) { target } else { next });
            moving |= self.cam != Some(target);
        }
        self.last_frame = moving.then_some(now);
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_centres_and_never_magnifies() {
        let c = Camera::fit(1000., 500., 1064., 1000.);
        assert_eq!(c.zoom, 1.);
        assert_eq!((c.x, c.y), (32., 250.));
        let small = Camera::fit(4000., 1000., 1064., 1000.);
        assert!((small.zoom - 0.25).abs() < 1e-6);
        assert_eq!(small.point(2000., 500.), (532., 500.), "the centre stays in the centre");
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let mut c = Camera { zoom: 1., x: 10., y: 20. };
        let before = ((300. - c.x) / c.zoom, (200. - c.y) / c.zoom);
        c.zoom_at(1.5, 300., 200.);
        assert_eq!(c.zoom, 1.5);
        let after = ((300. - c.x) / c.zoom, (200. - c.y) / c.zoom);
        assert!((before.0 - after.0).abs() < 1e-4 && (before.1 - after.1).abs() < 1e-4);
        c.zoom_at(100., 0., 0.);
        assert_eq!(c.zoom, MAX_ZOOM);
    }

    /// Diagram units are screen pixels.
    const ONE: Camera = Camera { zoom: 1., x: 0., y: 0. };

    fn close(a: Camera, b: Camera) -> bool {
        (a.zoom - b.zoom).abs() < 1e-4 && (a.x - b.x).abs() < 1e-2 && (a.y - b.y).abs() < 1e-2
    }

    #[test]
    fn a_glide_ends_on_its_target_and_zooms_about_the_cursor() {
        let from = Camera { zoom: 1., x: 10., y: 20. };
        let mut to = from;
        to.zoom_at(2., 300., 200.);
        assert!(close(from.toward(to, 0.), from) && close(from.toward(to, 1.), to));
        // Halfway the zoom is the geometric mean and the cursor's point holds.
        let mid = from.toward(to, 0.5);
        assert!((mid.zoom - 2f32.sqrt()).abs() < 1e-5);
        let under = |c: Camera| ((300. - c.x) / c.zoom, (200. - c.y) / c.zoom);
        let (a, b) = (under(from), under(mid));
        assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3);
        // Same zoom: a straight pan.
        let moved = Camera { x: 110., ..from };
        assert!(close(from.toward(moved, 0.5), Camera { x: 60., ..from }));
        assert!(from.toward(moved, 1.).near(moved) && !from.near(moved));
    }

    #[test]
    fn a_link_puts_the_inner_diagram_inside_the_card() {
        let card = Rect { x: 100., y: 50., w: 320., h: 180. };
        let frame = Rect { x: -20., y: -20., w: 1640., h: 640. };
        let link = Link::card(card, frame);
        // The frame is as wide as the card (the narrower fit), centred in it.
        assert!((link.scale - 1640. / 320.).abs() < 1e-5);
        let outer = Camera { zoom: 0.5, x: 7., y: 9. };
        let inner = link.inner(outer);
        let on_screen = inner.rect(frame);
        let card_on_screen = outer.rect(card);
        assert!((on_screen.w - card_on_screen.w).abs() < 1e-3);
        assert!((on_screen.x - card_on_screen.x).abs() < 1e-3);
        assert!(((on_screen.y + on_screen.h / 2.) - (card_on_screen.y + card_on_screen.h / 2.)).abs() < 1e-3);
        assert!(close(link.outer(inner), outer));
        let back = link.inverse();
        assert!(close(back.inner(inner), outer) && close(back.outer(outer), inner));
    }

    #[test]
    fn a_drill_down_tweens_from_the_card_to_its_rest() {
        let card = Rect { x: 100., y: 50., w: 200., h: 100. };
        let frame = Rect { x: 0., y: 0., w: 800., h: 400. };
        let link = Link::card(card, frame);
        let mut rig: Rig<()> = Rig::default();
        let t0 = Instant::now();
        rig.start(Some(link.inner(ONE)), ONE, ZOOM_IN, (), t0);
        // At the start the inner view fills the card exactly.
        rig.step(t0, None);
        let r = rig.cam.unwrap().rect(frame);
        assert!((r.x - card.x).abs() < 1e-3 && (r.w - card.w).abs() < 1e-3);
        assert!(rig.step(t0 + ZOOM_IN / 2, None), "still moving halfway");
        assert!(!rig.step(t0 + ZOOM_IN, None), "done at the end");
        assert!(rig.transition.is_none() && close(rig.cam.unwrap(), ONE));
    }

    #[test]
    fn a_pan_hands_the_camera_back_to_the_glide() {
        let mut rig: Rig<()> = Rig::default();
        rig.start(Some(Camera { zoom: 2., x: 0., y: 0. }), ONE, ZOOM_OUT, (), Instant::now());
        assert!(rig.pan(10., 0., true));
        assert!(rig.transition.as_ref().unwrap().tween_from.is_none());
        assert_eq!(rig.target, Some(Camera { x: 10., ..ONE }));
        // Without a camera there is nothing to move.
        assert!(!Rig::<()>::default().zoom_by(2., 0., 0., false));
    }

    #[test]
    fn the_first_frame_fits_and_opens() {
        let mut rig: Rig<()> = Rig::default();
        let t0 = Instant::now();
        assert!(!rig.step(t0, None), "nothing to show yet");
        let fit = Camera::fit(100., 100., 400., 400.);
        assert!(rig.step(t0, Some(fit)));
        assert_eq!((rig.target, rig.cam), (Some(fit), Some(fit)));
        assert_eq!(rig.transition.as_ref().unwrap().duration, motion::OPEN);
    }

    #[test]
    fn a_resized_view_refits_until_the_camera_is_moved() {
        let mut rig: Rig<()> = Rig::default();
        let t0 = Instant::now();
        rig.step(t0, Some(Camera::fit(100., 100., 400., 400.)));
        rig.transition = None;
        let wider = Camera::fit(100., 100., 800., 400.);
        rig.step(t0, Some(wider));
        assert_eq!(rig.target, Some(wider));
        rig.zoom_by(2., 0., 0., true);
        let moved = rig.target;
        rig.step(t0, Some(Camera::fit(100., 100., 400., 400.)));
        assert_eq!(rig.target, moved, "a zoomed camera stays where it was put");
    }

    #[test]
    fn the_view_leaving_is_gone_before_the_card_text_returns() {
        assert!(fade_in(0.) < 1e-3 && fade_out(0.) > 1. - 1e-3 && after_out(0.) == 0.);
        assert!(fade_out(OUT_BY).abs() < 1e-3 && after_out(OUT_BY) == 0.);
        assert!((fade_in(1.) - 1.).abs() < 1e-3 && after_out(1.) == 1.);
    }
}
