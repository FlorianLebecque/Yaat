//! Drawing the workspace: the docks, the editor area's panes and their tab
//! strips, the resize handles, and the root `Render`.

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, CursorStyle, Div, DragMoveEvent, ElementId, EmptyView,
    FontWeight, MouseButton, ScrollEvent, SharedString, Window, canvas, div, prelude::*, px, relative,
};
use yaat_ui::{
    Theme,
    components::{IconShape, ShadowSize, glass, icon_button_base, shadows},
    motion::{self, Enter},
    theme::{fonts, space},
};

use super::{
    Origin, TAB_CLOSE, TAB_H, TAB_STRIP_H, Workspace,
    chrome::Chrome,
    drag::{DockResize, DragKind, DraggedTab, SplitResize, TabChip},
    menus,
    motion::Flash,
    tabs::Item,
};
use crate::{
    agent::sounds::Tune,
    agent::sessions::OpenAgent,
    editor::{ActiveEditor, Editor},
    shell::appearance,
    shell::layout::{Axis, DockSide, Layout, PaneId, Rect, Region, TabId, TabKind},
    shell::registry::{self, RunCommand},
    terminal::list::OpenTerminal,
};

/// A tab's unsaved dot, full size (it grows in from half).
const UNSAVED_DOT: f32 = 8.;
/// A resize handle's grip: length and thickness.
const GRIP_LEN: f32 = 40.;
const GRIP_W: f32 = 2.;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        appearance::step(window, cx);
        self.theme = *cx.global::<Theme>();
        // A marked tab shown (or closed) is seen.
        let l = &self.layout;
        self.marks.retain(|tab, _| l.tabs.contains_key(tab) && !l.shows(*tab));
        self.refresh_menu_keys(cx);
        let t = self.theme;
        // Status items read the file shown in the editor area.
        let active = match self.layout.panes.get(&self.layout.active_center).and_then(|p| p.active_tab()).and_then(|tab| self.items.get(&tab)) {
            Some(Item::Editor(e)) => Some(e.downgrade()),
            _ => None,
        };
        let id = |a: &Option<gpui::WeakEntity<Editor>>| a.as_ref().map(|w| w.entity_id());
        if cx.try_global::<ActiveEditor>().map(|a| id(&a.0)) != Some(id(&active)) {
            cx.set_global(ActiveEditor(active));
        }
        // A drag that ended without a drop (released outside, cancelled).
        if self.drop_target.is_some() && !cx.has_active_drag() {
            self.drop_target = None;
        }
        let shown = self.layout.clone();
        let ghost_target = match (self.dragged_tab(cx), self.drop_target) {
            (Some(_), Some(target)) => self.ghost_rect(target, window),
            _ => None,
        };

        for pane in shown.all_panes() {
            if let Some(tab) = shown.panes[&pane].active_tab() {
                self.ensure_item(tab, &shown.tabs[&tab], cx);
            }
        }
        if let Some(tab) = self.focus_tab.take() {
            let focus = match self.items.get(&tab) {
                Some(Item::Editor(editor)) => Some(editor.read(cx).focus_handle()),
                Some(Item::Terminal(view)) => Some(view.read(cx).focus_handle()),
                Some(Item::Projects(view)) => Some(view.read(cx).focus_handle(cx)),
                _ => None,
            };
            if let Some(focus) = focus {
                window.focus(&focus, cx);
            }
        }
        if std::mem::take(&mut self.refocus) {
            window.focus(&self.focus, cx);
        }
        if let Some(path) = self.switch_to.take() {
            // Not while this workspace is being drawn: once it is done.
            window.defer(cx, move |window, cx| {
                window.replace_root(cx, |window, cx| Workspace::new(path, window, cx));
            });
        }
        if let Some(tab) = self.focus_agent.take()
            && let Some(Item::Agent(view)) = self.items.get(&tab)
        {
            let focus = view.read(cx).input_focus(cx);
            window.focus(&focus, cx);
        }
        if std::mem::take(&mut self.focus_terminal)
            && let Some(tab) = shown.panes[&shown.dock_pane(DockSide::Bottom)].active_tab()
            && let Some(Item::Terminal(view)) = self.items.get(&tab)
        {
            let focus = view.read(cx).focus_handle();
            window.focus(&focus, cx);
        }
        let active_file = self.active_file();
        let agents: Vec<OpenAgent> = shown
            .tabs
            .iter()
            .filter(|(_, k)| **k == TabKind::Agent)
            .map(|(&tab, kind)| OpenAgent {
                tab,
                title: self.tab_title(tab, kind),
                session: match self.items.get(&tab) {
                    Some(Item::Agent(v)) => v.read(cx).session_id(),
                    _ => None,
                },
            })
            .collect();
        let terminals: Vec<OpenTerminal> = shown
            .tabs
            .iter()
            .filter(|(_, k)| **k == TabKind::Terminal)
            .map(|(&tab, kind)| OpenTerminal {
                tab,
                title: self.tab_title(tab, kind),
                place: match shown.pane_of(tab).and_then(|p| shown.dock_of(p)) {
                    Some(DockSide::Left) => "left",
                    Some(DockSide::Right) => "right",
                    Some(DockSide::Bottom) => "bottom",
                    None => "editor",
                }
                .into(),
            })
            .collect();
        for item in self.items.values() {
            match item {
                Item::Tree(tree) => tree.update(cx, |tree, cx| tree.set_selected(active_file.clone(), cx)),
                Item::Sessions(view) => view.update(cx, |view, cx| view.set_open(agents.clone(), cx)),
                Item::Terminals(view) => view.update(cx, |view, cx| view.set_open(terminals.clone(), cx)),
                _ => {}
            }
        }
        for side in DockSide::ALL {
            self.sync_dock_anim(side, shown.dock_visible(side), cx);
        }
        // Resizing is direct manipulation: no easing between pointer and pane.
        let snap = cx.reduce_motion() || self.resizing(cx);
        if self.animate(&shown, ghost_target, window, snap) {
            window.request_animation_frame();
        }

        let dragging = self.dragged_tab(cx).is_some();
        div()
            .track_focus(&self.focus)
            // Keybindings arrive as commands, run on the user's behalf.
            .on_action(cx.listener(|this, action: &RunCommand, window, cx| {
                if let Err(e) = registry::run(&action.id, Origin::User, this, window, cx) {
                    eprintln!("scroll: command {}: {e:?}", action.id);
                }
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedTab, _, cx| this.on_tab_drop(dragged, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.backdrop)
            .text_color(t.text)
            .font_family(t.style.font_ui)
            .line_height(relative(1.4))
            .child(self.render_titlebar(window, cx))
            .child(div().flex_1().min_h_0().flex().child(self.render_activity_bar(cx)).child(
                div()
                    .id("main")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .px(px(t.style.panel_gap))
                    .pb(px(t.style.panel_gap))
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DockResize>, _, cx| {
                        this.resize_dock(event, cx)
                    }))
                    .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedTab>, window, cx| {
                        this.on_tab_drag_move(event, window, cx)
                    }))
                    .children(self.render_dock(&shown, DockSide::Left, window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .relative()
                            .child(self.render_region(&shown, Region::Center, window, cx).flex_1().min_h_0())
                            .children(self.render_dock(&shown, DockSide::Bottom, window, cx))
                            .children(self.render_left_dock_handle()),
                    )
                    .children(self.render_dock(&shown, DockSide::Right, window, cx))
                    .when(dragging, |d| d.children(self.render_edge_hints(&shown)))
                    .children(self.render_ghost()),
            ))
            .child(self.render_status_bar(cx))
            .child(self.menus.stack.clone())
    }
}

