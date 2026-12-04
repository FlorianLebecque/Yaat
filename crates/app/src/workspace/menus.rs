//! Open menus: the application menu bar's menus, context menus, and their
//! submenus. Each open level is resolved from the registry every frame, so
//! items enable and disable live; a chosen item runs its command as the
//! user's. A context menu has a target, the thing right-clicked: while it is
//! open, context keys describe the target and commands act on it.

use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

use gpui::{
    Context, ElementId, IntoElement, MouseButton, Pixels, Point, SharedString, Window, canvas, div,
    point, prelude::*, px,
};
use yaat_ui::{
    menu::{self, Menu, MenuRow, PanelBounds, RowBounds},
    motion,
    theme::{fonts, space},
};

use super::{Origin, TITLEBAR_H, Workspace};
use crate::layout::{PaneId, TabId};
use crate::registry::{self, MenuEntry, Registry, ShownItem, Unavailable};

/// One open menu: the root, or a submenu of the level before it.
pub struct Level {
    menu: SharedString,
    /// Where it opens.
    at: menu::At,
    highlighted: Option<usize>,
    rows: RowBounds,
    /// Where the panel was drawn: the target of menu aim.
    panel: PanelBounds,
    /// Context menus leave out what does not apply; the menu bar dims it.
    unavailable: Unavailable,
    /// Distinguishes reopenings, so each plays its own animation.
    generation: u64,
}

pub enum MenuSource {
    /// The menu bar title at this index.
    Bar(usize),
    /// A right-click.
    Context,
}

/// What a context menu was opened on.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuTarget {
    Tab(TabId),
    /// The empty part of a pane's tab strip.
    Strip(PaneId),
    /// A file's text, in the tab shown.
    Editor(TabId),
    Entry { path: PathBuf, is_dir: bool },
    /// A project or a folder of them in the Projects panel.
    Project { path: PathBuf, is_project: bool },
    /// Selectable text (an agent transcript, a Markdown preview), in the tab shown.
    Text(TabId),
    /// A status bar item, by the menu it opens; it acts on the file shown.
    Status(&'static str),
}

impl MenuTarget {
    /// The menu each surface names.
    pub fn menu(&self) -> &'static str {
        match self {
            MenuTarget::Tab(_) => "tab",
            MenuTarget::Strip(_) => "pane.strip",
            MenuTarget::Editor(_) => "editor",
            MenuTarget::Entry { .. } => "file_tree.entry",
            MenuTarget::Project { .. } => "projects.entry",
            MenuTarget::Text(_) => "text",
            MenuTarget::Status(menu) => menu,
        }
    }
}

pub struct OpenMenus {
    pub source: MenuSource,
    pub levels: Vec<Level>,
    /// The item just chosen (level, row): lit while the menu closes.
    chosen: Option<(usize, usize)>,
}

/// Menus playing their close animation.
pub struct Closing {
    levels: Vec<Level>,
    chosen: Option<(usize, usize)>,
}

#[derive(Default)]
pub struct MenuState {
    pub open: Option<OpenMenus>,
    closing: Vec<(u64, Closing)>,
    /// Where each menu bar title was drawn, by index.
    pub bar_bounds: RowBounds,
    /// The open context menu's target, until its command has run.
    pub target: Option<MenuTarget>,
    /// Menu aim: where the pointer last was on an accepted row, the corner
    /// of the safe zone toward an open submenu.
    aim_from: Option<Point<Pixels>>,
    /// A row hovered inside the safe zone, waiting for AIM_DELAY: the switch
    /// to it happens only if the pointer pauses there.
    aim_pending: Option<(usize, usize, u64)>,
    generation: u64,
}

/// How long the pointer may rest in the safe zone, short of the submenu,
/// before the menu takes it at its word and switches rows.
const AIM_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

