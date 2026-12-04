//! The menu popover shared by the menu bar and context menus: a raised
//! glass panel, rows in groups divided by hairlines, keybinding hints,
//! dimmed unavailable rows, a chevron on submenus. It opens with emphDecel
//! (fading in, settling down from 4 px above) and stays inside the window.
//! What the rows do is the caller's: this only draws and reports.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Bounds, ElementId, IntoElement, Pixels, Point,
    SharedString, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::{
    Theme,
    components::{ShadowSize, shadows},
    motion,
    theme::{fonts, space},
};

const MIN_W: f32 = 220.;
/// How far from the window edge a menu keeps.
const MARGIN: f32 = 8.;
/// The backdrop's side: larger than any window.
const BACKDROP: f32 = 100_000.;

#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow {
    pub title: SharedString,
    pub keys: Option<SharedString>,
    pub enabled: bool,
    pub submenu: bool,
}

/// Row callbacks get the row's index, counted across groups.
pub type RowHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Hover callbacks also get the pointer's window position, for menu aim.
pub type HoverHandler = Rc<dyn Fn(usize, Point<Pixels>, &mut Window, &mut App)>;

/// Where a menu panel was drawn last frame.
pub type PanelBounds = Rc<std::cell::Cell<Option<Bounds<Pixels>>>>;

/// Where each row was drawn last frame, by index: a submenu opens beside
/// its row.
pub type RowBounds = Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>;

pub struct Menu {
    pub id: ElementId,
    pub groups: Vec<Vec<MenuRow>>,
    pub highlighted: Option<usize>,
    /// The row just chosen: lit strongly while the menu closes.
    pub chosen: Option<usize>,
    pub on_hover: HoverHandler,
    pub on_click: RowHandler,
    pub row_bounds: RowBounds,
    pub panel_bounds: PanelBounds,
}

/// Where a menu opens, in window coordinates.
#[derive(Clone, Copy, Debug)]
pub enum At {
    /// Its top-left corner here: a click, a menu bar title.
    Point(Point<Pixels>),
    /// Beside this row of the menu before it, its first row level with it:
    /// on the right, or on the left when the right has no room.
    Beside(Bounds<Pixels>),
}

impl Menu {
    /// The panel, drawn above everything at `at`, shifted to stay on
    /// screen. `closing` plays it out.
    pub fn render(self, theme: &Theme, at: At, closing: bool) -> AnyElement {
        let t = *theme;
        let inset = t.style.row_inset;
        let mut ix = 0;
        let mut body = div().flex().flex_col().p(px(inset));
        for (g, group) in self.groups.iter().enumerate() {
            if g > 0 {
                body = body.child(div().my(px(inset)).mx(px(inset * 2.)).h(px(1.)).bg(t.hairline));
            }
            for row in group {
                body = body.child(self.row(&t, ix, row));
                ix += 1;
            }
        }
        let (decel, accel) = (motion::emph_decel(), motion::emph_accel());
        let panel = div()
            .id(self.id.clone())
            .min_w(px(MIN_W))
            .rounded(px(t.style.raised_radius))
            .bg(t.glass_raised)
            .border(px(t.style.border_width))
            .border_color(t.hairline)
            .shadow(shadows(&t, t.style.raised_shadow, ShadowSize::Raised))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            // Clicks and hovers stop here instead of reaching what is under.
            .occlude()
            .child({
                let bounds = self.panel_bounds.clone();
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full()
            })
            .child(body)
            .with_animation(
                ElementId::Name(format!("{:?}-{}", self.id, if closing { "out" } else { "in" }).into()),
                Animation::new(if closing { motion::FADE_OUT } else { motion::FADE_IN })
                    .with_easing(move |p| if closing { accel(p) } else { decel(p) }),
                move |d, p| {
                    let shown = if closing { 1. - p } else { p };
                    d.opacity(shown).mt(px(-4. * (1. - shown)))
                },
            );
        let placed = match at {
            At::Point(p) => anchored().position(p),
            // Lifted by the menu's inset and border: its first row lines up with the parent's.
            At::Beside(row) => anchored().attach(row, Anchor::TopRight).offset(point(px(space::S6), -px(space::S4 + 1.))),
        };
        deferred(placed.snap_to_window_with_margin(px(MARGIN)).child(panel))
            .with_priority(2)
            .into_any_element()
    }