impl Workspace {
    #[allow(clippy::too_many_arguments)]
    fn render_tab(
        &self,
        shown: &Layout,
        pane: PaneId,
        tab: TabId,
        width: f32,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let title = self.tab_title(tab, &shown.tabs[&tab]);
        let unsaved = self.unsaved_level(&shown.tabs[&tab]);
        let group: SharedString = format!("tab-{tab}").into();
        let flag = self.drag.clone();
        let dragged = self.dragged_tab(cx) == Some(tab);
        let anim = self.tabs.get(&tab);
        let x = anim.map_or(0., |a| a.x.value) - self.strip_offset(pane);
        let width = anim.map_or(width, |a| a.w.value);
        let arrive = anim.map_or(1., |a| a.opacity.value);
        let flash = self.flash_level(Flash::Tab(tab)).map(|(o, v)| {
            let c = self.origin_color(o);
            gpui::Hsla { a: c.a * 0.32 * v, ..c }
        });
        // A tab partly scrolled out of the strip dims: there is more that way.
        let strip_w = self.strip_widths.borrow().get(&pane).copied().unwrap_or(f32::MAX);
        let shown_w = (x + width).min(strip_w) - x.max(0.);
        let edge_dim = (0.4 + 0.6 * (shown_w / width.max(1.)).clamp(0., 1.)) * arrive;
        // An agent that finished or needs the user while not shown: a dot in
        // the agent's colour, and a tint over the tab when it waits on them.
        let mark = self.marks.get(&tab).copied();
        let agent = t.origin.agent;
        div()
            .id(ElementId::NamedInteger("tab".into(), tab))
            .group(group.clone())
            .absolute()
            .top(px((TAB_STRIP_H - TAB_H) / 2.))
            .left(px(x))
            .opacity(edge_dim)
            .w(px(width))
            .h(px(TAB_H))
            .pl(px(space::S12))
            .pr(px(space::S6))
            .flex()
            .items_center()
            .gap(px(space::S6))
            .rounded(px(t.style.row_radius))
            .cursor_pointer()
            .font_family(t.style.font_label)
            .text_size(px(fonts::BODY))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_color(if active { t.text } else { t.text_muted })
            .when(!active && !dragged, |d| d.hover(|d| d.bg(t.card_hover)))
            .when(mark == Some(Tune::NeedsYou), |d| d.bg(gpui::Hsla { a: agent.a * 0.2, ..agent }))
            .when_some(flash, |d, c| d.bg(c))
            .when(dragged, |d| d.opacity(0.35 * edge_dim))
            .when(mark.is_some(), |d| d.child(div().flex_none().size(px(UNSAVED_DOT)).rounded_full().bg(agent)))
            .child(t.style.label(&title).into_owned())
            .child(
                icon_button_base(&t, ElementId::NamedInteger("tab-close".into(), tab), TAB_CLOSE, IconShape::Square, false)
                    .relative()
                    .text_color(t.text_faint)
                    // Unsaved: a dot in the close button's place, which the
                    // close button takes back on hover.
                    .child(
                        div()
                            .absolute()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(unsaved)
                            .group_hover(group.clone(), |s| s.opacity(0.))
                            .child(
                                div()
                                    .size(px(UNSAVED_DOT * (1. + unsaved) / 2.))
                                    .rounded_full()
                                    .bg(if active { t.text } else { t.text_muted }),
                            ),
                    )
                    .child(
                        div()
                            .opacity(if active { 1. - unsaved } else { 0. })
                            .group_hover(group, |s| s.opacity(1.))
                            .child("×"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.origin = Origin::User;
                        this.close_tab(tab, cx);
                    })),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.origin = Origin::User;
                this.activate_tab(tab, cx)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_context_menu(menus::MenuTarget::Tab(tab), e.position, cx);
            }))
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, _, cx| {
                this.origin = Origin::User;
                this.close_tab(tab, cx)
            }))
            .on_drag(DraggedTab { tab, title }, move |dragged, _, _, cx| {
                flag.set(Some(DragKind::Tab(dragged.tab)));
                let title = dragged.title.clone();
                cx.new(|_| TabChip { title, theme: t })
            })
            .into_any_element()
    }

    /// A pane's island: its tab strip over the active tab's view. `dock` is
    /// None for editor-area panes.
    fn render_pane(&self, shown: &Layout, pane_id: PaneId, dock: Option<DockSide>, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let pane = &shown.panes[&pane_id];
        let accent = dock.is_none() && pane_id == shown.active_center;
        let tabs: Vec<AnyElement> = self
            .tab_slots(shown, pane_id, window)
            .into_iter()
            .enumerate()
            .map(|(ix, (tab, _, w))| self.render_tab(shown, pane_id, tab, w, ix == pane.active, cx))
            .collect();

        let widths = self.strip_widths.clone();
        let strip = div()
            .id(ElementId::NamedInteger("strip".into(), pane_id))
            .relative()
            .h(px(TAB_STRIP_H))
            .flex_none()
            .overflow_hidden()
            .border_b_1()
            .border_color(t.hairline)
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                this.on_strip_scroll(pane_id, event, window, cx)
            }))
            .child(
                canvas(
                    move |bounds, _, _| {
                        widths.borrow_mut().insert(pane_id, bounds.size.width.as_f32());
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .children(self.pills.get(&pane_id).map(|[x, w]| {
                div()
                    .absolute()
                    .top(px((TAB_STRIP_H - TAB_H) / 2.))
                    .left(px(x.value - self.strip_offset(pane_id)))
                    .w(px(w.value))
                    .h(px(TAB_H))
                    .rounded(px(t.style.row_radius))
                    .bg(if accent { t.accent_fill } else { t.card })
            }))
            .children(self.leaving_tabs.iter().filter(|l| l.pane == pane_id).map(|l| {
                div()
                    .absolute()
                    .top(px((TAB_STRIP_H - TAB_H) / 2.))
                    .left(px(l.x - self.strip_offset(pane_id)))
                    .w(px(l.w.value))
                    .h(px(TAB_H))
                    .pl(px(space::S12))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(t.style.font_label)
                    .text_size(px(fonts::BODY))
                    .text_color(t.text_muted)
                    .opacity(l.opacity.value)
                    .child(t.style.label(&l.title).into_owned())
            }))
            .children(tabs)
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                this.open_context_menu(menus::MenuTarget::Strip(pane_id), e.position, cx);
            }));

        let content = match pane.active_tab().and_then(|tab| self.items.get(&tab)) {
            // Switching tabs: the new content fades in.
            Some(item) => div()
                .size_full()
                .child(item.view())
                .fade_in(ElementId::NamedInteger(format!("content-{pane_id}").into(), pane.active_tab().unwrap_or(0)))
                .into_any_element(),
            None if dock.is_none() => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(space::S8))
                .child(
                    div()
                        .font_family(t.style.font_display)
                        .text_size(px(fonts::HEADING))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child("Yaat"),
                )
                .child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child("Open a file from the tree"))
                .into_any_element(),
            None => div().into_any_element(),
        };

        let flush = t.style.flush();
        let island = match dock {
            Some(_) => glass(&t),
            None => div()
                .rounded(px(t.style.panel_radius))
                .overflow_hidden()
                .bg(t.editor)
                .border(px(t.style.panel_border))
                .border_color(t.hairline)
                .shadow(shadows(&t, t.style.panel_shadow, ShadowSize::Panel)),
        };
        // Flush, the dividers between panes are drawn by `render_region` and
        // `render_dock`, not by each pane's own border; nor do flush panes
        // cast shadows over their neighbours.
        let island =
            if flush { island.border_0().shadow_none().relative().rounded(px(t.style.panel_radius)) } else { island };
        let flash = self.flash_level(Flash::Pane(pane_id)).map(|(o, v)| {
            let c = self.origin_color(o);
            gpui::Hsla { a: c.a * 0.55 * v, ..c }
        });
        island
            .size_full()
            .flex()
            .flex_col()
            .font_family(t.style.font_ui)
            .when_some(flash.filter(|_| !flush), |d, c| d.border_color(c))
            .when(dock.is_none(), |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.layout.active_center != pane_id {
                            this.origin = Origin::User;
                            this.layout.active_center = pane_id;
                            this.changed(cx);
                        }
                    }),
                )
            })
            .child(strip)
            .child({
                let file_tab = pane.active_tab().filter(|t| matches!(shown.tabs.get(t), Some(TabKind::File(_))));
                // Agents and previews: their text's menu, when it selects.
                let text_tab = pane.active_tab().filter(|t| matches!(shown.tabs.get(t), Some(TabKind::Agent | TabKind::Viewer { .. })));
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(content)
                    .when_some(file_tab, |d, tab| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.open_context_menu(menus::MenuTarget::Editor(tab), e.position, cx);
                            }),
                        )
                    })
                    .when_some(text_tab, |d, tab| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                                this.open_context_menu(menus::MenuTarget::Text(tab), e.position, cx);
                            }),
                        )
                    })
            })
            // Flush, a pane has no border of its own to flash: an outline
            // just inside its edge flashes instead.
            .when_some(flash.filter(|_| flush), |d, c| {
                d.child(div().absolute().top_0().left_0().size_full().border_1().border_color(c))
            })
    }

    /// A region: panes placed at their gliding rects, ghosts of removed panes
    /// under them, resize handles between them.
    fn render_region(&self, shown: &Layout, region: Region, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = self.theme;
        let (half, flush) = (t.style.panel_gap / 2., t.style.flush());
        // Gaps sit between panes, not at the area's outer edges. Flush, a
        // `panel_border` wide divider on a pane's left and top inner edges
        // parts it from the pane before: one line per seam.
        let divider = px(t.style.panel_border);
        let place = |d: Div, r: Rect| {
            let edge = 1e-3;
            d.absolute()
                .left(relative(r.x))
                .top(relative(r.y))
                .w(relative(r.w.max(0.)))
                .h(relative(r.h.max(0.)))
                .when(r.x > edge, |d| d.pl(px(half)))
                .when(r.x + r.w < 1. - edge, |d| d.pr(px(half)))
                .when(r.y > edge, |d| d.pt(px(half)))
                .when(r.y + r.h < 1. - edge, |d| d.pb(px(half)))
                .when(flush, |d| {
                    d.border_color(t.hairline)
                        .when(r.x > edge, |d| d.border_l(divider))
                        .when(r.y > edge, |d| d.border_t(divider))
                })
        };

        let ghosts = self.ghosts.iter().map(|g| {
            place(div(), g.rect).opacity(g.opacity.value).child(
                div()
                    .size_full()
                    .rounded(px(t.style.panel_radius))
                    .bg(t.editor)
                    .border(divider)
                    .border_color(t.hairline),
            )
        });
        let dock = match region {
            Region::Dock(side) => Some(side),
            Region::Center => None,
        };
        let panes = shown.panes_in(region).into_iter().filter_map(|pane| {
            let anim = self.panes.get(&pane)?;
            Some(
                place(div(), anim.current())
                    .id(ElementId::NamedInteger("pane".into(), pane))
                    .opacity(anim.opacity.value)
                    .child(self.render_pane(shown, pane, dock, window, cx)),
            )
        });
        let panes: Vec<_> = panes.collect();
        let handles: Vec<AnyElement> = if self.dragged_tab(cx).is_some() {
            Vec::new()
        } else {
            shown
                .handles(region)
                .into_iter()
                .map(|h| {
                    let row = h.axis == Axis::Row;
                    let id = ElementId::Name(format!("split-handle-{region:?}-{:?}-{}", h.path, h.index).into());
                    let value = SplitResize { region, path: h.path.clone(), index: h.index, axis: h.axis, split: h.split };
                    // Centred on the seam: filling the gap, or, flush,
                    // straddling the hairline.
                    let grab = t.handle_w() / 2.;
                    let handle = self.render_handle(id, row, value).absolute();
                    let handle = if row {
                        handle.left(relative(h.at)).ml(px(-grab)).top(relative(h.split.y)).h(relative(h.split.h))
                    } else {
                        handle.top(relative(h.at)).mt(px(-grab)).left(relative(h.split.x)).w(relative(h.split.w))
                    };
                    handle.into_any_element()
                })
                .collect()
        };

        // Ghosts belong to whichever region they left; draw them only where
        // they are not under a dock's opposite gap: the editor area.
        let ghosts: Vec<_> = if region == Region::Center { ghosts.collect() } else { Vec::new() };
        div()
            .relative()
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<SplitResize>, _, cx| {
                this.resize_split(region, event, cx)
            }))
            .children(ghosts)
            .children(panes)
            .children(handles)
    }

    /// The gap between two islands, dragged to resize them; flush, a
    /// `metrics::HANDLE` wide strip the caller centres on the hairline. A
    /// faint grip shows on hover.
    fn render_handle<T: Clone + 'static>(&self, id: ElementId, vertical_bar: bool, value: T) -> gpui::Stateful<Div> {
        let t = self.theme;
        let group: SharedString = format!("handle-{id}").into();
        let flag = self.drag.clone();
        let w = t.handle_w();
        div()
            .id(id)
            .group(group.clone())
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .map(|d| {
                if vertical_bar {
                    d.w(px(w)).h_full().cursor(CursorStyle::ResizeLeftRight)
                } else {
                    d.h(px(w)).w_full().cursor(CursorStyle::ResizeUpDown)
                }
            })
            .child(
                div()
                    .rounded_full()
                    .map(|d| if vertical_bar { d.w(px(GRIP_W)).h(px(GRIP_LEN)) } else { d.h(px(GRIP_W)).w(px(GRIP_LEN)) })
                    // Flush, over a hairline of the same colour it would not show.
                    .group_hover(group, |s| s.bg(if t.style.flush() { t.text_faint } else { t.hairline })),
            )
            .on_drag(value, move |_, _, _, cx| {
                flag.set(Some(DragKind::Resize));
                cx.new(|_| EmptyView)
            })
    }

    /// A dock: its pane plus the resize gap toward the editor area. Slides
    /// and fades: opens with emphDecel over 260 ms, closes with emphAccel over
    /// 150 ms. The pane keeps its size and is clipped, so it never reflows
    /// mid-animation.
    fn render_dock(&self, shown: &Layout, side: DockSide, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let anim = &self.docks[&side];
        if !anim.mounted {
            return None;
        }
        let t = self.theme;
        let flush = t.style.flush();
        let dock = shown.dock(side);
        let size = dock.size;
        let slot = size + t.style.panel_gap;
        let open = anim.visible;
        let (decel, accel) = (motion::emph_decel(), motion::emph_accel());
        let bottom = side == DockSide::Bottom;
        let pane = self
            .render_region(shown, Region::Dock(side), window, cx)
            .flex_none()
            .map(|d| if bottom { d.h(px(size)).w_full() } else { d.w(px(size)).h_full() })
            // Flush, the divider toward the editor area.
            .when(flush, |d| {
                let (d, w) = (d.border_color(t.hairline), px(t.style.panel_border));
                match side {
                    DockSide::Left => d.border_r(w),
                    DockSide::Right => d.border_l(w),
                    DockSide::Bottom => d.border_t(w),
                }
            });
        let handle = self.render_handle(
            ElementId::NamedInteger("dock-handle".into(), side as u64),
            !bottom,
            DockResize(side),
        );
        // Flush, the handle straddles the hairline and takes no room: half of
        // it lies over the editor area, painted after this dock as it comes
        // later. The left dock comes before the editor area, which would
        // cover that half, so its handle is the editor area's
        // (`render_left_dock_handle`).
        let grab = t.handle_w() / 2.;
        let inner = div().flex().flex_none().map(|d| match side {
            DockSide::Left if flush => d.h_full().child(pane),
            DockSide::Left => d.h_full().child(pane).child(handle),
            DockSide::Right if flush => d.h_full().child(handle.ml(px(-grab)).mr(px(-grab))).child(pane),
            DockSide::Right => d.h_full().child(handle).child(pane),
            DockSide::Bottom if flush => d.w_full().flex_col().child(handle.mt(px(-grab)).mb(px(-grab))).child(pane),
            DockSide::Bottom => d.w_full().flex_col().child(handle).child(pane),
        });
        Some(
            div()
                .flex_none()
                .flex()
                .map(|d| match side {
                    DockSide::Left => d.h_full(),
                    DockSide::Right => d.h_full().justify_end(),
                    DockSide::Bottom => d.w_full().flex_col(),
                })
                .child(inner)
                .with_animation(
                    ElementId::NamedInteger(format!("dock-{side:?}").into(), anim.generation as u64),
                    Animation::new(if open { motion::OPEN } else { motion::CLOSE })
                        .with_easing(move |t| if open { decel(t) } else { accel(t) }),
                    move |d, p| {
                        let f = if open { p } else { 1. - p };
                        let d = if bottom { d.h(px(slot * f)) } else { d.w(px(slot * f)) };
                        // Clipped while it slides; open, its panel's shadow
                        // falls into the gap and, flush, its handle reaches
                        // past it over the editor area.
                        d.opacity(f).when(!(open && p > 0.99), |d| d.overflow_hidden())
                    },
                )
                .into_any_element(),
        )
    }

    /// Flush, the left dock's resize handle: on the editor area's left edge,
    /// straddling the dock's hairline. It follows the dock as it slides.
    fn render_left_dock_handle(&self) -> Option<AnyElement> {
        let t = self.theme;
        if !t.style.flush() || !self.docks[&DockSide::Left].mounted {
            return None;
        }
        let handle = self.render_handle(
            ElementId::NamedInteger("dock-handle".into(), DockSide::Left as u64),
            true,
            DockResize(DockSide::Left),
        );
        Some(handle.absolute().top_0().left(px(-t.handle_w() / 2.)).into_any_element())
    }
}