impl MenuState {
    fn next(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn level(&mut self, menu: SharedString, at: menu::At, unavailable: Unavailable) -> Level {
        let rows = Rc::new(RefCell::new(HashMap::new()));
        let panel = Default::default();
        Level { menu, at, highlighted: None, rows, panel, unavailable, generation: self.next() }
    }
}

/// A menu's rows as the registry resolves them now, flattened with their
/// entries.
fn resolve(
    ws: &Workspace,
    menu: &str,
    unavailable: Unavailable,
    cx: &Context<Workspace>,
) -> (Vec<Vec<MenuRow>>, Vec<ShownItem>) {
    let keys = ws.context_keys(cx);
    let groups = cx.global::<Registry>().menu(menu, &keys, unavailable);
    let flat = groups.iter().flatten().cloned().collect();
    let rows = groups
        .into_iter()
        .map(|g| {
            g.into_iter()
                .map(|i| MenuRow {
                    submenu: matches!(i.entry, MenuEntry::Submenu { .. }),
                    title: i.title,
                    keys: i.keys,
                    enabled: i.enabled,
                })
                .collect()
        })
        .collect();
    (rows, flat)
}

impl Workspace {
    /// Opens the menu under menu bar title `index`.
    pub(super) fn open_bar_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let entries = cx.global::<Registry>().menu_bar_entries().to_vec();
        let Some(entry) = entries.get(index) else { return };
        let bounds = self.menus.bar_bounds.borrow().get(&index).copied();
        let anchor = bounds.map_or(point(px(0.), px(TITLEBAR_H)), |b| point(b.left(), b.bottom() + px(space::S4)));
        if self.menus.open.is_some() {
            self.close_menus(None, cx);
        }
        let level = self.menus.level(entry.menu.clone(), menu::At::Point(anchor), Unavailable::Disable);
        self.menus.open = Some(OpenMenus { source: MenuSource::Bar(index), levels: vec![level], chosen: None });
        cx.notify();
    }

    /// Opens the context menu for `target` at `position` (window
    /// coordinates). Nothing opens when nothing in it applies.
    pub(super) fn open_context_menu(&mut self, target: MenuTarget, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.menus.open.is_some() {
            self.close_menus(None, cx);
        }
        let menu: SharedString = target.menu().into();
        self.menus.target = Some(target);
        let (_, items) = resolve(self, &menu, Unavailable::Hide, cx);
        if items.is_empty() {
            self.menus.target = None;
            return;
        }
        let level = self.menus.level(menu, menu::At::Point(position), Unavailable::Hide);
        self.menus.open = Some(OpenMenus { source: MenuSource::Context, levels: vec![level], chosen: None });
        cx.notify();
    }

    /// Opens a status item's menu where the pointer is (the bar's click).
    pub(crate) fn open_status_menu(&mut self, menu: &'static str, window: &Window, cx: &mut Context<Self>) {
        self.open_context_menu(MenuTarget::Status(menu), window.mouse_position(), cx);
    }

    /// Closes every open menu, playing them out; `chosen` stays lit.
    pub(super) fn close_menus(&mut self, chosen: Option<(usize, usize)>, cx: &mut Context<Self>) {
        let Some(open) = self.menus.open.take() else { return };
        self.menus.aim_from = None;
        self.menus.aim_pending = None;
        // Dismissed: the target is done with. Chosen: it stays until the
        // command has run.
        if chosen.is_none() {
            self.menus.target = None;
        }
        let id = self.menus.next();
        self.menus.closing.push((id, Closing { levels: open.levels, chosen: chosen.or(open.chosen) }));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::FADE_OUT).await;
            this.update(cx, |this, cx| {
                this.menus.closing.retain(|(c, _)| *c != id);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The pointer moved over a row. With a submenu open, a move that stays
    /// on the way to it (menu aim: inside the hull of where the pointer left
    /// the parent row and the submenu's corners) does not switch rows; it
    /// switches only if the pointer rests there for AIM_DELAY.
    fn menu_pointer(&mut self, level: usize, row: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(open) = &self.menus.open else { return };
        let parent = open.levels.get(level).and_then(|l| l.highlighted);
        let submenu = open.levels.get(level + 1).and_then(|l| l.panel.get());
        let aiming = match (submenu, self.menus.aim_from) {
            (Some(sub), Some(from)) => parent != Some(row) && menu::in_safe_zone(from, sub, at),
            _ => false,
        };
        if aiming {
            let id = self.menus.next();
            self.menus.aim_pending = Some((level, row, id));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(AIM_DELAY).await;
                this.update(cx, |this, cx| {
                    if this.menus.aim_pending.is_some_and(|(_, _, p)| p == id) {
                        this.menus.aim_pending = None;
                        this.menus.aim_from = Some(at);
                        this.menu_hover(level, row, cx);
                    }
                })
                .ok();
            })
            .detach();
            return;
        }
        self.menus.aim_pending = None;
        self.menus.aim_from = Some(at);
        self.menu_hover(level, row, cx);
    }

