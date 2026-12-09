//! A tab's view, made the first time the tab shows (`ensure_item`) by its
//! kind's factory (`Registry::tab_kind`), the title the tab shows, and what
//! the factories ask of the workspace.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{App, Context, Entity, SharedString, Subscription};
use yaat_ui::Theme;

use super::Workspace;
use crate::{
    agent::sounds::Tune,
    editor::{self, buffers::FileBuffer},
    shell::layout::{Layout, TabId, TabKind},
    shell::registry::Registry,
    viewers::{self, SetTitle},
};

impl Workspace {
    /// The view `tab` shows, if it is a `V`.
    pub(super) fn view_of<V: 'static>(&self, tab: TabId) -> Option<Entity<V>> {
        self.items.get(&tab)?.view.clone().downcast::<V>().ok()
    }

    /// Every open view that is a `V`.
    pub(super) fn views_of<V: 'static>(&self) -> impl Iterator<Item = Entity<V>> + '_ {
        self.items.values().filter_map(|item| item.view.clone().downcast::<V>().ok())
    }

    pub(super) fn ensure_item(&mut self, tab: TabId, kind: &TabKind, cx: &mut Context<Self>) {
        if self.items.contains_key(&tab) {
            return;
        }
        let build = cx.global::<Registry>().tab_kind_by_id(&kind.kind).map(|d| d.build.clone());
        if let Some(item) = build.and_then(|build| build(self, tab, kind, cx)) {
            self.items.insert(tab, item);
            return;
        }
        // Its kind or viewer is gone (a layout from another build): a file
        // opens as text instead; anything else goes.
        match &kind.path {
            Some(path) if !kind.is(editor::FILE) => {
                eprintln!("scroll: cannot show a {} tab; showing {} as text", kind.kind, path.display());
                let kind = TabKind::with_path(editor::FILE, path.clone());
                self.layout.tabs.insert(tab, kind.clone());
                self.ensure_item(tab, &kind, cx);
            }
            _ => {
                self.layout.close(tab);
                cx.notify();
            }
        }
    }

    /// The tab that shows `path`: in viewer `viewer` (`Some("")`: the text
    /// editor), else in its default viewer, else in the text editor.
    pub(super) fn file_tab_kind(&self, path: &Path, viewer: Option<&str>, cx: &App) -> TabKind {
        let path = path.strip_prefix(&self.root).unwrap_or(path).to_path_buf();
        let registry = cx.global::<Registry>();
        let viewer = match viewer {
            Some("") => None,
            Some(id) => registry.viewer_by_id(id),
            None => viewers::default_for(registry.viewers(), &path),
        };
        match viewer {
            Some(v) => TabKind::with_path(super::VIEWER, path).with_detail(v.id.to_string()),
            None => TabKind::with_path(editor::FILE, path),
        }
    }

    pub(crate) fn tab_title(&self, tab: TabId, kind: &TabKind, cx: &App) -> SharedString {
        let set = self.tab_titles.get(&tab);
        match cx.global::<Registry>().tab_kind_by_id(&kind.kind) {
            Some(def) => (def.title)(kind, &self.root, set),
            None => kind.path.as_ref().and_then(|p| p.file_name()).map_or_else(
                || kind.kind.clone().into(),
                |n| n.to_string_lossy().into_owned().into(),
            ),
        }
    }

    /// The project file `kind` shows, relative to the root.
    pub(super) fn shown_file<'a>(&self, kind: &'a TabKind, cx: &App) -> Option<&'a Path> {
        cx.global::<Registry>().shown_file(kind)
    }

    pub(crate) fn theme(&self) -> Theme {
        self.theme
    }

    pub(crate) fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Changes the layout; it is saved once changes pause.
    pub(crate) fn edit_layout(&mut self, edit: impl FnOnce(&mut Layout), cx: &mut Context<Self>) {
        edit(&mut self.layout);
        self.changed(cx);
    }

    /// Keeps `tab`'s subscription to its view while the tab lives.
    pub(crate) fn keep_subscription(&mut self, tab: TabId, subscription: Subscription) {
        self.subscriptions.insert(tab, subscription);
    }

    /// Names `tab` (its kind's `title` reads it).
    pub(crate) fn set_tab_title(&mut self, tab: TabId, title: SharedString, cx: &mut Context<Self>) {
        self.tab_titles.insert(tab, title);
        cx.notify();
    }

    /// What a view calls to name `tab`.
    pub(crate) fn title_setter(&self, tab: TabId, cx: &Context<Self>) -> SetTitle {
        let workspace = cx.entity().downgrade();
        Rc::new(move |title, cx| {
            workspace.update(cx, |this, cx| this.set_tab_title(tab, title, cx)).ok();
        })
    }

    /// What a view calls for the buffer of `path` (absolute), shared with
    /// its editor tabs.
    pub(crate) fn buffer_source(&self, path: PathBuf, cx: &Context<Self>) -> Rc<dyn Fn(&mut App) -> Option<Entity<FileBuffer>>> {
        let workspace = cx.entity().downgrade();
        Rc::new(move |cx| workspace.update(cx, |this, cx| this.buffer_for(path.clone(), cx)).ok())
    }

    /// The open buffers of files under `under`.
    pub(crate) fn buffers_under(&self, under: &Path) -> Vec<Entity<FileBuffer>> {
        self.buffers.iter().filter(|(p, _)| p.starts_with(under)).map(|(_, b)| b.clone()).collect()
    }

    /// An agent tab finished or needs the user: marked until shown, unless
    /// on screen.
    pub(crate) fn mark(&mut self, tab: TabId, tune: Tune, cx: &mut Context<Self>) {
        if !self.layout.shows(tab) {
            self.marks.insert(tab, tune);
            cx.notify();
        }
    }

    /// Brings `tab` up and focuses it.
    pub(crate) fn activate_and_focus(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.focus_tab = Some(tab);
        self.activate_tab(tab, cx);
    }

    /// Gives the keyboard back to the workspace on the next frame.
    pub(crate) fn focus_workspace(&mut self, cx: &mut Context<Self>) {
        self.refocus = true;
        cx.notify();
    }
}
