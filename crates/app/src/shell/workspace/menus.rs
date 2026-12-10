//! The application menu bar's menus and the context menus, on the shared
//! `MenuStack` (crates/ui), which owns all a menu does. The workspace keeps
//! what is its own: which bar title is open, what a context menu was opened
//! on, and the registry rows each menu resolves to. A chosen item runs its
//! command as the user's. While a context menu is open, context keys
//! describe its target and commands act on it.

use yaat_ui::tracked::{label_text};
use std::{cell::RefCell, collections::HashMap, path::PathBuf, rc::Rc};

use gpui::{
    App, Bounds, Context, ElementId, Entity, IntoElement, MouseButton, Pixels, Subscription, Window, canvas, div,
    point, prelude::*, px,
};
use yaat_core::settings::when;
use yaat_ui::{
    menu::{At, MenuEvent, MenuKey, MenuRow, MenuStack},
    theme::{fonts, space},
};

use super::{Origin, TITLEBAR_H, Workspace};
use crate::shell::layout::{PaneId, TabId};
use crate::shell::registry::{self, MenuEntry, Registry, ShownItem, Unavailable};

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

/// What the open menu's rows resolve against. Kept apart from the
/// workspace: menu keys arrive while it is being updated.
struct Shown {
    keys: when::Context,
    /// Context menus leave out what does not apply; the menu bar dims it.
    unavailable: Unavailable,
}

pub struct MenuState {
    pub stack: Entity<MenuStack>,
    /// The menu bar title whose menu is open.
    pub bar: Option<usize>,
    /// Where each menu bar title was drawn, by index.
    bar_bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// The open context menu's target, until its command has run.
    pub target: Option<MenuTarget>,
    shown: Rc<RefCell<Shown>>,
    _events: Subscription,
}

/// The menu keys, bound where a menu has the focus.
const KEYS: [(&str, &str, &[&str], MenuKey); 8] = [
    ("menu.next", "Next Menu Item", &["down"], MenuKey::Next),
    ("menu.previous", "Previous Menu Item", &["up"], MenuKey::Previous),
    ("menu.first", "First Menu Item", &["home"], MenuKey::First),
    ("menu.last", "Last Menu Item", &["end"], MenuKey::Last),
    ("menu.into", "Open Submenu", &["right"], MenuKey::Into),
    ("menu.out", "Close Submenu", &["left"], MenuKey::Out),
    ("menu.confirm", "Choose Menu Item", &["enter", "space"], MenuKey::Confirm),
    ("menu.close", "Close Menu", &["escape"], MenuKey::Close),
];

pub fn register(r: &mut Registry) {
    for (id, title, keys, key) in KEYS {
        let mut c = r.command(id, title, move |_, window, cx| {
            if let Some(menu) = yaat_ui::menu::focused(window, cx) {
                menu.update(cx, |m, cx| m.key(key, cx));
            }
        });
        for k in keys {
            c = c.key(k);
        }
        c.key_context("Menu");
    }
}

/// A menu's rows as the registry resolves them now, with their entries.
fn resolve(shown: &Shown, menu: &str, cx: &App) -> (Vec<Vec<MenuRow>>, Vec<ShownItem>) {
    let groups = cx.global::<Registry>().menu(menu, &shown.keys, shown.unavailable);
    let flat = groups.iter().flatten().cloned().collect();
    let rows = groups
        .into_iter()
        .map(|g| {
            g.into_iter()
                .map(|i| MenuRow {
                    submenu: match &i.entry {
                        MenuEntry::Submenu { menu, .. } => Some(menu.clone()),
                        _ => None,
                    },
                    title: i.title,
                    keys: i.keys,
                    enabled: i.enabled,
                })
                .collect()
        })
        .collect();
    (rows, flat)
}

