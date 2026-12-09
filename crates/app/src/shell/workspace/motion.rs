//! The workspace's motion: docks sliding in and out, panes and tabs gliding
//! to where the layout puts them, and flashes in the tint of who made a
//! change. `animate` steps them all each frame.

use std::{collections::HashSet, time::Instant};

use gpui::{App, Context, SharedString, Window};
use yaat_ui::motion::{self, GLIDE_TAU, Glide};

use super::{Origin, Workspace, chrome::Chrome};
use crate::shell::layout::{DockSide, Layout, PaneId, Rect, Region, TabId};

/// A dock stays mounted while its close animation runs.
#[derive(Default)]
pub(super) struct DockAnim {
    pub(super) visible: bool,
    pub(super) mounted: bool,
    /// Bumped on each change: restarts the animation, cancels a stale unmount.
    pub(super) generation: usize,
}

/// An editor-area pane's drawn rect (unit space) and opacity, gliding
/// toward where the layout puts it.
pub(super) struct PaneAnim {
    rect: [Glide; 4],
    pub(super) opacity: Glide,
}

impl PaneAnim {
    pub(super) fn new(from: Rect, to: Rect, opacity_from: f32) -> Self {
        Self {
            rect: [
                Glide::from_to(from.x, to.x),
                Glide::from_to(from.y, to.y),
                Glide::from_to(from.w, to.w),
                Glide::from_to(from.h, to.h),
            ],
            opacity: Glide::from_to(opacity_from, 1.),
        }
    }

    pub(super) fn current(&self) -> Rect {
        let [x, y, w, h] = self.rect.map(|g| g.value);
        Rect { x, y, w, h }
    }

    fn aim(&mut self, to: Rect) {
        for (g, v) in self.rect.iter_mut().zip([to.x, to.y, to.w, to.h]) {
            g.target = v;
        }
    }

    fn tick(&mut self, dt: f32) -> bool {
        let mut moving = self.opacity.tick(dt, GLIDE_TAU);
        for g in &mut self.rect {
            moving |= g.tick(dt, GLIDE_TAU);
        }
        moving
    }

    fn snap(&mut self) {
        self.rect.iter_mut().for_each(Glide::snap);
        self.opacity.snap();
    }
}

/// A pane that left the layout: its empty island fades where it was while
/// its neighbours grow over it.
pub(super) struct Ghost {
    pub(super) rect: Rect,
    pub(super) opacity: Glide,
}

/// A tab's slot in its strip: slides when tabs open, close or reorder, and
/// grows in when it arrives.
pub(super) struct TabAnim {
    pane: PaneId,
    title: SharedString,
    pub(super) x: Glide,
    pub(super) w: Glide,
    pub(super) opacity: Glide,
}

/// A closed (or moved-away) tab shrinking out of its strip.
pub(super) struct LeavingTab {
    pub(super) pane: PaneId,
    pub(super) title: SharedString,
    pub(super) x: f32,
    pub(super) w: Glide,
    pub(super) opacity: Glide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Flash {
    Tab(TabId),
    Pane(PaneId),
}

/// How long a flash lingers: it fades by `e` every FLASH_TAU.
const FLASH_TAU: f32 = 0.22;

impl Workspace {
    /// Marks a change with its origin's tint, fading out.
    pub(super) fn flash(&mut self, what: Flash) {
        self.flashes.insert(what, (self.origin, Glide::from_to(1., 0.)));
    }

    pub(super) fn flash_level(&self, what: Flash) -> Option<(Origin, f32)> {
        self.flashes.get(&what).map(|(o, g)| (*o, g.value)).filter(|(_, v)| *v > 0.01)
    }

    pub(super) fn origin_color(&self, origin: Origin) -> gpui::Hsla {
        let o = self.theme.origin;
        match origin {
            Origin::User => o.user,
            Origin::System => o.system,
            Origin::Agent => o.agent,
        }
    }

