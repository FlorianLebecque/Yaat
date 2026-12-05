//! Menus: the menu bar's, context menus, and every list to pick from (the
//! agent tab's models). One component, `MenuStack`, owns all a menu does, so
//! no view re-codes part of it (Stele `architecture/ui-patterns-are-primitives`):
//! its levels (a root and its submenus); the motion, emphDecel in (fading,
//! settling from 4 px above) and a fade out with the chosen row lit; the
//! highlight; the keys (while open it holds the focus, in the `Menu` key
//! context, and the app binds `MenuKey`s there); menu aim toward an open
//! submenu; and scrolling, a menu taller than the window being capped to it.
//! Its owner gives a menu's rows by id and hears what was chosen.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Anchor, Animation, AnimationExt as _, AnyElement, App, Bounds, Context, ElementId, Entity, EventEmitter,
    FocusHandle, IntoElement, MouseMoveEvent, Pixels, Point, Render, ScrollEvent, SharedString, WeakEntity, Window,
    anchored, canvas, deferred, div, point, prelude::*, px,
};

use crate::{
    Theme,
    components::{ScrollArea, ShadowSize, shadows},
    motion,
    theme::{fonts, space},
};

const MIN_W: f32 = 220.;
/// How far from the window edge a menu keeps.
const MARGIN: f32 = 8.;
/// The backdrop's side: larger than any window.
const BACKDROP: f32 = 100_000.;
/// How long the pointer may rest in the safe zone, short of the submenu,
/// before the menu takes it at its word and switches rows.
const AIM_DELAY: Duration = Duration::from_millis(300);

/// One row of a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow {
    pub title: SharedString,
    /// A hint on the right: a keybinding, or a mark such as the current choice's.
    pub keys: Option<SharedString>,
    /// Dimmed and skipped by the keys when false (a heading, a note).
    pub enabled: bool,
    /// The menu it opens beside itself, by id.
    pub submenu: Option<SharedString>,
}

impl MenuRow {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into(), keys: None, enabled: true, submenu: None }
    }

    /// A row that only says something (a group's name, "Loading…").
    pub fn note(title: impl Into<SharedString>) -> Self {
        Self { enabled: false, ..Self::new(title) }
    }

    pub fn keys(mut self, keys: Option<impl Into<SharedString>>) -> Self {
        self.keys = keys.map(Into::into);
        self
    }
}

/// What a menu shows now: its rows by group, divided by hairlines. Asked
/// every frame, so rows enable and change live.
pub type Rows = Rc<dyn Fn(&str, &App) -> Vec<Vec<MenuRow>>>;

pub enum MenuEvent {
    /// `row` (counted across the groups) of `menu` was chosen; the menu is
    /// closing.
    Chosen { menu: SharedString, row: usize },
    /// Closed without a choice (a click elsewhere, Escape).
    Dismissed,
    /// Left or Right at the root with no submenu to enter or leave: a menu
    /// bar moves to the next menu.
    Sideways { forward: bool },
}

/// What the menu keys do; the app binds them in the `Menu` key context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuKey {
    Next,
    Previous,
    First,
    Last,
    /// Into the highlighted row's submenu (Right).
    Into,
    /// Out of a submenu (Left).
    Out,
    Confirm,
    Close,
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

/// One open menu: the root, or a submenu of the level before it.
struct Level {
    menu: SharedString,
    at: At,
    highlighted: Option<usize>,
    /// Where each row was drawn last frame: a submenu opens beside its row.
    rows: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Where the panel was drawn last frame: the target of menu aim.
    panel: Rc<Cell<Option<Bounds<Pixels>>>>,
    scroll: ScrollArea,
    /// Distinguishes reopenings, so each plays its own animation.
    generation: u64,
}

/// Whether a panel is live or playing out, with its chosen row lit.
#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Open,
    Closing { chosen: Option<usize> },
}

/// Menus playing their close animation; `chosen` (level, row) stays lit.
struct Closing {
    id: u64,
    levels: Vec<Level>,
    chosen: Option<(usize, usize)>,
}

/// Every menu stack, to find the focused one for a key.
#[derive(Default)]
struct Live(Vec<WeakEntity<MenuStack>>);

impl gpui::Global for Live {}

/// The menu stack holding the focus: the one the menu keys go to.
pub fn focused(window: &Window, cx: &App) -> Option<Entity<MenuStack>> {
    let live = cx.try_global::<Live>()?;
    live.0.iter().filter_map(WeakEntity::upgrade).find(|m| m.read(cx).focus.is_focused(window))
}

