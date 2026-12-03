//! What the C4 tab paints: the camera that maps the laid-out diagram to the
//! screen, LikeC4's colour names in Scroll's palette, node shapes and edge
//! splines. Text is not painted here; the tab lays it out as elements over
//! the canvas.

use gpui::{BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, Rgba, Window, point, px, quad, size};
use scroll_c4::{layout::Rect, parse::Style};

pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 3.;
/// The outline of a ghost's zone card.
const ZONE: f32 = 0.42;
/// Corner radius of a compound (boundary) box, at zoom 1.
const COMPOUND_RADIUS: f32 = 14.;
/// Dash and gap of a dashed edge, at zoom 1.
const DASH: [f32; 2] = [6., 5.];
/// Dot and gap of a dotted edge, at zoom 1.
const DOTS: [f32; 2] = [2., 4.];
/// Corner radius of a component's two tabs, at zoom 1.
const TAB_RADIUS: f32 = 2.;
/// Corner radius of a mobile's home bar, not zoomed.
const HOME_BAR_RADIUS: f32 = 2.;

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

/// How a diagram is painted: `alpha` scales every colour; a ghost is
/// outlines only: no fills, no backing, no arrowheads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub alpha: f32,
    pub ghost: bool,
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
    /// In a ghost, the card a drill-down zoomed into: its outline is the
    /// zone the current view sits in, drawn stronger than the rest.
    pub zone: bool,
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
pub fn paint(
    nodes: &[NodeDraw],
    edges: &[EdgeDraw],
    origin: Point<Pixels>,
    zoom: f32,
    backing: Hsla,
    look: Look,
    window: &mut Window,
) {
    let at = |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
    let bounds = |r: Rect| Bounds { origin: at(r.x, r.y), size: size(px(r.w), px(r.h)) };
    let line_w = (1.2 * zoom).clamp(0.75, 2.);
    let with_alpha = |c: Hsla, a: f32| with_alpha(c, a * look.alpha);
    let clear = Hsla { a: 0., ..backing };
    let backing = if look.ghost { clear } else { with_alpha(backing, 1.) };
    let fill_of = |c: Hsla, a: f32| if look.ghost { clear } else { with_alpha(c, a) };

    for n in nodes.iter().filter(|n| n.compound) {
        window.paint_quad(quad(
            bounds(n.rect),
            px(COMPOUND_RADIUS * zoom),
            fill_of(n.color, n.compound_alpha),
            px(1.),
            if look.ghost && n.zone { self::with_alpha(n.color, ZONE) } else { with_alpha(n.color, 0.28) },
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
            Line::Dashed => path.dash_array(&DASH.map(|d| px(d * zoom.max(0.4)))),
            Line::Dotted => path.dash_array(&DOTS.map(|d| px(d * zoom.max(0.5)))),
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
        if let (true, false, Some(tip)) = (e.head, look.ghost, e.tip) {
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
        let fill = fill_of(n.color, if n.hovered { 0.26 } else { 0.17 });
        let edge = match (look.ghost && n.zone, n.hovered) {
            (true, _) => self::with_alpha(n.color, ZONE),
            (_, true) => with_alpha(n.color, 0.9),
            _ => with_alpha(n.color, 0.55),
        };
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
                            window.paint_quad(quad(bounds(tab), px(TAB_RADIUS * zoom), backing, px(0.), backing, BorderStyle::Solid));
                            window.paint_quad(quad(bounds(tab), px(TAB_RADIUS * zoom), fill, px(1.), edge, BorderStyle::Solid));
                        }
                    }
                    Shape::Mobile => {
                        let w = 36. * zoom;
                        let bar = Rect { x: r.x + r.w / 2. - w / 2., y: r.y + r.h - 12. * zoom, w, h: (3. * zoom).max(1.) };
                        window.paint_quad(quad(bounds(bar), px(HOME_BAR_RADIUS), edge, px(0.), edge, BorderStyle::Solid));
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
    fn colours_from_names_specification_and_hex() {
        let custom = vec![("brand".to_string(), "#ff0000".to_string())];
        assert_eq!(color(Some("brand"), &custom, "primary"), rgb(0xff0000, 1.));
        assert_eq!(color(Some("#0f0"), &[], "primary"), rgb(0x00ff00, 1.));
        assert_eq!(color(None, &[], "primary"), rgb(0xb4c5ff, 1.));
        assert_eq!(color(Some("nonsense"), &[], "primary"), rgb(0xa2a8b2, 1.));
    }
}
