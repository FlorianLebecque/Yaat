//! Smooth scrolling with line snapping.
//!
//! The view glides toward a target instead of jumping. Fast movement is free:
//! the target follows the input pixel for pixel. Slow movement snaps: the
//! target is the nearest whole line, so the view steps line by line, each step
//! eased. When the input stops, the view always settles on a whole line. A
//! `free` scroller (sideways, across a line) glides the same but never snaps.
//!
//! Plain numbers and `Instant`s, no GPUI, so it is tested without a window.

use std::time::{Duration, Instant};

/// How quickly the view catches up with the target: the remaining distance
/// shrinks by `e` every `TAU`. Wheel notches jump 3 lines, so they glide a
/// little longer than touchpad input, which should feel glued to the fingers.
const WHEEL_TAU: f32 = 0.055;
const PRECISE_TAU: f32 = 0.028;
/// Below this input speed (lines per second) the target snaps to lines; above
/// `FREE_SPEED` it is free. The gap between them stops flicker at the edge.
const SNAP_SPEED: f32 = 9.;
const FREE_SPEED: f32 = 14.;
/// No input for this long ends a gesture: the view settles on a line.
pub const SETTLE_AFTER: Duration = Duration::from_millis(110);
/// Inputs further apart than this start a new gesture.
const GESTURE_GAP: f32 = 0.2;

#[derive(Debug)]
pub struct SmoothScroll {
    line_h: f32,
    max: f32,
    /// What is drawn, in pixels from the top.
    pos: f32,
    /// Where the input has taken us, unsnapped.
    raw: f32,
    /// Where `pos` is heading: `raw`, or `raw` snapped to a line.
    target: f32,
    /// Lands on whole lines; false for a `free` scroller.
    lines: bool,
    snapping: bool,
    tau: f32,
    /// Smoothed input speed, lines per second.
    speed: f32,
    last_input: Option<Instant>,
    last_frame: Option<Instant>,
}

impl SmoothScroll {
    pub fn new(line_h: f32) -> Self {
        Self {
            line_h,
            max: 0.,
            pos: 0.,
            raw: 0.,
            target: 0.,
            lines: true,
            snapping: true,
            tau: WHEEL_TAU,
            speed: 0.,
            last_input: None,
            last_frame: None,
        }
    }

    /// A scroller that glides but never snaps, e.g. sideways across long
    /// lines. `step` stands in for the line height when reading input speed.
    pub fn free(step: f32) -> Self {
        Self { lines: false, ..Self::new(step) }
    }

    /// The offset to draw, in pixels from the top.
    pub fn offset(&self) -> f32 {
        self.pos
    }

    /// Where the view is heading, in pixels from the top.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Puts the view at `y` at once, e.g. to follow new output at the end.
    pub fn jump_to(&mut self, y: f32) {
        let y = y.clamp(0., self.max);
        (self.pos, self.raw, self.target) = (y, y, y);
        self.last_frame = None;
    }

    /// Jump to the top without animating, e.g. when another file opens.
    pub fn reset(&mut self) {
        *self = Self { max: self.max, lines: self.lines, ..Self::new(self.line_h) };
    }

    /// Glides so that `y` (pixels from the top) shows, with `context`
    /// pixels around it, in a view `height` tall. Lands on a whole line.
    pub fn reveal(&mut self, y: f32, height: f32, context: f32, now: Instant) {
        self.reveal_range(y - context, y + self.line_h + context, height, now);
    }

    /// Glides the least that shows `start..end` in a view `size` long (its
    /// start, if it does not fit).
    pub fn reveal_range(&mut self, start: f32, end: f32, size: f32, now: Instant) {
        let goal = if start < self.target {
            start
        } else if end > self.target + size {
            end - size
        } else {
            return;
        };
        self.raw = goal.clamp(0., self.max);
        self.target = self.snap(self.raw);
        self.tau = WHEEL_TAU;
        self.last_frame.get_or_insert(now);
    }

