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
/// New text (typed, pasted, streamed, written by an agent) fading in.
pub const TEXT_IN: Duration = Duration::from_millis(240);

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

    /// Advances `dt` seconds. Returns true while still moving.
    pub fn tick(&mut self, dt: f32, tau: f32) -> bool {
        let gap = self.target - self.value;
        if gap.abs() < 1e-4 {
            self.value = self.target;
            return false;
        }
        self.value += gap * (1. - (-dt / tau).exp());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
