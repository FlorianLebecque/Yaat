//! Motion tokens from the shared Interfaces design: decelerate in, exit at about
//! 60 % of the enter time, never overshoot, never loop.

use std::time::Duration;

/// A CSS-style cubic bezier easing through (0,0), (x1,y1), (x2,y2), (1,1).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 + Clone {
    move |t: f32| {
        let t = t.clamp(0., 1.);
        let bez = |p1: f32, p2: f32, s: f32| {
            let u = 1. - s;
            3. * u * u * s * p1 + 3. * u * s * s * p2 + s * s * s
        };
        // Solve x(s) = t by bisection; x is monotonic for x1, x2 in [0, 1].
        let (mut lo, mut hi) = (0f32, 1f32);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.;
            if bez(x1, x2, mid) < t { lo = mid } else { hi = mid }
        }
        bez(y1, y2, (lo + hi) / 2.)
    }
}

/// Enters, opens, resizes.
pub fn emph_decel() -> impl Fn(f32) -> f32 + Clone {
    cubic_bezier(0.05, 0.7, 0.1, 1.)
}
/// Exits, closes.
pub fn emph_accel() -> impl Fn(f32) -> f32 + Clone {
    cubic_bezier(0.3, 0., 0.8, 0.15)
}
/// Reflow.
pub fn standard() -> impl Fn(f32) -> f32 + Clone {
    cubic_bezier(0.2, 0., 0., 1.)
}

pub const OPEN: Duration = Duration::from_millis(260);
pub const CLOSE: Duration = Duration::from_millis(150);
pub const FADE_IN: Duration = Duration::from_millis(140);
pub const FADE_OUT: Duration = Duration::from_millis(100);
pub const RESIZE: Duration = Duration::from_millis(220);
/// Light to dark and back: every colour crossfades, on `standard`.
pub const THEME: Duration = Duration::from_millis(320);
/// New text (typed, pasted, streamed, written by an agent) fading in.
pub const TEXT_IN: Duration = Duration::from_millis(200);
/// Deleted text fading out as its gap closes: about 60 % of `TEXT_IN`.
pub const TEXT_OUT: Duration = Duration::from_millis(120);
/// Each character of an edit starts this long after the one before it: a
/// paste types in, a cut line erases from its end, like held keys.
pub const TEXT_STAGGER: Duration = Duration::from_millis(12);
/// The most an edit's characters are spread over, so a big paste is not slow.
pub const TEXT_STAGGER_MAX: Duration = Duration::from_millis(280);

/// How long layout moves take to settle: the remaining distance shrinks by
/// `e` every `GLIDE_TAU` seconds, so a move is visually done in about 3 TAU.
/// Exponential approach decelerates and never overshoots, like emphDecel.
pub const GLIDE_TAU: f32 = 0.06;

/// The caret's glide: quicker than layout, so typing never trails.
pub const CARET_TAU: f32 = 0.03;

/// A value that eases toward a target, frame by frame. For things whose
/// target can change mid-flight (pane rects, tab slots), where a fixed-length
/// `Animation` would restart and stutter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    pub value: f32,
    pub target: f32,
}

impl Glide {
    pub fn new(value: f32) -> Self {
        Self { value, target: value }
    }

    pub fn from_to(from: f32, to: f32) -> Self {
        Self { value: from, target: to }
    }

    pub fn snap(&mut self) {
        self.value = self.target;
    }

    /// Advances `dt` seconds. Returns true while still moving. It lands when
    /// the gap is negligible, or when a step no longer moves the value: on
    /// coordinates in the hundreds, an `f32` step can round to nothing while
    /// the gap is still above the threshold.
    pub fn tick(&mut self, dt: f32, tau: f32) -> bool {
        let gap = self.target - self.value;
        let next = self.value + gap * (1. - (-dt / tau).exp());
        if gap.abs() < 1e-4 || (dt > 0. && next == self.value) {
            self.value = self.target;
            return false;
        }
        self.value = next;
        true
    }
}

/// A caret's x/y glide toward `to`, `tau` per axis. It lands at once when
/// `snap` (motion off), and jumps when farther than `far` vertically (the
/// scroll glide carries it). Returns true while still moving.
pub fn glide_caret(g: &mut [Glide; 2], to: (f32, f32), dt: f32, tau: f32, far: f32, snap: bool) -> bool {
    if snap || (g[1].value - to.1).abs() > far {
        *g = [Glide::new(to.0), Glide::new(to.1)];
    }
    g[0].target = to.0;
    g[1].target = to.1;
    g[0].tick(dt, tau) | g[1].tick(dt, tau)
}

/// Text that arrives in bursts (a streamed reply) shown at an even pace:
/// how much is shown chases how much has arrived, and the last stretch
/// before the edge fades, so words surface instead of popping in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reveal {
    /// Where the fading edge is, in bytes, fractional between frames. It
    /// runs `REVEAL_EDGE` past the text so the tail settles to solid.
    pub shown: f32,
}