    fn menu_hover(&mut self, level: usize, row: usize, cx: &mut Context<Self>) {
        let Some(open) = &self.menus.open else { return };
        let Some(l) = open.levels.get(level) else { return };
        if l.highlighted == Some(row) && open.levels.len() > level + 1 {
            return;
        }
        let (_, items) = resolve(self, &l.menu, l.unavailable, cx);
        let bounds = l.rows.borrow().get(&row).copied();
        let open = self.menus.open.as_mut().unwrap();
        open.levels[level].highlighted = Some(row);
        let item = items.get(row);
        // A submenu opens beside its row; anything else closes deeper levels.
        let submenu = match item.map(|i| (&i.entry, i.enabled)) {
            Some((MenuEntry::Submenu { menu, .. }, true)) => Some(menu.clone()),
            _ => None,
        };
        let already = open.levels.get(level + 1).map(|l| l.menu.clone());
        if submenu.is_some() && submenu == already {
            return;
        }
        open.levels.truncate(level + 1);
        if let (Some(menu), Some(b)) = (submenu, bounds) {
            let unavailable = open.levels[level].unavailable;
            let next = self.menus.level(menu, menu::At::Beside(b), unavailable);
            self.menus.open.as_mut().unwrap().levels.push(next);
        }
        cx.notify();
    }

    fn menu_click(&mut self, level: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &self.menus.open else { return };
        let Some(l) = open.levels.get(level) else { return };
        let (_, items) = resolve(self, &l.menu, l.unavailable, cx);
        match items.get(row).map(|i| i.entry.clone()) {
            Some(MenuEntry::Command(id)) => {
                self.close_menus(Some((level, row)), cx);
                if let Err(e) = registry::run(&id, Origin::User, self, window, cx) {
                    eprintln!("scroll: command {id}: {e:?}");
                }
                self.menus.target = None;
            }
            Some(MenuEntry::Submenu { .. }) => self.menu_hover(level, row, cx),
            None => {}
        }
    }