impl MenuState {
    pub fn new(window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let shown = Rc::new(RefCell::new(Shown { keys: when::Context::new(), unavailable: Unavailable::Hide }));
        let rows = shown.clone();
        let stack = cx.new(|cx| MenuStack::new(move |menu, cx| resolve(&rows.borrow(), menu, cx).0, cx));
        let events = cx.subscribe_in(&stack, window, |this: &mut Workspace, _, event, window, cx| match event {
            MenuEvent::Chosen { menu, row } => {
                this.menus.bar = None;
                let (_, items) = resolve(&this.menus.shown.borrow(), menu, cx);
                if let Some(MenuEntry::Command(id)) = items.get(*row).map(|i| i.entry.clone())
                    && let Err(e) = registry::run(&id, Origin::User, this, window, cx)
                {
                    eprintln!("scroll: command {id}: {e:?}");
                }
                this.menus.target = None;
            }
            MenuEvent::Dismissed => {
                this.menus.bar = None;
                this.menus.target = None;
            }
            MenuEvent::Sideways { forward } => {
                if let Some(bar) = this.menus.bar {
                    let count = cx.global::<Registry>().menu_bar_entries().len().max(1);
                    let next = if *forward { (bar + 1) % count } else { (bar + count - 1) % count };
                    this.open_bar_menu(next, cx);
                    this.menus.stack.update(cx, |m, cx| m.highlight_first(cx));
                }
            }
        });
        Self { stack, bar: None, bar_bounds: Default::default(), target: None, shown, _events: events }
    }
}

impl Workspace {
    /// Opens the menu under menu bar title `index`.
    pub(super) fn open_bar_menu(&mut self, index: usize, cx: &mut Context<Self>) {
        let entries = cx.global::<Registry>().menu_bar_entries().to_vec();
        let Some(entry) = entries.get(index) else { return };
        let bounds = self.menus.bar_bounds.borrow().get(&index).copied();
        let anchor = bounds.map_or(point(px(0.), px(TITLEBAR_H)), |b| point(b.left(), b.bottom() + px(space::S4)));
        self.menus.target = None;
        *self.menus.shown.borrow_mut() = Shown { keys: self.context_keys(cx), unavailable: Unavailable::Disable };
        self.menus.bar = Some(index);
        // The menu bar stays live under a bar menu, to switch menus.
        let menu = entry.menu.clone();
        self.menus.stack.update(cx, |m, cx| m.open_below(menu, At::Point(anchor), px(TITLEBAR_H), cx));
    }

    /// Opens the context menu for `target` at `position` (window
    /// coordinates). Nothing opens when nothing in it applies.
    pub(crate) fn open_context_menu(&mut self, target: MenuTarget, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let menu = target.menu();
        self.menus.target = Some(target);
        *self.menus.shown.borrow_mut() = Shown { keys: self.context_keys(cx), unavailable: Unavailable::Hide };
        if resolve(&self.menus.shown.borrow(), menu, cx).1.is_empty() {
            self.menus.target = None;
            return;
        }
        self.menus.bar = None;
        self.menus.stack.update(cx, |m, cx| m.open(menu, At::Point(position), cx));
    }

    /// Opens a status item's menu where the pointer is (the bar's click).
    pub(crate) fn open_status_menu(&mut self, menu: &'static str, window: &Window, cx: &mut Context<Self>) {
        self.open_context_menu(MenuTarget::Status(menu), window.mouse_position(), cx);
    }

    /// F10: opens the first menu bar menu, its first item lit.
    pub(super) fn open_menu_bar_from_keyboard(&mut self, cx: &mut Context<Self>) {
        self.open_bar_menu(0, cx);
        self.menus.stack.update(cx, |m, cx| m.highlight_first(cx));
    }

    /// Follows the workspace while a menu is open, so its items enable and
    /// disable live.
    pub(super) fn refresh_menu_keys(&self, cx: &App) {
        if self.menus.stack.read(cx).is_open() {
            self.menus.shown.borrow_mut().keys = self.context_keys(cx);
        }
    }

    /// The menu bar titles, for the title bar.
    pub(super) fn render_menu_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let entries = cx.global::<Registry>().menu_bar_entries().to_vec();
        let open_index = self.menus.bar.filter(|_| self.menus.stack.read(cx).is_open());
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
                .rounded(px(t.style.inner_radius()))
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
                .child(label_text(&t, &entry.title))
                // Not a window drag: the title bar's own handler must not see it.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if open {
                            this.menus.stack.update(cx, |m, cx| m.close(cx));
                        } else {
                            this.open_bar_menu(ix, cx);
                        }
                    }),
                )
                // While a menu is open, pointing at another title switches to it.
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.menus.stack.read(cx).is_open() && !open {
                        this.open_bar_menu(ix, cx);
                    }
                }))
        }))
    }

}