/// A view's menus. Render it among the view's children; it draws above
/// everything and takes no room.
pub struct MenuStack {
    rows: Rows,
    levels: Vec<Level>,
    closing: Vec<Closing>,
    /// The band above the backdrop that stays live (a menu bar).
    live_top: Pixels,
    focus: FocusHandle,
    /// What had the focus when the menu opened, given back when it closes.
    restore: Option<FocusHandle>,
    take_focus: bool,
    give_back: bool,
    /// Menu aim: where the pointer last was on an accepted row, the corner
    /// of the safe zone toward an open submenu.
    aim_from: Option<Point<Pixels>>,
    /// A row hovered inside the safe zone, waiting for AIM_DELAY.
    aim_pending: Option<(usize, usize, u64)>,
    generation: u64,
}

impl EventEmitter<MenuEvent> for MenuStack {}

impl MenuStack {
    pub fn new(rows: impl Fn(&str, &App) -> Vec<Vec<MenuRow>> + 'static, cx: &mut Context<Self>) -> Self {
        let me = cx.entity().downgrade();
        let live = cx.default_global::<Live>();
        live.0.retain(|m| m.upgrade().is_some());
        live.0.push(me);
        Self {
            rows: Rc::new(rows),
            levels: Vec::new(),
            closing: Vec::new(),
            live_top: px(0.),
            focus: cx.focus_handle(),
            restore: None,
            take_focus: false,
            give_back: false,
            aim_from: None,
            aim_pending: None,
            generation: 0,
        }
    }

    pub fn is_open(&self) -> bool {
        !self.levels.is_empty()
    }

    /// The open root menu's id.
    pub fn root(&self) -> Option<&SharedString> {
        self.levels.first().map(|l| &l.menu)
    }