    fn row(&self, t: &Theme, ix: usize, row: &MenuRow) -> impl IntoElement {
        let lit = self.highlighted == Some(ix) && row.enabled;
        let chosen = self.chosen == Some(ix);
        let (on_hover, on_click) = (self.on_hover.clone(), self.on_click.clone());
        let bounds = self.row_bounds.clone();
        div()
            .id(ix)
            .relative()
            .h(px(t.style.row_h))
            .px(px(space::S10))
            .flex()
            .items_center()
            .gap(px(space::S24))
            // Concentric with the panel.
            .rounded(px((t.style.raised_radius - t.style.row_inset).max(0.)))
            .text_color(if row.enabled { t.text } else { t.text_faint })
            .when(lit, |d| d.bg(t.accent_fill))
            .when(chosen, |d| d.bg(t.accent_fill_strong))
            .when(row.enabled, |d| d.cursor_pointer())
            .on_mouse_move(move |e, window, cx| on_hover(ix, e.position, window, cx))
            .when(row.enabled, |d| d.on_click(move |_, window, cx| on_click(ix, window, cx)))
            .child(
                canvas(move |b, _, _| { bounds.borrow_mut().insert(ix, b); }, |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().flex_1().whitespace_nowrap().child(row.title.clone()))
            .children(row.keys.clone().map(|k| {
                div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).whitespace_nowrap().child(k)
            }))
            .when(row.submenu, |d| d.child(div().text_color(t.text_faint).child("›")))
    }
}

/// A click-catcher under open menus: a click anywhere else closes them and
/// does nothing more. `top` leaves room above it (the menu bar stays live).
pub fn backdrop(top: Pixels, on_dismiss: Rc<dyn Fn(&mut Window, &mut App)>) -> AnyElement {
    deferred(
        anchored().position(Point::default()).child(
            div()
                .id("menu-backdrop")
                .mt(top)
                .w(px(BACKDROP))
                .h(px(BACKDROP))
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, {
                    let on_dismiss = on_dismiss.clone();
                    move |_, window, cx| on_dismiss(window, cx)
                })
                .on_mouse_down(gpui::MouseButton::Right, move |_, window, cx| on_dismiss(window, cx)),
        ),
    )
    .with_priority(1)
    .into_any_element()
}

/// Menu aim: whether `p` is on the way from `from` (where the pointer left
/// its row) to a submenu at `to`. The safe zone is the convex hull of five
/// points, `from` and the submenu's four corners: the triangle toward the
/// submenu's near edge plus the submenu itself, on whichever side it opened.
pub fn in_safe_zone(from: Point<Pixels>, to: Bounds<Pixels>, p: Point<Pixels>) -> bool {
    let f = |q: Point<Pixels>| (q.x.as_f32(), q.y.as_f32());
    let points = [
        f(from),
        f(to.origin),
        f(point(to.right(), to.top())),
        f(point(to.right(), to.bottom())),
        f(point(to.left(), to.bottom())),
    ];
    let hull = convex_hull(&points);
    let (px, py) = f(p);
    if hull.len() < 3 {
        return false;
    }
    // Inside a counter-clockwise hull: left of (or on) every edge.
    (0..hull.len()).all(|i| {
        let (ax, ay) = hull[i];
        let (bx, by) = hull[(i + 1) % hull.len()];
        (bx - ax) * (py - ay) - (by - ay) * (px - ax) >= 0.
    })
}

/// Andrew's monotone chain, counter-clockwise, collinear points dropped.
fn convex_hull(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut pts = points.to_vec();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    pts.dedup();
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: (f32, f32), a: (f32, f32), b: (f32, f32)| (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0);
    let mut hull: Vec<(f32, f32)> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &(f32, f32)>> =
            if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

#[cfg(test)]
mod tests {
    use gpui::{bounds, size};

    use super::*;

    /// The test submenu's side.
    const SUB: f32 = 200.;

    fn pt(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn safe_zone_covers_the_way_to_the_submenu() {
        // Left the row at (100, 50); the submenu spans x 200..400, y 30..230.
        let sub = bounds(pt(200., 30.), size(px(SUB), px(SUB)));
        let from = pt(100., 50.);
        // Heading diagonally down toward the submenu: safe.
        assert!(in_safe_zone(from, sub, pt(150., 90.)));
        assert!(in_safe_zone(from, sub, pt(190., 200.)));
        // Inside the submenu: safe.
        assert!(in_safe_zone(from, sub, pt(300., 150.)));
        // Straight down the parent menu, away from the submenu: not safe.
        assert!(!in_safe_zone(from, sub, pt(100., 120.)));
        // Back the way it came: not safe.
        assert!(!in_safe_zone(from, sub, pt(80., 50.)));
    }

    #[test]
    fn safe_zone_works_for_a_submenu_flipped_left() {
        // The submenu opened on the left (no room on the right).
        let sub = bounds(pt(0., 30.), size(px(SUB), px(SUB)));
        let from = pt(300., 50.);
        assert!(in_safe_zone(from, sub, pt(250., 90.)));
        assert!(!in_safe_zone(from, sub, pt(320., 90.)));
    }

    #[test]
    fn hull_of_five_points() {
        // The pointer level with the submenu's middle: a pentagon.
        let hull = convex_hull(&[(0., 50.), (10., 0.), (20., 0.), (20., 100.), (10., 100.)]);
        assert_eq!(hull.len(), 5);
        // The pointer inside the submenu: just the rectangle.
        let hull = convex_hull(&[(15., 50.), (10., 0.), (20., 0.), (20., 100.), (10., 100.)]);
        assert_eq!(hull.len(), 4);
    }
}