    /// Keys while a menu is open. Returns true when the key was the menu's.
    pub(super) fn menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(open) = &self.menus.open else { return false };
        let depth = open.levels.len() - 1;
        let level = &open.levels[depth];
        let (_, items) = resolve(self, &level.menu, level.unavailable, cx);
        let enabled: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.enabled).map(|(ix, _)| ix).collect();
        let current = level.highlighted;
        let bar = match open.source {
            MenuSource::Bar(i) => Some(i),
            MenuSource::Context => None,
        };
        let step = |forward: bool| -> Option<usize> {
            let pos = current.and_then(|c| enabled.iter().position(|e| *e == c));
            let n = enabled.len();
            if n == 0 {
                return None;
            }
            Some(enabled[match (pos, forward) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(p), true) => (p + 1) % n,
                (Some(p), false) => (p + n - 1) % n,
            }])
        };
        match key {
            "down" | "up" => {
                if let Some(row) = step(key == "down") {
                    self.highlight(depth, row, cx);
                }
            }
            "home" | "end" => {
                let row = if key == "home" { enabled.first() } else { enabled.last() };
                if let Some(&row) = row {
                    self.highlight(depth, row, cx);
                }
            }
            "right" => {
                let into_submenu = current
                    .and_then(|c| items.get(c))
                    .is_some_and(|i| i.enabled && matches!(i.entry, MenuEntry::Submenu { .. }));
                if into_submenu {
                    self.menu_hover(depth, current.unwrap(), cx);
                    self.highlight_first(depth + 1, cx);
                } else if let Some(bar) = bar {
                    let count = cx.global::<Registry>().menu_bar_entries().len();
                    self.open_bar_menu((bar + 1) % count.max(1), cx);
                    self.highlight_first(0, cx);
                }
            }
            "left" => {
                if depth > 0 {
                    self.menus.open.as_mut().unwrap().levels.truncate(depth);
                    cx.notify();
                } else if let Some(bar) = bar {
                    let count = cx.global::<Registry>().menu_bar_entries().len().max(1);
                    self.open_bar_menu((bar + count - 1) % count, cx);
                    self.highlight_first(0, cx);
                }
            }
            "enter" | "space" => {
                if let Some(row) = current {
                    self.menu_click(depth, row, window, cx);
                    if self.menus.open.as_ref().is_some_and(|o| o.levels.len() > depth + 1) {
                        self.highlight_first(depth + 1, cx);
                    }
                }
            }
            "escape" => {
                if depth > 0 {
                    self.menus.open.as_mut().unwrap().levels.truncate(depth);
                    cx.notify();
                } else {
                    self.close_menus(None, cx);
                }
            }
            _ => return false,
        }
        true
    }

    /// Moves the highlight without opening submenus (the keyboard opens
    /// them with Right or Enter).
    fn highlight(&mut self, level: usize, row: usize, cx: &mut Context<Self>) {
        if let Some(open) = self.menus.open.as_mut() {
            open.levels.truncate(level + 1);
            open.levels[level].highlighted = Some(row);
            cx.notify();
        }
    }

    fn highlight_first(&mut self, level: usize, cx: &mut Context<Self>) {
        let Some(l) = self.menus.open.as_ref().and_then(|o| o.levels.get(level)) else { return };
        let (_, items) = resolve(self, &l.menu, l.unavailable, cx);
        if let Some(first) = items.iter().position(|i| i.enabled) {
            self.highlight(level, first, cx);
        }
    }

    /// F10: opens the first menu bar menu, its first item lit.
    pub(super) fn open_menu_bar_from_keyboard(&mut self, cx: &mut Context<Self>) {
        self.open_bar_menu(0, cx);
        self.highlight_first(0, cx);
    }

    /// The menu bar titles, for the title bar.
    pub(super) fn render_menu_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let entries = cx.global::<Registry>().menu_bar_entries().to_vec();
        let open_index = match &self.menus.open {
            Some(OpenMenus { source: MenuSource::Bar(i), .. }) => Some(*i),
            _ => None,
        };
        div().flex().items_center().gap(px(space::S2)).children(entries.into_iter().enumerate().map(|(ix, entry)| {
            let open = open_index == Some(ix);
            let bounds = self.menus.bar_bounds.clone();
            div()
                .id(ElementId::NamedInteger("menu-bar".into(), ix as u64))
                .relative()
                .h(px(t.style.row_h))
                .px(px(space::S10))
                .flex()
                .items_center()
                .rounded(px((t.style.row_radius - 2.).max(0.)))
                .font_family(t.style.font_label)
                .text_size(px(fonts::BODY))
                .text_color(if open { t.text } else { t.text_muted })
                .when(open, |d| d.bg(t.accent_fill))
                .when(!open, |d| d.hover(|d| d.bg(t.card_hover)))
                .child(
                    canvas(move |b, _, _| { bounds.borrow_mut().insert(ix, b); }, |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .child(t.style.label(&entry.title).into_owned())
                // Not a window drag: the title bar's own handler must not see it.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if open {
                            this.close_menus(None, cx);
                        } else {
                            this.open_bar_menu(ix, cx);
                        }
                    }),
                )
                // While a menu is open, pointing at another title switches to it.
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.menus.open.is_some() && !open {
                        this.open_bar_menu(ix, cx);
                    }
                }))
        }))
    }

    /// Open and closing menus, drawn above everything.
    pub(super) fn render_menus(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let mut out = Vec::new();
        let this = cx.entity().downgrade();
        if let Some(open) = &self.menus.open {
            // The menu bar stays live under a bar menu, to switch menus.
            let top = match open.source {
                MenuSource::Bar(_) => px(TITLEBAR_H),
                MenuSource::Context => px(0.),
            };
            let dismiss = this.clone();
            out.push(menu::backdrop(
                top,
                Rc::new(move |_, cx| {
                    dismiss.update(cx, |this, cx| this.close_menus(None, cx)).ok();
                }),
            ));
            for (ix, level) in open.levels.iter().enumerate() {
                out.push(self.render_level(ix, level, open.chosen, false, cx));
            }
        }
        for (_, closing) in &self.menus.closing {
            for (ix, level) in closing.levels.iter().enumerate() {
                out.push(self.render_level(ix, level, closing.chosen, true, cx));
            }
        }
        out
    }

    fn render_level(
        &self,
        ix: usize,
        level: &Level,
        chosen: Option<(usize, usize)>,
        closing: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (groups, _) = resolve(self, &level.menu, level.unavailable, cx);
        let this = cx.entity().downgrade();
        let (hover, click) = (this.clone(), this);
        Menu {
            id: ElementId::Name(format!("menu-{}-{}", level.menu, level.generation).into()),
            groups,
            highlighted: level.highlighted,
            chosen: chosen.filter(|(l, _)| *l == ix).map(|(_, r)| r),
            on_hover: Rc::new(move |row, at, _, cx| {
                if !closing {
                    hover.update(cx, |this, cx| this.menu_pointer(ix, row, at, cx)).ok();
                }
            }),
            on_click: Rc::new(move |row, window, cx| {
                if !closing {
                    click.update(cx, |this, cx| this.menu_click(ix, row, window, cx)).ok();
                }
            }),
            row_bounds: level.rows.clone(),
            panel_bounds: level.panel.clone(),
        }
        .render(&self.theme, level.at, closing)
    }
}
