//! The menu popover shared by the menu bar and context menus: a raised
//! glass panel, rows in groups divided by hairlines, keybinding hints,
//! dimmed unavailable rows, a chevron on submenus. It opens with emphDecel
//! (fading in, settling down from 4 px above) and stays inside the window.
//! What the rows do is the caller's: this only draws and reports.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ElementId, IntoElement, Pixels, Point,
    SharedString, Window, anchored, canvas, deferred, div, prelude::*, px,
};

use crate::{Theme, motion, theme::fonts};

pub const ROW_H: f32 = 26.;
const INSET: f32 = 4.;
const RADIUS: f32 = 10.;
const ROW_RADIUS: f32 = RADIUS - INSET;
const MIN_W: f32 = 220.;
/// How far from the window edge a menu keeps.
const MARGIN: f32 = 8.;

#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow {
    pub title: SharedString,
    pub keys: Option<SharedString>,
    pub enabled: bool,
    pub submenu: bool,
}

/// Row callbacks get the row's index, counted across groups.
pub type RowHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Where each row was drawn last frame, by index: a submenu opens beside
/// its row.
pub type RowBounds = Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>;

pub struct Menu {
    pub id: ElementId,
    pub groups: Vec<Vec<MenuRow>>,
    pub highlighted: Option<usize>,
    /// The row just chosen: lit strongly while the menu closes.
    pub chosen: Option<usize>,
    pub on_hover: RowHandler,
    pub on_click: RowHandler,
    pub row_bounds: RowBounds,
}

impl Menu {
    /// The panel, drawn above everything at `anchor` (window coordinates),
    /// flipped or shifted to stay on screen. `closing` plays it out.
    pub fn render(self, theme: &Theme, anchor: Point<Pixels>, closing: bool) -> AnyElement {
        let t = *theme;
        let mut ix = 0;
        let mut body = div().flex().flex_col().p(px(INSET));
        for (g, group) in self.groups.iter().enumerate() {
            if g > 0 {
                body = body.child(div().my(px(INSET)).mx(px(INSET * 2.)).h(px(1.)).bg(t.hairline));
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
            .rounded(px(RADIUS))
            .bg(t.glass_raised)
            .border_1()
            .border_color(t.hairline)
            .shadow_lg()
            .font_family(fonts::UI)
            .text_size(px(fonts::BODY))
            // Clicks and hovers stop here instead of reaching what is under.
            .occlude()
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
        deferred(anchored().position(anchor).snap_to_window_with_margin(px(MARGIN)).child(panel))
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
            .h(px(ROW_H))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(24.))
            .rounded(px(ROW_RADIUS))
            .text_color(if row.enabled { t.text } else { t.text_faint })
            .when(lit, |d| d.bg(t.accent_fill))
            .when(chosen, |d| d.bg(t.accent_fill_strong))
            .when(row.enabled, |d| d.cursor_pointer())
            .on_mouse_move(move |_, window, cx| on_hover(ix, window, cx))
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
                .w(px(100_000.))
                .h(px(100_000.))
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
