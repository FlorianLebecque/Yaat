//! Dragging tabs and resize handles: where a dragged tab would land and the
//! ghost showing it, the hidden docks' edge hints, the drop, dock and split
//! resizing, and scrolling a tab strip.

use yaat_ui::tracked::{label_text};
use gpui::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, ElementId, ScrollEvent, SharedString, TextRun, Window, div, font,
    prelude::*, px, relative,
};
use yaat_ui::{
    Theme,
    components::Surfaces,
    motion::{Enter, Glide},
    theme::{Style, fonts, space},
};

use super::{Origin, TAB_CLOSE, TAB_H, TAB_STRIP_H, Workspace, chrome::Chrome};
use crate::shell::layout::{Axis, DockSide, Edge, Layout, PaneId, Rect, Region, TabId, TabKind, Target, drop_edge};

const TAB_GAP: f32 = 2.;
/// Tab width beyond its title: left padding, gap, close button, right padding.
const TAB_CHROME: f32 = space::S12 + space::S6 + TAB_CLOSE + space::S6;
/// A hidden dock's edge hint: thickness, and its inset from the window edge.
const EDGE_HINT: f32 = 3.;
/// How close to the window edge a dragged tab opens a hidden dock.
const EDGE_ZONE: f32 = 44.;

/// What a dragged tab carries: a tab of a strip, or one to open where it
/// drops (a transcript dragged out of the agent graph).
#[derive(Clone)]
pub(crate) struct DraggedTab {
    pub(super) source: TabSource,
    pub(super) title: SharedString,
}

#[derive(Clone)]
pub(super) enum TabSource {
    Tab(TabId),
    Open(TabKind),
}

impl DraggedTab {
    pub(super) fn tab(tab: TabId, title: SharedString) -> Self {
        Self { source: TabSource::Tab(tab), title }
    }

    /// A tab of `kind`, titled `title`, to open where it drops.
    pub(crate) fn open(kind: TabKind, title: SharedString) -> Self {
        Self { source: TabSource::Open(kind), title }
    }

    /// The tab of a strip being dragged, if it is one.
    fn id(&self) -> Option<TabId> {
        match self.source {
            TabSource::Tab(tab) => Some(tab),
            TabSource::Open(_) => None,
        }
    }

    /// The chip under the pointer.
    pub(crate) fn chip(&self, cx: &mut App) -> Entity<TabChip> {
        let (title, theme) = (self.title.clone(), *cx.global::<Theme>());
        cx.new(|_| TabChip { title, theme })
    }
}

#[derive(Clone, Copy)]
pub(super) struct DockResize(pub(super) DockSide);

#[derive(Clone)]
pub(super) struct SplitResize {
    pub(super) region: Region,
    pub(super) path: Vec<usize>,
    pub(super) index: usize,
    pub(super) axis: Axis,
    /// The split's rect in unit space; resizing never moves it.
    pub(super) split: Rect,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum DragKind {
    /// A tab: of a strip, or `None` for one to open where it drops.
    Tab(Option<TabId>),
    Resize,
}

/// The chip under the pointer while a tab is dragged. It lifts in: fades up
/// from a little below, with a raised shadow.
pub(crate) struct TabChip {
    title: SharedString,
    theme: Theme,
}

impl Render for TabChip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        div()
            .h(px(TAB_H))
            .px(px(space::S12))
            .flex()
            .items_center()
            .raised_edged(&t, t.accent_fill_strong)
            .font_family(t.style.font_label)
            .text_size(px(fonts::BODY))
            .text_color(t.text)
            .child(label_text(&t, &self.title))
            .rise_in("chip-lift", space::S6)
    }
}

impl Workspace {
    /// The tab of a strip being dragged.
    pub(super) fn dragged_tab(&self, cx: &App) -> Option<TabId> {
        match self.drag.get() {
            Some(DragKind::Tab(tab)) if cx.has_active_drag() => tab,
            _ => None,
        }
    }