    pub(super) fn sync_dock_anim(&mut self, side: DockSide, visible: bool, cx: &mut Context<Self>) {
        let anim = self.docks.get_mut(&side).unwrap();
        if anim.visible == visible {
            return;
        }
        anim.visible = visible;
        anim.generation += 1;
        anim.mounted = true;
        if visible {
            for pane in self.layout.panes_in(Region::Dock(side)) {
                self.flash(Flash::Pane(pane));
            }
        }
        let anim = self.docks.get_mut(&side).unwrap();
        if !visible {
            let generation = anim.generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::CLOSE).await;
                this.update(cx, |this, cx| {
                    let anim = this.docks.get_mut(&side).unwrap();
                    if anim.generation == generation {
                        anim.mounted = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Aims every pane and tab at where `shown` puts it and advances one
    /// frame. Returns true while anything still moves.
    pub(super) fn animate(&mut self, shown: &Layout, ghost_target: Option<Rect>, window: &Window, snap: bool, cx: &App) -> bool {
        let now = Instant::now();
        let dt = self.last_frame.map_or(0., |t| (now - t).as_secs_f32().min(0.05));

        let rects: Vec<_> = Region::ALL.into_iter().flat_map(|r| shown.pane_rects(r)).collect();
        let live: HashSet<PaneId> = rects.iter().map(|(id, _)| *id).collect();
        let gone: Vec<PaneId> = self.panes.keys().filter(|id| !live.contains(id)).copied().collect();
        for id in gone {
            let anim = self.panes.remove(&id).unwrap();
            self.ghosts.push(Ghost { rect: anim.current(), opacity: Glide::from_to(anim.opacity.value, 0.) });
        }
        let enter_from = self.enter_from.take();
        for (id, rect) in rects {
            self.panes
                .entry(id)
                .or_insert_with(|| match enter_from {
                    // A pane made by a drop starts where the ghost was.
                    Some(from) => PaneAnim::new(from, rect, 1.),
                    None => PaneAnim::new(rect, rect, 0.),
                })
                .aim(rect);
        }

        match ghost_target {
            Some(r) => {
                // Appearing from nothing: start in place, only fade in.
                if self.ghost.opacity.value < 0.05 {
                    self.ghost = PaneAnim::new(r, r, self.ghost.opacity.value);
                }
                self.ghost.aim(r);
                self.ghost.opacity.target = 1.;
            }
            None => self.ghost.opacity.target = 0.,
        }

        let strips = shown.all_panes();
        let mut seen = HashSet::new();
        for &pane in &strips {
            let slots = self.tab_slots(shown, pane, window, cx);
            // Keep the strip in range, and bring a newly active tab into view.
            let max = self.strip_max(shown, pane, window, cx);
            let width = self.strip_widths.borrow().get(&pane).copied();
            let active = shown.panes[&pane].active_tab();
            let newly_active = active.is_some() && self.strip_active.get(&pane).copied() != active;
            let scroll = self.strip_scroll.entry(pane).or_insert(Glide::new(0.));
            if newly_active
                && let (Some(width), Some((_, x, w))) =
                    (width, slots.iter().find(|(t, _, _)| Some(*t) == active))
            {
                let pad = self.theme.strip_pad();
                if *x - pad < scroll.target {
                    scroll.target = x - pad;
                } else if x + w + pad > scroll.target + width {
                    scroll.target = x + w + pad - width;
                }
            }
            scroll.target = scroll.target.clamp(0., max);
            if let Some(active) = active {
                self.strip_active.insert(pane, active);
                if newly_active {
                    self.flash(Flash::Tab(active));
                    self.flash(Flash::Pane(pane));
                }
            }
            for &(tab, x, w) in &slots {
                seen.insert(tab);
                let title = self.tab_title(tab, &shown.tabs[&tab], cx);
                let arriving = match self.tabs.get(&tab) {
                    None => true,
                    Some(anim) if anim.pane != pane => {
                        // Moved: shrink out of the old strip too.
                        self.leaving_tabs.push(LeavingTab {
                            pane: anim.pane,
                            title: anim.title.clone(),
                            x: anim.x.value,
                            w: Glide::from_to(anim.w.value, 0.),
                            opacity: Glide::from_to(anim.opacity.value, 0.),
                        });
                        true
                    }
                    Some(_) => false,
                };
                if arriving {
                    // Grows in at its slot while the others make room.
                    self.tabs.insert(
                        tab,
                        TabAnim { pane, title, x: Glide::new(x), w: Glide::from_to(0., w), opacity: Glide::from_to(0., 1.) },
                    );
                    self.flash(Flash::Tab(tab));
                    self.flash(Flash::Pane(pane));
                }
                let anim = self.tabs.get_mut(&tab).unwrap();
                anim.x.target = x;
                anim.w.target = w;
            }
            // The highlight glides to the active tab.
            if let Some((_, x, w)) = slots.iter().find(|(t, _, _)| Some(*t) == active) {
                let pill = self.pills.entry(pane).or_insert([Glide::new(*x), Glide::new(*w)]);
                pill[0].target = *x;
                pill[1].target = *w;
            } else {
                self.pills.remove(&pane);
            }
        }
        let closed: Vec<TabId> = self.tabs.keys().filter(|t| !seen.contains(t)).copied().collect();
        for tab in closed {
            let anim = self.tabs.remove(&tab).unwrap();
            self.flash(Flash::Pane(anim.pane));
            self.leaving_tabs.push(LeavingTab {
                pane: anim.pane,
                title: anim.title,
                x: anim.x.value,
                w: Glide::from_to(anim.w.value, 0.),
                opacity: Glide::from_to(anim.opacity.value, 0.),
            });
        }
        self.pills.retain(|pane, _| strips.contains(pane));
        // This frame has shown what the last action did.
        self.origin = Origin::System;
        self.strip_scroll.retain(|pane, _| strips.contains(pane));
        self.strip_active.retain(|pane, _| strips.contains(pane));

        let mut moving = if snap {
            self.ghost.snap();
            false
        } else {
            self.ghost.tick(dt)
        };
        for anim in self.panes.values_mut() {
            if snap {
                anim.snap();
            } else {
                moving |= anim.tick(dt);
            }
        }
        let glides = self
            .tabs
            .values_mut()
            .flat_map(|a| [&mut a.x, &mut a.w, &mut a.opacity])
            .chain(self.leaving_tabs.iter_mut().flat_map(|a| [&mut a.w, &mut a.opacity]))
            .chain(self.pills.values_mut().flat_map(|p| p.iter_mut()))
            .chain(self.strip_scroll.values_mut());
        for g in glides {
            if snap {
                g.snap();
            } else {
                moving |= g.tick(dt, GLIDE_TAU);
            }
        }
        self.leaving_tabs.retain(|t| t.opacity.value > 0.02);
        for (_, g) in self.flashes.values_mut() {
            if snap {
                g.snap();
            } else {
                moving |= g.tick(dt, FLASH_TAU);
            }
        }
        self.flashes.retain(|_, (_, g)| g.value > 0.01);
        for g in self.unsaved.values_mut() {
            if snap {
                g.snap();
            } else {
                moving |= g.tick(dt, GLIDE_TAU);
            }
        }
        for ghost in &mut self.ghosts {
            if snap {
                ghost.opacity.snap();
            } else {
                moving |= ghost.opacity.tick(dt, GLIDE_TAU * 0.6);
            }
        }
        self.ghosts.retain(|g| g.opacity.value > 0.01);
        self.last_frame = moving.then_some(now);
        moving
    }
}
