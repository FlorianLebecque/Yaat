//! What the C4 tab paints, through its camera (`crate::render::zoom`): LikeC4's
//! colour names in Yaat's palette, node shapes and edge splines. Text is
//! not painted here; the tab lays it out as elements over the canvas.

use gpui::{BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, Rgba, Window, point, px, quad, size};
use yaat_c4::{layout::Rect, parse::Style};
use yaat_ui::Theme;

use crate::render::graph_paint::{self, Stroke};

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
/// a hex value, which win as given) in the theme's palette: `primary` is the
/// accent, the hues are the syntax colours nearest them, the greys the
/// theme's quiet tones, so a diagram reads in every theme and mode.
pub fn color(theme: &Theme, name: Option<&str>, custom: &[(String, String)], default: &str) -> Hsla {
    let name = name.unwrap_or(default);
    if let Some(hex) = custom.iter().find(|(n, _)| n == name).and_then(|(_, v)| parse_hex(v)).or_else(|| parse_hex(name)) {
        return rgb(hex, 1.);
    }
    let s = &theme.syntax;
    match name {
        "primary" => theme.accent,
        "blue" => s.function,
        "secondary" | "sky" => s.r#type,
        "indigo" => s.keyword,
        "green" => s.string,
        "amber" => s.attribute,
        "red" => s.r#macro,
        "slate" => s.property,
        "muted" => s.punctuation,
        _ => theme.text_muted, // gray, and names Yaat does not know
    }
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
        let dash = match e.line {
            Line::Solid => None,
            Line::Dashed => Some(DASH.map(|d| d * zoom.max(0.4))),
            Line::Dotted => Some(DOTS.map(|d| d * zoom.max(0.5))),
        };
        // The spline stops short of the node; the arrowhead covers the
        // rest, or a straight piece does when there is no head.
        let to = e.tip.filter(|_| !e.head);
        graph_paint::spline(&e.points, to, &Stroke { width: line_w, color, dash }, &at, window);
        if let (true, false, Some(tip)) = (e.head, look.ghost, e.tip) {
            graph_paint::arrowhead(*e.points.last().unwrap(), tip, (10. * zoom).max(5.), 0.42, color, &at, window);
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
    fn colours_from_names_specification_and_hex() {
        let custom = vec![("brand".to_string(), "#ff0000".to_string())];
        for t in [Theme::glass(true), Theme::glass(false), Theme::solid(true), Theme::solid(false)] {
            // Hex values, named in the specification or inline, win as given.
            assert_eq!(color(&t, Some("brand"), &custom, "primary"), rgb(0xff0000, 1.));
            assert_eq!(color(&t, Some("#0f0"), &[], "primary"), rgb(0x00ff00, 1.));
            // Names take the theme's colours.
            assert_eq!(color(&t, None, &[], "primary"), t.accent);
            assert_eq!(color(&t, Some("green"), &[], "primary"), t.syntax.string);
            assert_eq!(color(&t, Some("red"), &[], "primary"), t.syntax.r#macro);
            assert_eq!(color(&t, Some("nonsense"), &[], "primary"), t.text_muted);
        }
        // Light mode is not dark mode's pastels.
        assert_ne!(color(&Theme::glass(false), Some("blue"), &[], "primary"), color(&Theme::glass(true), Some("blue"), &[], "primary"));
    }
}
