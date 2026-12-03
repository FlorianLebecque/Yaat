//! What the C4 tab paints: the camera that maps the laid-out diagram to the
//! screen, LikeC4's colour names in Scroll's palette, node shapes and edge
//! splines. Text is not painted here; the tab lays it out as elements over
//! the canvas.

use gpui::{BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, Rgba, Window, point, px, quad, size};
use scroll_c4::{layout::Rect, parse::Style};

pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 3.;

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
        let margin = 32.;
        let zoom = ((view_w - 2. * margin) / w).min((view_h - 2. * margin) / h).clamp(MIN_ZOOM, 1.);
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
}

fn rgb(hex: u32, a: f32) -> Hsla {
    Hsla::from(Rgba { r: ((hex >> 16) & 0xff) as f32 / 255., g: ((hex >> 8) & 0xff) as f32 / 255., b: (hex & 0xff) as f32 / 255., a })
}

fn parse_hex(s: &str) -> Option<u32> {
    let s = s.strip_prefix('#')?;
    match s.len() {
        6 => u32::from_str_radix(s, 16).ok(),
        3 => {
            let v = u32::from_str_radix(s, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
            Some((r * 17) << 16 | (g * 17) << 8 | b * 17)
        }
        _ => None,
    }
}

/// A LikeC4 colour name (or a `color name #hex` from the specification, or
/// a hex value) as a soft pastel that sits with Scroll's accent; `primary`
/// is the accent itself.
pub fn color(name: Option<&str>, custom: &[(String, String)], default: &str) -> Hsla {
    let name = name.unwrap_or(default);
    if let Some(hex) = custom.iter().find(|(n, _)| n == name).and_then(|(_, v)| parse_hex(v)).or_else(|| parse_hex(name)) {
        return rgb(hex, 1.);
    }
    let hex = match name {
        "primary" => 0xb4c5ff,
        "blue" => 0x8fb4ff,
        "secondary" | "sky" => 0x8fd3ff,
        "indigo" => 0xa9a6ff,
        "green" => 0x9fd98c,
        "amber" => 0xe6c07b,
        "red" => 0xf29e9e,
        "slate" => 0x94a3b8,
        "muted" => 0x8a909b,
        _ => 0xa2a8b2, // gray, and names Scroll does not know
    };
    rgb(hex, 1.)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Rect,
    Person,
    Storage,
    Queue,
    Browser,
    Mobile,
    Component,
}

impl Shape {
    pub fn of(style: &Style) -> Shape {
        match style.shape.as_deref() {
            Some("person") => Shape::Person,
            Some("storage" | "cylinder") => Shape::Storage,
            Some("queue") => Shape::Queue,
            Some("browser") => Shape::Browser,
            Some("mobile") => Shape::Mobile,
            Some("component") => Shape::Component,
            _ => Shape::Rect,
        }
    }

    /// Extra space the shape takes at the top (a head, a lid), in diagram
    /// units: text starts below it.
    pub fn top_inset(self) -> f32 {
        match self {
            Shape::Storage => 22.,
            Shape::Browser => 22.,
            _ => 0.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Solid,
    Dashed,
    Dotted,
}

impl Line {
    /// LikeC4 draws relations dashed unless told otherwise.
    pub fn of(style: &Style) -> Line {
        match style.line.as_deref() {
            Some("solid") => Line::Solid,
            Some("dotted") => Line::Dotted,
            _ => Line::Dashed,
        }
    }
}

pub struct NodeDraw {
    /// On screen, relative to the canvas.
    pub rect: Rect,
    pub shape: Shape,
    pub color: Hsla,
    pub compound: bool,
    /// Fill strength of a box around nested nodes.
    pub compound_alpha: f32,
    pub hovered: bool,
}

pub struct EdgeDraw {
    pub points: Vec<(f32, f32)>,
    pub tip: Option<(f32, f32)>,
    pub color: Hsla,
    pub line: Line,
    pub head: bool,
}

fn with_alpha(c: Hsla, a: f32) -> Hsla {
    Hsla { a, ..c }
}

/// Paints boxes, then edges, then nodes over them. `origin`: the canvas's
/// window position; `backing`: the opaque surface under every node, so
/// edges never show through; `zoom` scales strokes and decorations.
pub fn paint(nodes: &[NodeDraw], edges: &[EdgeDraw], origin: Point<Pixels>, zoom: f32, backing: Hsla, window: &mut Window) {
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let bounds = |r: Rect| Bounds { origin: at(r.x, r.y), size: size(px(r.w), px(r.h)) };
    let line_w = (1.2 * zoom).clamp(0.75, 2.);

    for n in nodes.iter().filter(|n| n.compound) {
        window.paint_quad(quad(
            bounds(n.rect),
            px(14. * zoom),
            with_alpha(n.color, n.compound_alpha),
            px(1.),
            with_alpha(n.color, 0.28),
            BorderStyle::Solid,
        ));
    }

    for e in edges {
        if e.points.len() < 4 {
            continue;
        }
        let color = with_alpha(e.color, 0.8);
        let mut path = PathBuilder::stroke(px(line_w));
        path = match e.line {
            Line::Solid => path,
            Line::Dashed => path.dash_array(&[px(6. * zoom.max(0.4)), px(5. * zoom.max(0.4))]),
            Line::Dotted => path.dash_array(&[px(2. * zoom.max(0.5)), px(4. * zoom.max(0.5))]),
        };
        path.move_to(at(e.points[0].0, e.points[0].1));
        for c in e.points[1..].chunks_exact(3) {
            path.cubic_bezier_to(at(c[2].0, c[2].1), at(c[0].0, c[0].1), at(c[1].0, c[1].1));
        }
        let last = *e.points.last().unwrap();
        if let Some(tip) = e.tip {
            // The spline stops short of the node; the arrowhead covers the
            // rest, or a straight piece does when there is no head.
            if !e.head {
                path.line_to(at(tip.0, tip.1));
            }
        }
        if let Ok(p) = path.build() {
            window.paint_path(p, color);
        }
        if let (true, Some(tip)) = (e.head, e.tip) {
            let (dx, dy) = (tip.0 - last.0, tip.1 - last.1);
            let len = (dx * dx + dy * dy).sqrt().max(0.01);
            let (ux, uy) = (dx / len, dy / len);
            let head = (10. * zoom).max(5.);
            let (bx, by) = (tip.0 - ux * head, tip.1 - uy * head);
            let (wx, wy) = (-uy * head * 0.42, ux * head * 0.42);
            let mut tri = PathBuilder::fill();
            tri.move_to(at(tip.0, tip.1));
            tri.line_to(at(bx + wx, by + wy));
            tri.line_to(at(bx - wx, by - wy));
            tri.close();
            if let Ok(p) = tri.build() {
                window.paint_path(p, color);
            }
        }
    }

    for n in nodes.iter().filter(|n| !n.compound) {
        let fill = with_alpha(n.color, if n.hovered { 0.26 } else { 0.17 });
        let edge = with_alpha(n.color, if n.hovered { 0.9 } else { 0.55 });
        let r = n.rect;
        match n.shape {
            Shape::Storage => paint_cylinder(r, zoom, backing, fill, edge, line_w, &at, window),
            _ => {
                let radius = match n.shape {
                    Shape::Mobile => 22.,
                    Shape::Queue => r.h / zoom / 2.,
                    Shape::Component => 6.,
                    _ => 10.,
                } * zoom;
                window.paint_quad(quad(bounds(r), px(radius), backing, px(0.), backing, BorderStyle::Solid));
                window.paint_quad(quad(bounds(r), px(radius), fill, px(1.), edge, BorderStyle::Solid));
                match n.shape {
                    Shape::Person => {
                        // A head on the card's top edge.
                        let d = 26. * zoom;
                        let head = Rect { x: r.x + r.w / 2. - d / 2., y: r.y - d * 0.55, w: d, h: d };
                        window.paint_quad(quad(bounds(head), px(d / 2.), backing, px(0.), backing, BorderStyle::Solid));
                        window.paint_quad(quad(bounds(head), px(d / 2.), fill, px(1.), edge, BorderStyle::Solid));
                    }
                    Shape::Browser => {
                        let bar = Rect { x: r.x, y: r.y + 22. * zoom, w: r.w, h: 1. };
                        window.paint_quad(quad(bounds(bar), px(0.), edge, px(0.), edge, BorderStyle::Solid));
                        for i in 0..3 {
                            let d = 6. * zoom;
                            let dot = Rect { x: r.x + (10. + i as f32 * 10.) * zoom, y: r.y + 8. * zoom, w: d, h: d };
                            window.paint_quad(quad(bounds(dot), px(d / 2.), edge, px(0.), edge, BorderStyle::Solid));
                        }
                    }
                    Shape::Component => {
                        for f in [0.28, 0.52] {
                            let tab = Rect { x: r.x - 9. * zoom, y: r.y + r.h * f, w: 18. * zoom, h: 11. * zoom };
                            window.paint_quad(quad(bounds(tab), px(2. * zoom), backing, px(0.), backing, BorderStyle::Solid));
                            window.paint_quad(quad(bounds(tab), px(2. * zoom), fill, px(1.), edge, BorderStyle::Solid));
                        }
                    }
                    Shape::Mobile => {
                        let w = 36. * zoom;
                        let bar = Rect { x: r.x + r.w / 2. - w / 2., y: r.y + r.h - 12. * zoom, w, h: (3. * zoom).max(1.) };
                        window.paint_quad(quad(bounds(bar), px(2.), edge, px(0.), edge, BorderStyle::Solid));
                    }
                    _ => {}
                }
            }
        }
    }
}

/// A cylinder: elliptic top and bottom, the lid's lower rim drawn.
#[allow(clippy::too_many_arguments)]
fn paint_cylinder(
    r: Rect,
    zoom: f32,
    backing: Hsla,
    fill: Hsla,
    edge: Hsla,
    line_w: f32,
    at: &dyn Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
) {
    let ry = (14. * zoom).min(r.h / 4.);
    let (x0, x1, y0, y1) = (r.x, r.x + r.w, r.y, r.y + r.h);
    let (cx, rx) = (r.x + r.w / 2., r.w / 2.);
    const K: f32 = 0.5523;
    // Half an ellipse from (from_x, cy) to the other side, bulging by `dy`.
    let half = |p: &mut PathBuilder, cy: f32, left_to_right: bool, dy: f32| {
        let (a, b) = if left_to_right { (x0, x1) } else { (x1, x0) };
        let s = if left_to_right { 1. } else { -1. };
        p.cubic_bezier_to(at(cx, cy + dy), at(a, cy + K * dy), at(cx - s * K * rx, cy + dy));
        p.cubic_bezier_to(at(b, cy), at(cx + s * K * rx, cy + dy), at(b, cy + K * dy));
    };
    let outline = |p: &mut PathBuilder| {
        p.move_to(at(x0, y0 + ry));
        p.line_to(at(x0, y1 - ry));
        half(p, y1 - ry, true, ry);
        p.line_to(at(x1, y0 + ry));
        half(p, y0 + ry, false, -ry);
        p.close();
    };
    for (color, stroke) in [(backing, false), (fill, false), (edge, true)] {
        let mut p = if stroke { PathBuilder::stroke(px(line_w)) } else { PathBuilder::fill() };
        outline(&mut p);
        if let Ok(path) = p.build() {
            window.paint_path(path, color);
        }
    }
    let mut rim = PathBuilder::stroke(px(line_w));
    rim.move_to(at(x0, y0 + ry));
    half(&mut rim, y0 + ry, true, ry);
    if let Ok(path) = rim.build() {
        window.paint_path(path, edge);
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

    #[test]
    fn colours_from_names_specification_and_hex() {
        let custom = vec![("brand".to_string(), "#ff0000".to_string())];
        assert_eq!(color(Some("brand"), &custom, "primary"), rgb(0xff0000, 1.));
        assert_eq!(color(Some("#0f0"), &[], "primary"), rgb(0x00ff00, 1.));
        assert_eq!(color(None, &[], "primary"), rgb(0xb4c5ff, 1.));
        assert_eq!(color(Some("nonsense"), &[], "primary"), rgb(0xa2a8b2, 1.));
    }
}