    /// Changes the line height (a setting changed), keeping the same line at
    /// the top.
    pub fn set_line_height(&mut self, line_h: f32) {
        if line_h <= 0. || line_h == self.line_h {
            return;
        }
        let k = line_h / self.line_h;
        self.line_h = line_h;
        self.pos *= k;
        self.raw *= k;
        self.target *= k;
        self.max *= k;
    }

    /// Land on the target at once, for reduced motion.
    pub fn finish(&mut self) {
        self.pos = self.target;
        self.last_frame = None;
    }

    /// The furthest the view may scroll, in pixels.
    pub fn max(&self) -> f32 {
        self.max
    }

    /// Sets how far the view may scroll, in pixels.
    pub fn set_max(&mut self, max: f32) {
        self.max = max.max(0.);
        self.raw = self.raw.min(self.max);
        self.target = self.target.min(self.max);
        self.pos = self.pos.min(self.max);
    }

    /// Feed one input event. `dy` is in pixels, positive scrolls down.
    /// `precise` is true for touchpads, false for wheel notches.
    pub fn scroll_by(&mut self, dy: f32, precise: bool, now: Instant) {
        let gap = self.last_input.map(|t| (now - t).as_secs_f32());
        // A fresh gesture has no history: read its first event as if it came
        // one frame after the last.
        let dt = match gap {
            Some(g) if g < GESTURE_GAP => g.max(1. / 240.),
            _ => 1. / 60.,
        };
        let instant = dy.abs() / self.line_h / dt;
        self.speed = match gap {
            Some(g) if g < GESTURE_GAP => self.speed * 0.6 + instant * 0.4,
            _ => instant,
        };
        if self.snapping && self.speed > FREE_SPEED {
            self.snapping = false;
        } else if !self.snapping && self.speed < SNAP_SPEED {
            self.snapping = true;
        }

        self.tau = if precise { PRECISE_TAU } else { WHEEL_TAU };
        self.raw = (self.raw + dy).clamp(0., self.max);
        self.target = if self.snapping { self.snap(self.raw) } else { self.raw };
        self.last_input = Some(now);
        self.last_frame.get_or_insert(now);
    }

    /// The gesture ended (touch phase ended, or no input for `SETTLE_AFTER`):
    /// land on the nearest line.
    pub fn settle(&mut self) {
        self.raw = self.snap(self.raw);
        self.target = self.raw;
        self.snapping = true;
        self.speed = 0.;
        self.last_input = None;
    }

    /// Glides to `y`, e.g. to follow output growing at the end.
    pub fn glide_to(&mut self, y: f32, now: Instant) {
        self.raw = y.clamp(0., self.max);
        self.target = self.raw;
        self.tau = WHEEL_TAU;
        self.last_frame.get_or_insert(now);
    }

    /// Move `pos` toward the target for this frame. Returns true while the
    /// view is still moving or a gesture has yet to settle, so the caller
    /// asks for another frame.
    pub fn tick(&mut self, now: Instant) -> bool {
        // Wheels and some touchpads never say a gesture ended: quiet input ends it.
        if self.last_input.is_some_and(|t| now.saturating_duration_since(t) >= SETTLE_AFTER) {
            self.settle();
            self.last_frame.get_or_insert(now);
        }
        let waiting = self.last_input.is_some();
        let Some(last) = self.last_frame else { return waiting };
        // A long frame (window hidden, debugger) must not teleport the view.
        let dt = (now - last).as_secs_f32().min(0.05);
        self.last_frame = Some(now);
        self.pos += (self.target - self.pos) * (1. - (-dt / self.tau).exp());
        if (self.target - self.pos).abs() < 0.25 {
            self.pos = self.target;
            self.last_frame = None;
            return waiting;
        }
        true
    }

    fn snap(&self, y: f32) -> f32 {
        if !self.lines {
            return y.clamp(0., self.max);
        }
        ((y / self.line_h).round() * self.line_h).clamp(0., self.max)
    }
}

#[cfg(test)]
mod tests;