/// The shown part closes its gap to the arrived text by `e` every this many seconds...
const REVEAL_TAU: f32 = 0.18;
/// ...but never slower than this many bytes a second, so the end does not crawl.
const REVEAL_MIN_RATE: f32 = 240.;
/// Bytes over which the leading edge fades from transparent to solid.
pub const REVEAL_EDGE: usize = 40;

impl Reveal {
    /// Advances `dt` seconds toward `len` bytes. Returns true while catching up.
    pub fn advance(&mut self, len: usize, dt: f32) -> bool {
        let len = (len + REVEAL_EDGE) as f32;
        if self.shown >= len {
            self.shown = len;
            return false;
        }
        let gap = len - self.shown;
        let step = (gap * (1. - (-dt / REVEAL_TAU).exp())).max(REVEAL_MIN_RATE * dt);
        self.shown = (self.shown + step).min(len);
        self.shown < len
    }

    /// How faded the byte at `at` is: 0 solid, 1 hidden.
    pub fn fade_at(&self, at: usize) -> f32 {
        let start = self.shown - REVEAL_EDGE as f32;
        ((at as f32 - start) / REVEAL_EDGE as f32).clamp(0., 1.)
    }

    pub fn finish(&mut self, len: usize) {
        self.shown = (len + REVEAL_EDGE) as f32;
    }

    /// How faded each part of `text` is (0: solid, 1: hidden), as byte
    /// ranges on char boundaries, for the parts that are not solid.
    pub fn fades(&self, text: &str) -> Vec<(std::ops::Range<usize>, f32)> {
        let start = (self.shown as usize).saturating_sub(REVEAL_EDGE);
        let edge = (self.shown as usize).min(text.len());
        let mut out = Vec::new();
        // Steps through the edge a few bytes at a time.
        let mut at = floor_char(text, start);
        while at < edge {
            let next = floor_char(text, (at + 4).min(edge)).max(ceil_char(text, at + 1)).min(text.len());
            let mid = (at + next) as f32 / 2.;
            let fade = ((mid - start as f32) / REVEAL_EDGE as f32).clamp(0., 1.);
            if fade > 0.02 {
                out.push((at..next, fade));
            }
            at = next;
        }
        let edge = ceil_char(text, edge.max(at));
        if edge < text.len() {
            out.push((edge..text.len(), 1.));
        }
        out
    }
}

fn floor_char(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_char(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reveal_catches_up_and_fades_its_edge() {
        let mut r = Reveal::default();
        let mut frames = 0;
        while r.advance(1000, 1. / 60.) {
            frames += 1;
            assert!(frames < 120, "a long block shows within two seconds");
        }
        assert_eq!(r.shown, (1000 + REVEAL_EDGE) as f32);

        // A short burst shows at once-ish, but not in one frame.
        let mut r = Reveal::default();
        assert!(r.advance(30, 1. / 60.));

        let text = "héllo wörld, this is a reply that streams in";
        let r = Reveal { shown: 20. };
        let fades = r.fades(text);
        assert!(fades.iter().all(|(range, _)| text.is_char_boundary(range.start) && text.is_char_boundary(range.end)));
        let (last, hidden) = fades.last().unwrap().clone();
        assert_eq!((last.end, hidden), (text.len(), 1.), "the unrevealed rest is hidden");
        let edge: Vec<f32> = fades.iter().map(|(_, f)| *f).collect();
        assert!(edge.windows(2).all(|w| w[0] <= w[1]), "fades deepen toward the edge: {edge:?}");
        assert!(Reveal { shown: 100. }.fades(text).is_empty(), "all shown: nothing fades");
    }

    #[test]
    fn glide_settles_without_overshoot() {
        let mut g = Glide::from_to(0., 1.);
        let mut frames = 0;
        while g.tick(1. / 120., GLIDE_TAU) {
            assert!(g.value <= 1.);
            frames += 1;
        }
        assert_eq!(g.value, 1.);
        assert!(frames < 120, "settles within a second, took {frames}");
    }

    #[test]
    fn caret_glides_near_and_jumps_far() {
        let mut g = [Glide::new(0.), Glide::new(0.)];
        assert!(glide_caret(&mut g, (10., 20.), 1. / 120., CARET_TAU, 100., false));
        assert!(g[0].value > 0. && g[0].value < 10., "part way");
        assert!(!glide_caret(&mut g, (10., 500.), 1. / 120., CARET_TAU, 100., false), "far: lands at once");
        assert_eq!((g[0].value, g[1].value), (10., 500.));
        assert!(!glide_caret(&mut g, (0., 490.), 1. / 120., CARET_TAU, 100., true), "motion off");
        assert_eq!((g[0].value, g[1].value), (0., 490.));
    }

    #[test]
    fn endpoints_and_monotonic() {
        let curves: [Box<dyn Fn(f32) -> f32>; 3] =
            [Box::new(emph_decel()), Box::new(emph_accel()), Box::new(standard())];
        for f in curves.iter() {
            assert!(f(0.).abs() < 1e-3);
            assert!((f(1.) - 1.).abs() < 1e-3);
            let mut prev = 0.;
            for i in 0..=100 {
                let v = f(i as f32 / 100.);
                assert!(v + 1e-4 >= prev && v <= 1.0001, "overshoot or reversal");
                prev = v;
            }
        }
    }

    #[test]
    fn glide_lands_at_large_coordinates() {
        // Near 4000 f32 values are ~5e-4 apart, above the 1e-4 threshold: the
        // last step of a 60 Hz glide rounds to nothing.
        let mut g = Glide::from_to(3000., 4000.);
        let frames = (0..10_000).take_while(|_| g.tick(1. / 60., GLIDE_TAU)).count();
        assert!(frames < 10_000, "never landed");
        assert_eq!(g.value, 4000.);
        // A first frame of no time does not land it.
        let mut g = Glide::from_to(0., 900.);
        assert!(g.tick(0., GLIDE_TAU));
        assert_eq!(g.value, 0.);
    }
}


/// How things that appear come in: one fade (emphDecel, `FADE_IN`), with
/// or without a short rise, for every view (Stele
/// `architecture/ui-patterns-are-primitives`).
pub trait Enter: gpui::IntoElement + gpui::Styled + Sized + 'static {
    /// Fades in.
    fn fade_in(self, id: impl Into<gpui::ElementId>) -> gpui::AnimationElement<Self> {
        use gpui::AnimationExt as _;
        self.with_animation(id, gpui::Animation::new(FADE_IN).with_easing(emph_decel()), |d, p| d.opacity(p))
    }

    /// Fades in, settling from `by` pixels below.
    fn rise_in(self, id: impl Into<gpui::ElementId>, by: f32) -> gpui::AnimationElement<Self> {
        use gpui::AnimationExt as _;
        self.with_animation(id, gpui::Animation::new(FADE_IN).with_easing(emph_decel()), move |d, p| {
            d.opacity(p).mt(gpui::px(by * (1. - p)))
        })
    }
}