    /// A tab is being dragged: of a strip, or one to open where it drops.
    pub(super) fn dragging_tab(&self, cx: &App) -> bool {
        cx.has_active_drag() && matches!(self.drag.get(), Some(DragKind::Tab(_)))
    }

    pub(super) fn resizing(&self, cx: &App) -> bool {
        cx.has_active_drag() && self.drag.get() == Some(DragKind::Resize)
    }

    /// Where each tab of a pane sits in its strip: (tab, x, width).
    pub(super) fn tab_slots(&self, layout: &Layout, pane: PaneId, window: &Window, cx: &App) -> Vec<(TabId, f32, f32)> {
        let mut x = self.theme.strip_pad();
        layout.panes[&pane]
            .tabs
            .iter()
            .map(|&tab| {
                // Measured as drawn: the label font, in capitals if the style says.
                let title = self.tab_title(tab, &layout.tabs[&tab], cx);
                let title = self.theme.style.label(&title).into_owned();
                let run = TextRun {
                    len: title.len(),
                    font: font(self.theme.style.font_label),
                    color: self.theme.text,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let text_w = window
                    .text_system()
                    .layout_line(&title, px(fonts::BODY), &[run], None)
                    .width
                    .as_f32()
                    + Style::tracking_extra(&title, fonts::BODY, self.theme.style.label_tracking);
                let w = (text_w + TAB_CHROME).ceil();
                let slot = (tab, x, w);
                x += w + TAB_GAP;
                slot
            })
            .collect()
    }

    /// Pixel rects of the committed layout, for hit-testing drops. Measured
    /// against the committed layout, never the preview, so a preview can't
    /// move the target out from under the pointer.
    fn committed_rects(&self, main: Rect) -> (Vec<(DockSide, Rect)>, Rect) {
        let (gap, l) = (self.theme.style.panel_gap, &self.layout);
        let inner = Rect { x: main.x + gap, y: main.y, w: main.w - 2. * gap, h: main.h - gap };
        let mut center = inner;
        let mut docks = Vec::new();
        if l.dock_visible(DockSide::Left) {
            let size = l.left.size;
            docks.push((DockSide::Left, Rect { w: size, ..inner }));
            center.x += size + gap;
            center.w -= size + gap;
        }
        if l.dock_visible(DockSide::Right) {
            let size = l.right.size;
            docks.push((DockSide::Right, Rect { x: inner.x + inner.w - size, w: size, ..inner }));
            center.w -= size + gap;
        }
        if l.dock_visible(DockSide::Bottom) {
            let size = l.bottom.size;
            docks.push((DockSide::Bottom, Rect { y: center.y + center.h - size, h: size, ..center }));
            center.h -= size + gap;
        }
        (docks, center)
    }

    /// `tab`: the strip's tab being dragged, if it is one.
    fn hit_test(&self, tab: Option<TabId>, main: Rect, x: f32, y: f32, window: &Window, cx: &App) -> Option<Target> {
        let l = &self.layout;
        if !main.contains(x, y) {
            return None;
        }
        // Near a window edge whose dock is hidden: open it.
        if !l.dock_visible(DockSide::Left) && x < main.x + EDGE_ZONE {
            return Some(Target::Dock(DockSide::Left));
        }
        if !l.dock_visible(DockSide::Right) && x > main.x + main.w - EDGE_ZONE {
            return Some(Target::Dock(DockSide::Right));
        }
        let (docks, center) = self.committed_rects(main);
        if !l.dock_visible(DockSide::Bottom)
            && y > main.y + main.h - EDGE_ZONE
            && x >= center.x
            && x < center.x + center.w
        {
            return Some(Target::Dock(DockSide::Bottom));
        }

        let in_strip = |pane: PaneId, r: Rect| {
            (y < r.y + TAB_STRIP_H).then(|| {
                let local = x - r.x + self.strip_offset(pane);
                let index = self
                    .tab_slots(l, pane, window, cx)
                    .iter()
                    .filter(|(t, sx, w)| Some(*t) != tab && sx + w / 2. < local)
                    .count();
                // `index` counts the other tabs. In its own strip the
                // dragged tab still holds a slot, which `move_tab` removes
                // first: step over it when it sits before the drop point.
                let own = l.panes[&pane].tabs.iter().position(|t| Some(*t) == tab);
                let index = match own {
                    Some(o) if o <= index => index + 1,
                    _ => index,
                };
                Target::Pane { pane, index: Some(index) }
            })
        };

        let regions = docks.into_iter().map(|(side, r)| (Region::Dock(side), r)).chain([(Region::Center, center)]);
        for (region, area) in regions {
            for (pane, unit) in l.pane_rects(region) {
                let r = unit.within(area);
                if !r.contains(x, y) {
                    continue;
                }
                if let Some(strip) = in_strip(pane, r) {
                    return Some(strip);
                }
                return Some(match drop_edge(r, x, y, region.split_axis()) {
                    Some(edge) => Target::Split { pane, edge },
                    None => Target::Pane { pane, index: None },
                });
            }
        }
        None
    }

    pub(super) fn on_tab_drag_move(&mut self, event: &DragMoveEvent<DraggedTab>, window: &mut Window, cx: &mut Context<Self>) {
        let dragged = event.drag(cx).clone();
        let tab = dragged.id();
        // A drag from outside the strips tells the workspace here.
        self.drag.set(Some(DragKind::Tab(tab)));
        let b = event.bounds;
        let main = Rect {
            x: b.left().as_f32(),
            y: b.top().as_f32(),
            w: b.size.width.as_f32(),
            h: b.size.height.as_f32(),
        };
        self.main_px = main;
        let p = event.event.position;
        let target = self.hit_test(tab, main, p.x.as_f32(), p.y.as_f32(), window, cx);
        // A target that changes nothing previews nothing.
        let target = target.filter(|t| {
            let mut after = self.layout.clone();
            match &dragged.source {
                TabSource::Tab(tab) => after.move_tab(*tab, *t),
                TabSource::Open(kind) => _ = after.open_at(kind.clone(), *t),
            }
            after != self.layout
        });
        if target != self.drop_target {
            self.drop_target = target;
            cx.notify();
        }
    }

    pub(super) fn on_tab_drop(&mut self, dragged: &DraggedTab, cx: &mut Context<Self>) {
        if let Some(target) = self.drop_target.take() {
            self.origin = Origin::User;
            if let Target::Split { pane, .. } = target
                && let Some(area) = self.layout.region_of(pane).and_then(|r| self.region_px(r))
            {
                // The new pane takes over from the ghost, where it already is.
                let g = self.ghost.current();
                self.enter_from = Some(Rect {
                    x: (g.x - area.x) / area.w,
                    y: (g.y - area.y) / area.h,
                    w: g.w / area.w,
                    h: g.h / area.h,
                });
            }
            match &dragged.source {
                TabSource::Tab(tab) => self.layout.move_tab(*tab, target),
                TabSource::Open(kind) => {
                    if let Some(tab) = self.layout.open_at(kind.clone(), target) {
                        self.tab_titles.insert(tab, dragged.title.clone());
                        self.focus_tab = Some(tab);
                    }
                }
            }
            self.changed(cx);
        }
    }

    pub(super) fn strip_offset(&self, pane: PaneId) -> f32 {
        self.strip_scroll.get(&pane).map_or(0., |g| g.value)
    }

    /// A region's committed rect in window pixels.
    fn region_px(&self, region: Region) -> Option<Rect> {
        let (docks, center) = self.committed_rects(self.main_px);
        match region {
            Region::Center => Some(center),
            Region::Dock(side) => docks.into_iter().find(|(s, _)| *s == side).map(|(_, r)| r),
        }
    }

    /// Where the ghost goes for a target, in window pixels.
    pub(super) fn ghost_rect(&self, target: Target, window: &Window, cx: &App) -> Option<Rect> {
        let gap = self.theme.style.panel_gap;
        let half = gap / 2.;
        let main = self.main_px;
        let (_, center) = self.committed_rects(main);
        // A pane's island, without the gaps around it.
        let island = |pane: PaneId| -> Option<Rect> {
            let region = self.layout.region_of(pane)?;
            let area = self.region_px(region)?;
            let (_, u) = self.layout.pane_rects(region).into_iter().find(|(p, _)| *p == pane)?;
            let mut r = u.within(area);
            let edge = 1e-3;
            if u.x > edge {
                r.x += half;
                r.w -= half;
            }
            if u.x + u.w < 1. - edge {
                r.w -= half;
            }
            if u.y > edge {
                r.y += half;
                r.h -= half;
            }
            if u.y + u.h < 1. - edge {
                r.h -= half;
            }
            Some(r)
        };
        Some(match target {
            Target::Pane { pane, index: None } => island(pane)?,
            Target::Pane { pane, index: Some(i) } => {
                let r = island(pane)?;
                let slots = self.tab_slots(&self.layout, pane, window, cx);
                let x = match slots.get(i) {
                    Some((_, x, _)) => x - TAB_GAP / 2.,
                    None => slots.last().map_or(self.theme.strip_pad(), |(_, x, w)| x + w + TAB_GAP / 2.),
                } - self.strip_offset(pane);
                Rect { x: r.x + x - 1., y: r.y + (TAB_STRIP_H - TAB_H) / 2., w: 2., h: TAB_H }
            }
            Target::Split { pane, edge } => {
                let r = island(pane)?;
                match edge {
                    Edge::Left => Rect { w: r.w / 2. - half, ..r },
                    Edge::Right => Rect { x: r.x + r.w / 2. + half, w: r.w / 2. - half, ..r },
                    Edge::Top => Rect { h: r.h / 2. - half, ..r },
                    Edge::Bottom => Rect { y: r.y + r.h / 2. + half, h: r.h / 2. - half, ..r },
                }
            }
            Target::Dock(side) => {
                let size = self.layout.dock(side).size;
                match side {
                    DockSide::Left => Rect { x: main.x + gap, y: main.y, w: size, h: main.h - gap },
                    DockSide::Right => Rect { x: main.x + main.w - gap - size, y: main.y, w: size, h: main.h - gap },
                    DockSide::Bottom => Rect { y: center.y + center.h - size, h: size, ..center },
                }
            }
        })
    }

    pub(super) fn resize_dock(&mut self, event: &DragMoveEvent<DockResize>, cx: &mut Context<Self>) {
        let side = event.drag(cx).0;
        let b = event.bounds;
        let p = event.event.position;
        // The pointer holds the handle's centre: the middle of the gap, or,
        // flush, the hairline.
        let gap = self.theme.style.panel_gap;
        let half = gap / 2.;
        let (size, max) = match side {
            DockSide::Left => ((p.x - b.left()).as_f32() - gap - half, b.size.width.as_f32() * 0.6),
            DockSide::Right => ((b.right() - p.x).as_f32() - gap - half, b.size.width.as_f32() * 0.6),
            DockSide::Bottom => ((b.bottom() - p.y).as_f32() - gap - half, b.size.height.as_f32() * 0.7),
        };
        self.layout.resize_dock(side, size, max);
        self.changed(cx);
    }

    pub(super) fn resize_split(&mut self, region: Region, event: &DragMoveEvent<SplitResize>, cx: &mut Context<Self>) {
        let drag = event.drag(cx).clone();
        // Every region listens; only the one being resized answers.
        if drag.region != region {
            return;
        }
        let (b, p) = (event.bounds, event.event.position);
        let fraction = match drag.axis {
            Axis::Row => ((p.x - b.left()) / b.size.width - drag.split.x) / drag.split.w,
            Axis::Column => ((p.y - b.top()) / b.size.height - drag.split.y) / drag.split.h,
        };
        self.layout.resize_split(drag.region, &drag.path, drag.index, fraction);
        self.changed(cx);
    }

    /// Wheel or touchpad over a tab strip scrolls it sideways. A plain wheel
    /// (vertical) counts as horizontal here.
    pub(super) fn on_strip_scroll(&mut self, pane: PaneId, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let d = event.delta.pixel_delta(px(TAB_H));
        let (dx, dy) = (d.x.as_f32(), d.y.as_f32());
        let delta = -if dx.abs() > dy.abs() { dx } else { dy };
        let max = self.strip_max(&self.layout, pane, window, cx);
        let scroll = self.strip_scroll.entry(pane).or_insert(Glide::new(0.));
        scroll.target = (scroll.target + delta).clamp(0., max);
        if event.delta.precise() {
            // A touchpad already moves smoothly: follow it directly.
            scroll.snap();
        }
        cx.notify();
    }

    /// How far a strip can scroll: its tabs' width past its visible width.
    pub(super) fn strip_max(&self, layout: &Layout, pane: PaneId, window: &Window, cx: &App) -> f32 {
        let width = self.strip_widths.borrow().get(&pane).copied().unwrap_or(f32::MAX);
        let content = self.tab_slots(layout, pane, window, cx).last().map_or(0., |(_, x, w)| x + w + self.theme.strip_pad());
        (content - width).max(0.)
    }

    /// While a tab is dragged, each hidden dock shows a faint bar at its
    /// window edge: bring the tab there to open it.
    pub(super) fn render_edge_hints(&self, shown: &Layout) -> Vec<AnyElement> {
        let t = self.theme;
        // Bottom: centred in the gap below the panels; flush, on the edge.
        let bottom = ((t.style.panel_gap - EDGE_HINT) / 2.).max(0.);
        DockSide::ALL
            .into_iter()
            .filter(|s| !shown.dock_visible(*s) && !self.layout.dock_visible(*s))
            .map(|side| {
                div()
                    .absolute()
                    .rounded_full()
                    .bg(t.accent_fill_strong)
                    .map(|d| match side {
                        DockSide::Left => d.left(px(EDGE_HINT)).top(relative(0.3)).bottom(relative(0.3)).w(px(EDGE_HINT)),
                        DockSide::Right => d.right(px(EDGE_HINT)).top(relative(0.3)).bottom(relative(0.3)).w(px(EDGE_HINT)),
                        DockSide::Bottom => d.bottom(px(bottom)).left(relative(0.35)).right(relative(0.35)).h(px(EDGE_HINT)),
                    })
                    .fade_in(ElementId::NamedInteger("edge-hint".into(), side as u64))
                    .into_any_element()
            })
            .collect()
    }

    /// The drop ghost: a translucent accent island, or a caret between tabs.
    pub(super) fn render_ghost(&self) -> Option<AnyElement> {
        let opacity = self.ghost.opacity.value;
        if opacity < 0.01 {
            return None;
        }
        let t = self.theme;
        let r = self.ghost.current();
        let main = self.main_px;
        let caret = r.w < 4.;
        Some(
            div()
                .absolute()
                .left(px(r.x - main.x))
                .top(px(r.y - main.y))
                .w(px(r.w.max(0.)))
                .h(px(r.h.max(0.)))
                .rounded(px((r.w.min(r.h) / 2.).min(t.style.panel_radius)))
                .opacity(opacity)
                .map(|d| {
                    if caret {
                        d.bg(t.accent)
                    } else {
                        d.bg(t.accent_fill).border_1().border_color(t.accent_fill_strong)
                    }
                })
                .into_any_element(),
        )
    }
}