    fn next(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn level(&mut self, menu: SharedString, at: At, cx: &App) -> Level {
        let generation = self.next();
        // Scrolls by rows, landing on one.
        let scroll = ScrollArea::new(cx.global::<Theme>().style.row_h);
        Level { menu, at, highlighted: None, rows: Default::default(), panel: Default::default(), scroll, generation }
    }

    fn rows_of(&self, menu: &str, cx: &App) -> Vec<Vec<MenuRow>> {
        (self.rows.clone())(menu, cx)
    }

    /// Opens `menu` at `at`, replacing any open one.
    pub fn open(&mut self, menu: impl Into<SharedString>, at: At, cx: &mut Context<Self>) {
        self.open_below(menu, at, px(0.), cx);
    }

    /// Opens `menu` with the band above `live_top` left live (a menu bar,
    /// to switch menus by pointing at another title).
    pub fn open_below(&mut self, menu: impl Into<SharedString>, at: At, live_top: Pixels, cx: &mut Context<Self>) {
        let had_focus = self.restore.take();
        self.retire(None, cx);
        let level = self.level(menu.into(), at, cx);
        self.levels.push(level);
        self.live_top = live_top;
        // Reopening keeps what had the focus before the first menu.
        self.restore = had_focus;
        self.give_back = false;
        self.take_focus = self.restore.is_none();
        cx.notify();
    }

    /// Closes the menus without a choice.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            self.retire(None, cx);
            cx.emit(MenuEvent::Dismissed);
        }
    }

    /// Plays the open levels out; `chosen` stays lit while they fade.
    fn retire(&mut self, chosen: Option<(usize, usize)>, cx: &mut Context<Self>) {
        if self.levels.is_empty() {
            return;
        }
        self.aim_from = None;
        self.aim_pending = None;
        self.give_back = true;
        let id = self.next();
        let levels = std::mem::take(&mut self.levels);
        self.closing.push(Closing { id, levels, chosen });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::FADE_OUT).await;
            this.update(cx, |this, cx| {
                this.closing.retain(|c| c.id != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Lights the first row the keys can reach, in the deepest menu.
    pub fn highlight_first(&mut self, cx: &mut Context<Self>) {
        let Some(depth) = self.levels.len().checked_sub(1) else { return };
        let rows: Vec<MenuRow> = self.rows_of(&self.levels[depth].menu, cx).into_iter().flatten().collect();
        if let Some(first) = rows.iter().position(|r| r.enabled) {
            self.highlight(depth, first, cx);
        }
    }

    /// Moves the highlight without opening submenus (the keys open them with
    /// Into or Confirm), scrolling the row into view.
    fn highlight(&mut self, level: usize, row: usize, cx: &mut Context<Self>) {
        let Some(l) = self.levels.get(level) else { return };
        let groups = self.rows_of(&l.menu, cx);
        let t = *cx.global::<Theme>();
        self.levels.truncate(level + 1);
        let l = &mut self.levels[level];
        l.highlighted = Some(row);
        // A heading (or note) right above the row shows with it.
        let flat: Vec<&MenuRow> = groups.iter().flatten().collect();
        let first = (0..row).rev().take_while(|&r| !flat[r].enabled).last().unwrap_or(row);
        let top = row_top(&t, &groups, first);
        let y = row_top(&t, &groups, row);
        let view = l.scroll.view_height();
        l.scroll.scroll.reveal_range(top - t.style.row_inset, y + t.style.row_h + t.style.row_inset, view, Instant::now());
        cx.notify();
    }

    /// A menu key, from the app's `Menu` key context.
    pub fn key(&mut self, key: MenuKey, cx: &mut Context<Self>) {
        let Some(depth) = self.levels.len().checked_sub(1) else { return };
        let rows: Vec<MenuRow> = self.rows_of(&self.levels[depth].menu, cx).into_iter().flatten().collect();
        let enabled: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| r.enabled).map(|(ix, _)| ix).collect();
        let current = self.levels[depth].highlighted;
        let step = |forward: bool| -> Option<usize> {
            let n = enabled.len();
            let pos = current.and_then(|c| enabled.iter().position(|e| *e == c));
            (n > 0).then(|| {
                enabled[match (pos, forward) {
                    (None, true) => 0,
                    (None, false) => n - 1,
                    (Some(p), true) => (p + 1) % n,
                    (Some(p), false) => (p + n - 1) % n,
                }]
            })
        };
        match key {
            MenuKey::Next | MenuKey::Previous => {
                if let Some(row) = step(key == MenuKey::Next) {
                    self.highlight(depth, row, cx);
                }
            }
            MenuKey::First | MenuKey::Last => {
                let row = if key == MenuKey::First { enabled.first() } else { enabled.last() };
                if let Some(&row) = row {
                    self.highlight(depth, row, cx);
                }
            }
            MenuKey::Into => {
                let submenu = current.and_then(|c| rows.get(c)).is_some_and(|r| r.enabled && r.submenu.is_some());
                if submenu {
                    self.hover(depth, current.unwrap(), cx);
                    self.highlight_first(cx);
                } else if depth == 0 {
                    cx.emit(MenuEvent::Sideways { forward: true });
                }
            }
            MenuKey::Out => {
                if depth > 0 {
                    self.levels.truncate(depth);
                    cx.notify();
                } else {
                    cx.emit(MenuEvent::Sideways { forward: false });
                }
            }
            MenuKey::Confirm => {
                if let Some(row) = current {
                    self.click(depth, row, cx);
                    if self.levels.len() > depth + 1 {
                        self.highlight_first(cx);
                    }
                }
            }
            MenuKey::Close => {
                if depth > 0 {
                    self.levels.truncate(depth);
                    cx.notify();
                } else {
                    self.close(cx);
                }
            }
        }
    }

    /// The pointer moved over a row. With a submenu open, a move that stays
    /// on the way to it (inside the hull of where the pointer left the parent
    /// row and the submenu's corners) does not switch rows, unless the
    /// pointer rests there for AIM_DELAY.
    fn pointer(&mut self, level: usize, row: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let parent = self.levels.get(level).and_then(|l| l.highlighted);
        let submenu = self.levels.get(level + 1).and_then(|l| l.panel.get());
        let aiming = match (submenu, self.aim_from) {
            (Some(sub), Some(from)) => parent != Some(row) && in_safe_zone(from, sub, at),
            _ => false,
        };
        if aiming {
            let id = self.next();
            self.aim_pending = Some((level, row, id));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AIM_DELAY).await;
                this.update(cx, |this, cx| {
                    if this.aim_pending.is_some_and(|(_, _, p)| p == id) {
                        this.aim_pending = None;
                        this.aim_from = Some(at);
                        this.hover(level, row, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.aim_pending = None;
        self.aim_from = Some(at);
        self.hover(level, row, cx);
    }

    /// Lights a row; its submenu opens beside it, anything else closes the
    /// deeper levels.
    fn hover(&mut self, level: usize, row: usize, cx: &mut Context<Self>) {
        let Some(l) = self.levels.get(level) else { return };
        if l.highlighted == Some(row) && self.levels.len() > level + 1 {
            return;
        }
        let rows: Vec<MenuRow> = self.rows_of(&l.menu, cx).into_iter().flatten().collect();
        let bounds = l.rows.borrow().get(&row).copied();
        self.levels[level].highlighted = Some(row);
        let submenu = rows.get(row).filter(|r| r.enabled).and_then(|r| r.submenu.clone());
        if submenu.is_some() && submenu.as_ref() == self.levels.get(level + 1).map(|l| &l.menu) {
            return;
        }
        self.levels.truncate(level + 1);
        if let (Some(menu), Some(b)) = (submenu, bounds) {
            let next = self.level(menu, At::Beside(b), cx);
            self.levels.push(next);
        }
        cx.notify();
    }

    fn click(&mut self, level: usize, row: usize, cx: &mut Context<Self>) {
        let Some(l) = self.levels.get(level) else { return };
        let menu = l.menu.clone();
        let rows: Vec<MenuRow> = self.rows_of(&menu, cx).into_iter().flatten().collect();
        match rows.get(row) {
            Some(r) if r.enabled && r.submenu.is_some() => self.hover(level, row, cx),
            Some(r) if r.enabled => {
                self.retire(Some((level, row)), cx);
                cx.emit(MenuEvent::Chosen { menu, row });
            }
            _ => {}
        }
    }

    fn panel(&self, t: &Theme, ix: usize, level: &Level, phase: Phase, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let closing = phase != Phase::Open;
        let groups = self.rows_of(&level.menu, cx);
        let inset = t.style.row_inset;
        let mut body = div().flex().flex_col().p(px(inset));
        let mut row_ix = 0;
        for (g, group) in groups.iter().enumerate() {
            if g > 0 {
                body = body.child(div().my(px(inset)).mx(px(inset * 2.)).h(px(1.)).bg(t.hairline));
            }
            for row in group {
                body = body.child(self.row(t, (ix, level), row_ix, row, phase, cx));
                row_ix += 1;
            }
        }
        // Capped to the window; past it the rows scroll.
        let border = t.style.border_width;
        let room = window.viewport_size().height.as_f32() - 2. * (MARGIN + border);
        let height = natural_height(t, &groups).min(room.max(t.style.row_h));
        let scroller = level.scroll.render_in_flow(("menu-rows", level.generation as usize), window, height, body);
        let scroller = if closing {
            scroller
        } else {
            scroller.on_scroll(cx.listener(move |this, e: &ScrollEvent, _, cx| {
                if let Some(l) = this.levels.get_mut(ix) {
                    l.scroll.wheel(e);
                    cx.notify();
                }
            }))
        };
        let (decel, accel) = (motion::emph_decel(), motion::emph_accel());
        let id = ElementId::Name(format!("menu-{}-{}", level.menu, level.generation).into());
        let panel = div()
            .id(id.clone())
            .min_w(px(MIN_W))
            .rounded(px(t.style.raised_radius))
            .bg(t.glass_raised)
            .border(px(border))
            .border_color(t.hairline)
            .shadow(shadows(t, t.style.raised_shadow, ShadowSize::Raised))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            // Clicks and hovers stop here instead of reaching what is under.
            .occlude()
            .child({
                let bounds = level.panel.clone();
                canvas(move |b, _, _| bounds.set(Some(b)), |_, _, _, _| {}).absolute().size_full()
            })
            .child(scroller)
            .with_animation(
                ElementId::Name(format!("{id:?}-{}", if closing { "out" } else { "in" }).into()),
                Animation::new(if closing { motion::FADE_OUT } else { motion::FADE_IN })
                    .with_easing(move |p| if closing { accel(p) } else { decel(p) }),
                move |d, p| {
                    let shown = if closing { 1. - p } else { p };
                    d.opacity(shown).mt(px(-4. * (1. - shown)))
                },
            );
        let placed = match level.at {
            At::Point(p) => anchored().position(p),
            // Lifted by the menu's inset and border: its first row lines up with the parent's.
            At::Beside(row) => anchored().attach(row, Anchor::TopRight).offset(point(px(space::S6), -px(space::S4 + 1.))),
        };
        deferred(placed.snap_to_window_with_margin(px(MARGIN)).child(panel)).with_priority(2).into_any_element()
    }

    fn row(&self, t: &Theme, (level, l): (usize, &Level), ix: usize, row: &MenuRow, phase: Phase, cx: &mut Context<Self>) -> impl IntoElement {
        let closing = phase != Phase::Open;
        let chosen = phase == Phase::Closing { chosen: Some(ix) };
        let lit = l.highlighted == Some(ix) && row.enabled;
        let bounds = l.rows.clone();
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
            .when(row.enabled && !closing, |d| d.cursor_pointer())
            .when(!closing, |d| {
                d.on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| this.pointer(level, ix, e.position, cx)))
                    .when(row.enabled, |d| d.on_click(cx.listener(move |this, _, _, cx| this.click(level, ix, cx))))
            })
            .child(
                canvas(move |b, _, _| { bounds.borrow_mut().insert(ix, b); }, |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(div().flex_1().whitespace_nowrap().child(row.title.clone()))
            .children(row.keys.clone().map(|k| {
                div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).whitespace_nowrap().child(k)
            }))
            .when(row.submenu.is_some(), |d| d.child(div().text_color(t.text_faint).child("›")))
    }
}

/// A separator between groups: its margins and its hairline.
fn separator_h(t: &Theme) -> f32 {
    2. * t.style.row_inset + 1.
}

/// A menu's height with every row shown, inside its border.
fn natural_height(t: &Theme, groups: &[Vec<MenuRow>]) -> f32 {
    let rows: usize = groups.iter().map(Vec::len).sum();
    2. * t.style.row_inset + rows as f32 * t.style.row_h + groups.len().saturating_sub(1) as f32 * separator_h(t)
}

/// Where row `row` (counted across the groups) starts, from the menu's top.
fn row_top(t: &Theme, groups: &[Vec<MenuRow>], row: usize) -> f32 {
    let (mut y, mut seen) = (t.style.row_inset, 0);
    for (g, group) in groups.iter().enumerate() {
        if g > 0 {
            y += separator_h(t);
        }
        if row < seen + group.len() {
            return y + (row - seen) as f32 * t.style.row_h;
        }
        y += group.len() as f32 * t.style.row_h;
        seen += group.len();
    }
    y
}

impl Render for MenuStack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.take_focus) {
            self.restore = window.focused(cx);
            window.focus(&self.focus, cx);
        }
        if std::mem::take(&mut self.give_back) && self.levels.is_empty() {
            // Unless what was chosen moved the focus on.
            if let Some(r) = self.restore.take()
                && self.focus.is_focused(window)
            {
                window.focus(&r, cx);
            }
        }
        let reduce = cx.reduce_motion();
        for l in self.levels.iter_mut() {
            l.scroll.tick(window, reduce);
        }
        let t = *cx.global::<Theme>();
        let mut out = Vec::new();
        if self.is_open() {
            out.push(backdrop(self.live_top, cx.entity().downgrade()));
        }
        for (ix, l) in self.levels.iter().enumerate() {
            out.push(self.panel(&t, ix, l, Phase::Open, window, cx));
        }
        for c in &self.closing {
            for (ix, l) in c.levels.iter().enumerate() {
                let chosen = c.chosen.filter(|(lv, _)| *lv == ix).map(|(_, r)| r);
                out.push(self.panel(&t, ix, l, Phase::Closing { chosen }, window, cx));
            }
        }
        // Takes no room where it sits; the menus draw above everything.
        div().absolute().size_0().track_focus(&self.focus).key_context("Menu").children(out)
    }
}

/// A click-catcher under open menus: a click anywhere else closes them and
/// does nothing more. `top` leaves room above it (the menu bar stays live).
fn backdrop(top: Pixels, stack: WeakEntity<MenuStack>) -> AnyElement {
    let dismiss = move |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| {
        stack.update(cx, |m, cx| m.close(cx)).ok();
    };
    deferred(
        anchored().position(Point::default()).child(
            div()
                .id("menu-backdrop")
                .mt(top)
                .w(px(BACKDROP))
                .h(px(BACKDROP))
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, dismiss.clone())
                .on_mouse_down(gpui::MouseButton::Right, dismiss),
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
    fn rows_lie_below_their_separators() {
        let t = Theme::dark();
        let groups = vec![vec![MenuRow::note("A"), MenuRow::new("a")], vec![MenuRow::new("b")]];
        let (inset, row_h) = (t.style.row_inset, t.style.row_h);
        assert_eq!(row_top(&t, &groups, 0), inset);
        assert_eq!(row_top(&t, &groups, 1), inset + row_h);
        assert_eq!(row_top(&t, &groups, 2), inset + 2. * row_h + separator_h(&t));
        assert_eq!(natural_height(&t, &groups), 2. * inset + 3. * row_h + separator_h(&t));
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