impl<E: gpui::IntoElement + gpui::Styled + 'static> Enter for E {}

/// A tree's last fold or unfold, for its motion: the folder's chevron turns
/// and the rows it shows settle in from above (`OPEN` on emphDecel). Rows a
/// fold hides leave at once; the chevron turns back (`CLOSE`). Trees keyed
/// by path (files, projects) record each toggle with [`Unfold::toggled`].
#[derive(Default)]
pub struct Unfold {
    last: Option<(std::path::PathBuf, bool, std::time::Instant)>,
}

impl Unfold {
    /// `path` was opened (or closed) now. Skip it under reduced motion.
    pub fn toggled(&mut self, path: &std::path::Path, open: bool) {
        self.last = Some((path.to_path_buf(), open, std::time::Instant::now()));
    }

    /// The last toggle's eased progress, if it is `path` (or, with `under`,
    /// an ancestor of it) and still running.
    fn progress(&self, path: &std::path::Path, under: bool) -> Option<(bool, f32)> {
        let (at, open, since) = self.last.as_ref()?;
        let hit = if under { path != at && path.starts_with(at) } else { path == at };
        let len = if *open { OPEN } else { CLOSE };
        let t = since.elapsed().as_secs_f32() / len.as_secs_f32();
        (hit && t < 1.).then(|| (*open, emph_decel()(t)))
    }

    /// The chevron of `path`, which is `open`: 0 pointing right, 1 down.
    pub fn turn(&self, path: &std::path::Path, open: bool) -> f32 {
        match self.progress(path, false) {
            Some((true, p)) => p,
            Some((false, p)) => 1. - p,
            None => f32::from(u8::from(open)),
        }
    }

    /// How far a row at `path` has come in (0 just shown, 1 at rest).
    pub fn enter(&self, path: &std::path::Path) -> f32 {
        match self.progress(path, true) {
            Some((true, p)) => p,
            _ => 1.,
        }
    }

    /// How far the rows inside `folder` have come in (0 just shown, 1 at
    /// rest), for lists whose rows are not paths of their own.
    pub fn enter_in(&self, folder: &std::path::Path) -> f32 {
        match self.progress(folder, false) {
            Some((true, p)) => p,
            _ => 1.,
        }
    }

    /// Something is moving: the view asks for another frame.
    pub fn running(&self) -> bool {
        self.last.as_ref().is_some_and(|(_, open, since)| since.elapsed() < if *open { OPEN } else { CLOSE })
    }
}

#[cfg(test)]
mod unfold_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn unfold_moves_the_toggled_folder_and_its_rows_only() {
        let mut u = Unfold::default();
        assert_eq!(u.turn(Path::new("/a"), true), 1.);
        u.toggled(Path::new("/a"), true);
        assert!(u.running());
        assert!(u.turn(Path::new("/a"), true) < 0.5);
        assert!(u.enter(Path::new("/a/b")) < 0.5);
        assert_eq!(u.enter(Path::new("/a")), 1.);
        assert_eq!(u.enter(Path::new("/ab")), 1.);
        assert_eq!(u.turn(Path::new("/c"), false), 0.);
        u.toggled(Path::new("/a"), false);
        assert!(u.turn(Path::new("/a"), false) > 0.5);
        assert_eq!(u.enter(Path::new("/a/b")), 1.);
    }
}
