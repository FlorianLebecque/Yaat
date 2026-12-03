//! How every graph edge is painted (Mermaid flowcharts, the C4 tab, the agent
//! graph): a `scroll-graph` spline and its arrowhead. `at` maps a diagram
//! point to the window, so each caller keeps its own origin and camera.

use gpui::{Hsla, PathBuilder, Pixels, Point, Window, px};

pub struct Stroke {
    pub width: f32,
    pub color: Hsla,
    /// Dash and gap, in pixels; `None` for a solid line.
    pub dash: Option<[f32; 2]>,
}

/// A cubic Bézier chain (the start, then three points per segment), then a
/// straight piece to `to` when given.
pub fn spline(points: &[(f32, f32)], to: Option<(f32, f32)>, stroke: &Stroke, at: &dyn Fn(f32, f32) -> Point<Pixels>, window: &mut Window) {
    let Some(&(x, y)) = points.first() else { return };
    let mut p = PathBuilder::stroke(px(stroke.width));
    if let Some(dash) = stroke.dash {
        p = p.dash_array(&dash.map(px));
    }
    p.move_to(at(x, y));
    for c in points[1..].chunks_exact(3) {
        // GPUI takes the end point first, then the two controls.
        p.cubic_bezier_to(at(c[2].0, c[2].1), at(c[0].0, c[0].1), at(c[1].0, c[1].1));
    }
    if let Some((x, y)) = to {
        p.line_to(at(x, y));
    }
    if let Ok(path) = p.build() {
        window.paint_path(path, stroke.color);
    }
}

/// An arrowhead's corners: the tip, then the two back corners, `len` behind
/// it along `from` → `tip`, `spread × len` to each side.
pub fn arrow(from: (f32, f32), tip: (f32, f32), len: f32, spread: f32) -> [(f32, f32); 3] {
    let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
    let d = (dx * dx + dy * dy).sqrt().max(0.01);
    let (ux, uy) = (dx / d, dy / d);
    let (bx, by) = (tip.0 - ux * len, tip.1 - uy * len);
    let (wx, wy) = (-uy * len * spread, ux * len * spread);
    [tip, (bx + wx, by + wy), (bx - wx, by - wy)]
}

/// A filled arrowhead at `tip`, pointing away from `from`.
pub fn arrowhead(
    from: (f32, f32),
    tip: (f32, f32),
    len: f32,
    spread: f32,
    color: Hsla,
    at: &dyn Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
) {
    let [a, b, c] = arrow(from, tip, len, spread);
    let mut p = PathBuilder::fill();
    p.move_to(at(a.0, a.1));
    p.line_to(at(b.0, b.1));
    p.line_to(at(c.0, c.1));
    p.close();
    if let Ok(path) = p.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::arrow;

    #[test]
    fn arrow_points_back_along_the_edge() {
        assert_eq!(arrow((0., 0.), (10., 0.), 4., 0.5), [(10., 0.), (6., 2.), (6., -2.)]);
    }
}
