//! Root view: title bar, three docks around a split editor area. Every tab
//! lives in a pane and drags to any other (Stele: project/yaat/architecture/panel-system).
//!
//! Motion: while a tab is dragged, a ghost overlay glides to where it would
//! land (half a pane for a split, the whole pane to join it, the dock's area
//! for a hidden dock, a caret between tabs). The layout itself stays still
//! until the drop. Editor-area panes are placed by hand from the layout's
//! geometry and glide toward their rects; a new split pane starts where the
//! ghost was.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{AnyView, App, Context, Entity, FocusHandle, SharedString, Subscription, Window, prelude::*};
use yaat_ui::{Theme, motion::Glide};

use crate::{
    agent::sounds::Tune,
    agent::view::{AGENT, AccountLimits, AgentSettings, AgentView, OpenIn},
    shell::appearance,
    editor::{Editor, FILE, buffers::FileBuffer},
    files::tree::{FILE_TREE, FileTreeView, MEMORY},
    lang::lsp::{Lsp, PROBLEMS, REFERENCES},
    files::projects::{self, PROJECTS, ProjectsView},
    terminal::view::TERMINAL,
    lang::references::{self, ReferencesView},
    shell::layout::{DockSide, Edge, Layout, PaneId, Rect, Region, TabId, TabKind, Target},
    shell::registry::{self, Registry},
    shell::settings, shell::settings_view, render::text_select,
};
use yaat_core::{
    text::buffer::{Author, Buffer, Change},
    settings::Source,
    settings::when,
};

mod chrome;
mod commands;
mod drag;
mod menus;
mod motion;
mod persist;
mod render;
mod tabs;
mod unsaved;

pub use chrome::on_notification_click;
pub use commands::{VIEWER, WorkspaceModule};
pub(crate) use chrome::notification_tag;
pub(crate) use menus::MenuTarget;
pub(crate) use persist::state_dir;
pub(crate) use drag::DraggedTab;
use drag::DragKind;
use motion::{DockAnim, Flash, Ghost, LeavingTab, PaneAnim, TabAnim};
use persist::{load_layout, save_layout};
use crate::shell::tab::Item;
use unsaved::sync_lsp;

const TITLEBAR_H: f32 = 40.;
const TAB_STRIP_H: f32 = 38.;
const TAB_H: f32 = 28.;
/// A tab's close button.
const TAB_CLOSE: f32 = 18.;
const SAVE_AFTER: Duration = Duration::from_millis(400);

/// Who caused a change. Its flash takes the origin's tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    User,
    System,
    Agent,
}

pub struct Workspace {
    root: PathBuf,
    /// The project chosen in the Projects panel, opened in this window on
    /// the next frame.
    switch_to: Option<PathBuf>,
    /// Give focus back to the workspace on the next frame.
    refocus: bool,
    layout: Layout,
    /// Views of tabs shown so far. A moved tab keeps its view, so its state
    /// (scroll, agent session) survives the move.
    items: HashMap<TabId, Item>,
    /// Agent tab titles: the session's first prompt, shortened.
    tab_titles: HashMap<TabId, SharedString>,
    /// Agent tabs that finished or need the user while not on screen, until shown.
    marks: HashMap<TabId, Tune>,
    /// Open files, shared by their editor tabs and agent writes.
    buffers: HashMap<PathBuf, Entity<FileBuffer>>,
    /// Watches each buffer for changes not yet on disk.
    buffer_subscriptions: HashMap<PathBuf, Subscription>,
    /// How much each file's unsaved dot shows, 0 to 1: it fades in on the
    /// first unsaved change and out on save.
    unsaved: HashMap<PathBuf, Glide>,
    /// Unsaved text kept from the last session, by file, put back when the
    /// file's buffer first loads; kept until then.
    backups: crate::editor::buffers::Backups,
    backup_generation: u64,
    /// Focus this agent tab's prompt on the next frame.
    focus_agent: Option<TabId>,
    /// Focus the bottom dock's active terminal on the next frame.
    focus_terminal: bool,
    /// Focus this tab's text field on the next frame (a file just opened).
    focus_tab: Option<TabId>,
    subscriptions: HashMap<TabId, Subscription>,
    docks: HashMap<DockSide, DockAnim>,
    /// Set when a drag starts, read while `cx.has_active_drag()`.
    drag: Rc<Cell<Option<DragKind>>>,
    /// Where the dragged tab would land; the ghost shows it.
    drop_target: Option<Target>,
    /// The `main` element's window rect, from the last drag move.
    main_px: Rect,
    /// The drop ghost, in window pixels.
    ghost: PaneAnim,
    /// Unit-space rect a pane created by the last drop starts from.
    enter_from: Option<Rect>,
    panes: HashMap<PaneId, PaneAnim>,
    ghosts: Vec<Ghost>,
    tabs: HashMap<TabId, TabAnim>,
    leaving_tabs: Vec<LeavingTab>,
    /// The active-tab highlight of each strip: (x, width), gliding between tabs.
    pills: HashMap<PaneId, [Glide; 2]>,
    flashes: HashMap<Flash, (Origin, Glide)>,
    /// Who caused the changes the next frame will show. Actions set it;
    /// anything untagged is the system's.
    origin: Origin,
    /// Horizontal scroll of each tab strip, and the strip widths measured at
    /// the last paint.
    strip_scroll: HashMap<PaneId, Glide>,
    strip_widths: Rc<RefCell<HashMap<PaneId, f32>>>,
    /// Each strip's active tab when last drawn: a newly active tab scrolls
    /// into view.
    strip_active: HashMap<PaneId, TabId>,
    last_frame: Option<Instant>,
    save_generation: usize,
    /// What is wrong in the settings files, shown in the title bar.
    settings_problems: Vec<String>,
    menus: menus::MenuState,
    focus: FocusHandle,
    /// The theme in use, copied from the global at each render.
    theme: Theme,
    /// The desktop asks for dark (the `"system"` theme follows it).
    system_dark: bool,
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // The title bar shows the plan limits.
        cx.observe_global::<AccountLimits>(|_, cx| cx.notify()).detach();
        let layout = load_layout(&root, cx.global::<Registry>());
        let docks = DockSide::ALL
            .into_iter()
            .map(|s| {
                let visible = layout.dock_visible(s);
                (s, DockAnim { visible, mounted: visible, generation: 0 })
            })
            .collect();
        // Restored panes start where they belong.
        let panes = Region::ALL
            .into_iter()
            .flat_map(|region| layout.pane_rects(region))
            .map(|(id, r)| (id, PaneAnim::new(r, r, 1.)))
            .collect();
        projects::remember(&root);
        let backups = crate::editor::buffers::Backups::path(&root).map(|f| crate::editor::buffers::Backups::load(&f)).unwrap_or_default();
        // Modules start watching the project (its language servers, git).
        for hook in cx.global::<Registry>().project_hooks() {
            hook(&root, cx);
        }
        let mut this = Self {
            root,
            switch_to: None,
            refocus: false,
            layout,
            items: HashMap::new(),
            tab_titles: HashMap::new(),
            marks: HashMap::new(),
            buffers: HashMap::new(),
            buffer_subscriptions: HashMap::new(),
            unsaved: HashMap::new(),
            backups,
            backup_generation: 0,
            focus_agent: None,
            focus_terminal: false,
            focus_tab: None,
            subscriptions: HashMap::new(),
            docks,
            drag: Rc::new(Cell::new(None)),
            drop_target: None,
            main_px: Rect::default(),
            ghost: PaneAnim::new(Rect::default(), Rect::default(), 0.),
            enter_from: None,
            panes,
            ghosts: Vec::new(),
            tabs: HashMap::new(),
            leaving_tabs: Vec::new(),
            pills: HashMap::new(),
            flashes: HashMap::new(),
            origin: Origin::System,
            strip_scroll: HashMap::new(),
            strip_widths: Rc::new(RefCell::new(HashMap::new())),
            strip_active: HashMap::new(),
            last_frame: None,
            save_generation: 0,
            settings_problems: Vec::new(),
            menus: menus::MenuState::new(window, cx),
            focus,
            theme: Theme::dark(),
            system_dark: appearance::system_is_dark(window),
        };
        settings::watch(&this.root, cx);
        // Quitting keeps what is unsaved, for next time.
        cx.on_app_quit(|this, cx| {
            this.write_backups(cx);
            async {}
        })
        .detach();
        this.settings_problems = cx.global::<Registry>().problems();
        appearance::apply(this.system_dark, cx);
        this.theme = *cx.global::<Theme>();
        cx.observe_window_appearance(window, |this, window, cx| {
            this.system_dark = appearance::system_is_dark(window);
            if appearance::apply(this.system_dark, cx) {
                cx.refresh_windows();
            }
        })
        .detach();
        this
    }

    /// Who the next change is from; `registry::run` sets it per command.
    /// Whether an agent tab of this window runs the session `token` names.
    pub(crate) fn holds_agent(&self, token: &str) -> bool {
        self.items.values().any(|i| crate::shell::registry::session_token(i.view.entity_id()) == token)
    }

        pub fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    /// The keys `when` conditions read, describing what is focused.
    ///
    /// They describe the open context menu's target when there is one (the
    /// tab, pane or file right-clicked), else what is active.
    pub fn context_keys(&self, cx: &App) -> when::Context {
        let mut keys = when::Context::new();
        let l = &self.layout;
        let pane_id = self.target_pane();
        let pane = &l.panes[&pane_id];
        let region = match l.region_of(pane_id) {
            Some(Region::Dock(DockSide::Left)) => "left",
            Some(Region::Dock(DockSide::Right)) => "right",
            Some(Region::Dock(DockSide::Bottom)) => "bottom",
            _ => "center",
        };
        keys.set("focus.region", "center").set("pane.tab_count", pane.tabs.len()).set("pane.region", region);
        if let Some(target) = &self.menus.target {
            keys.set("menu.surface", target.menu());
        }
        if let Some(tab) = self.target_tab() {
            let kind = &l.tabs[&tab];
            keys.set("tab.kind", kind.kind.clone());
            if kind.is(VIEWER)
                && let Some(viewer) = &kind.detail
            {
                keys.set("tab.viewer", viewer.clone());
            }
        }
        if let Some((path, is_dir)) = self.target_path(cx) {
            keys.set("resource.path", path.display().to_string()).set("resource.is_dir", is_dir);
            if let Some(ext) = path.extension().filter(|_| !is_dir) {
                keys.set("resource.ext", ext.to_string_lossy().into_owned());
            }
        }
        if let Some(menus::MenuTarget::Project { path, is_project }) = &self.menus.target {
            keys.set("project.path", path.display().to_string()).set("project.is_project", *is_project);
        }
        for (side, name) in [(DockSide::Left, "left"), (DockSide::Right, "right"), (DockSide::Bottom, "bottom")] {
            keys.set(format!("dock.{name}.visible"), l.dock_visible(side));
        }
        keys.set("agent.count", l.tabs.values().filter(|k| k.is(AGENT)).count());
        if let Some(text) = self.text_target(cx) {
            keys.set("text.selectable", true).set("text.selection", text.has_selection());
        }
        keys
    }

    /// The selectable text a command acts on: the right-clicked tab's, else
    /// the text pressed last.
    pub fn text_target(&self, cx: &App) -> Option<text_select::Selectable> {
        let text = text_select::active(cx)?;
        match &self.menus.target {
            Some(menus::MenuTarget::Text(tab)) => {
                let view = self.items.get(tab)?.view.entity_id();
                (text.view() == Some(view)).then_some(text)
            }
            Some(_) => None,
            None => Some(text),
        }
    }

    /// A settings file changed on disk: its new values are live. Yaat did
    /// this, so the panes flash in the system tint.
    pub fn settings_changed(&mut self, _source: Source, cx: &mut Context<Self>) {
        self.settings_problems = cx.global::<Registry>().problems();
        for problem in &self.settings_problems {
            eprintln!("scroll: {problem}");
        }
        appearance::apply(self.system_dark, cx);
        self.origin = Origin::System;
        for pane in self.layout.center_panes() {
            self.flash(Flash::Pane(pane));
        }
        cx.notify();
    }

    /// System, then Light, then Dark: saved in the user settings, shown at once.
    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        let next = appearance::choice(cx).next();
        let problem = match appearance::save_choice(next, cx) {
            Err(e) => Some(format!("could not save the theme: {e}")),
            // A project file setting the theme wins over the user file.
            Ok(()) if appearance::choice(cx) != next => {
                Some("project settings set \"appearance.mode\"; the switch saved yours under it".to_string())
            }
            Ok(()) => None,
        };
        self.settings_problems = cx.global::<Registry>().problems();
        if let Some(problem) = problem {
            eprintln!("scroll: {problem}");
            self.settings_problems.insert(0, problem);
        }
        appearance::apply(self.system_dark, cx);
        cx.refresh_windows();
    }

    /// Opens a settings file in a tab, creating it with every setting listed
    /// (commented out, with its default) if there is none.
    /// Opens a settings file in the settings tab, or as JSON text.
    fn open_settings(&mut self, source: Source, json: bool, cx: &mut Context<Self>) {
        let path = match source {
            Source::User => settings::user_path(),
            Source::Project => Some(settings::project_path(&self.root)),
        };
        let Some(path) = path else { return };
        if let Err(e) = settings::ensure_file(&path, source, cx.global::<Registry>()) {
            eprintln!("scroll: cannot create {}: {e}", path.display());
            return;
        }
        let kind = self.file_tab_kind(&path, Some(if json { "" } else { settings_view::VIEWER }), cx);
        let tab = self.layout.open(kind);
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Opens the project at `path` in a new window, or in this one in place
    /// of this project, whose layout is saved first.
    pub(crate) fn open_project(&mut self, path: &Path, new_window: bool, cx: &mut Context<Self>) {
        if new_window {
            projects::open_in_new_window(path);
        } else if path != self.root {
            save_layout(&self.root, &self.layout, cx.global::<Registry>());
            self.write_backups(cx);
            self.switch_to = Some(path.to_path_buf());
            cx.notify();
        }
    }

    /// The Projects panel's menu: its project or folder.
    pub fn open_target_project(&mut self, new_window: bool, cx: &mut Context<Self>) {
        if let Some(menus::MenuTarget::Project { path, .. }) = self.menus.target.clone() {
            self.open_project(&path, new_window, cx);
        }
    }

    /// The Projects panel's menu: edits its project's tags.
    pub fn edit_project_tags(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menus::MenuTarget::Project { path, .. }) = self.menus.target.clone() else { return };
        for view in self.views_of::<ProjectsView>() {
            view.update(cx, |view, cx| view.edit_tags(&path, window, cx));
        }
    }

    /// Searches the project folders again.
    pub fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        for view in self.views_of::<ProjectsView>() {
            view.update(cx, |view, cx| view.scan(cx));
        }
    }

    /// Ctrl Alt P: shows the Projects panel and focuses its filter.
    pub fn show_projects(&mut self, cx: &mut Context<Self>) {
        let tab = self.place_view(TabKind::of(PROJECTS));
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Redraws and saves the layout once changes pause.
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save_generation += 1;
        let generation = self.save_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, cx| {
                if this.save_generation == generation {
                    save_layout(&this.root, &this.layout, cx.global::<Registry>());
                }
            })
            .ok();
        })
        .detach();
    }

    /// The project's folder.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Opens a tab of `kind`, or brings up the one there is, and focuses it.
    pub(crate) fn open_kind(&mut self, kind: TabKind, cx: &mut Context<Self>) {
        self.origin = Origin::User;
        let tab = self.layout.open(kind);
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Opens a file in its default viewer, else the text editor.
    pub(crate) fn open_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let kind = self.file_tab_kind(path, None, cx);
        let tab = self.layout.open(kind);
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Opens `kind` beside the agent whose link was clicked: in the active
    /// editor-area pane unless it shows an agent, else another that does
    /// not, else a split right of it. A tab already open comes up instead.
    pub(crate) fn open_beside(&mut self, kind: TabKind, cx: &mut Context<Self>) -> TabId {
        let l = &mut self.layout;
        let tab = match l.find_tab(&kind) {
            Some(tab) => tab,
            None => {
                let shows_agent = |l: &Layout, p: &PaneId| l.panes[p].active_tab().is_some_and(|t| l.tabs[&t].is(AGENT));
                let free = std::iter::once(l.active_center).chain(l.center_panes()).find(|p| !shows_agent(l, p));
                match free {
                    Some(pane) => l.add_tab(kind, pane),
                    None => {
                        let pane = l.active_center;
                        let tab = l.add_tab(kind, pane);
                        l.move_tab(tab, Target::Split { pane, edge: Edge::Right });
                        tab
                    }
                }
            }
        };
        self.layout.activate(tab);
        self.focus_tab = Some(tab);
        self.changed(cx);
        tab
    }

    /// Opens `path` in viewer `viewer` beside the agent (`open_beside`), and
    /// returns its view, built now so it can be told what to show.
    pub(crate) fn open_in_viewer_beside(&mut self, path: &Path, viewer: &str, cx: &mut Context<Self>) -> Option<AnyView> {
        let kind = self.file_tab_kind(path, Some(viewer), cx);
        let tab = self.open_beside(kind.clone(), cx);
        self.ensure_item(tab, &kind, cx);
        self.items.get(&tab).map(|i| i.view.clone())
    }

    /// Opens `path` beside the agent (`open_beside`): at a 1-based line and
    /// column in the text editor, else in its default viewer.
    pub(crate) fn open_file_beside(&mut self, path: &Path, line: Option<u32>, column: Option<u32>, cx: &mut Context<Self>) {
        let kind = self.file_tab_kind(path, line.map(|_| ""), cx);
        let tab = self.open_beside(kind.clone(), cx);
        let Some(line) = line else { return };
        self.ensure_item(tab, &kind, cx);
        if let Some(editor) = self.view_of::<Editor>(tab) {
            let at = yaat_lsp::Position { line: line.saturating_sub(1), character: column.unwrap_or(1).saturating_sub(1) };
            editor.update(cx, |e, cx| e.go_to_position(at, yaat_lsp::Encoding::Utf8, cx));
        }
    }

    /// Opens `path` in the text editor with the caret at a language server's
    /// position (`path` may lie outside the project: a library's source).
    pub(crate) fn open_file_at(&mut self, path: &Path, at: yaat_lsp::Position, encoding: yaat_lsp::Encoding, cx: &mut Context<Self>) {
        let kind = self.file_tab_kind(path, Some(""), cx);
        let tab = self.layout.open(kind.clone());
        self.ensure_item(tab, &kind, cx);
        if let Some(editor) = self.view_of::<Editor>(tab) {
            editor.update(cx, |e, cx| e.go_to_position(at, encoding, cx));
        }
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Shows the Problems tab, in the bottom dock unless it was moved.
    pub fn show_problems(&mut self, cx: &mut Context<Self>) {
        let problems = TabKind::of(PROBLEMS);
        let tab = match self.layout.find_tab(&problems) {
            Some(tab) => tab,
            None => self.layout.add_tab(problems.clone(), self.layout.dock_pane(DockSide::Bottom)),
        };
        self.layout.activate(tab);
        self.ensure_item(tab, &problems, cx);
        self.changed(cx);
    }

    /// Lists a symbol's references in the References tab, in the bottom dock
    /// unless it was moved; open files give their unsaved text.
    pub(crate) fn show_references(
        &mut self,
        symbol: &str,
        found: &[yaat_lsp::Location],
        encoding: yaat_lsp::Encoding,
        cx: &mut Context<Self>,
    ) {
        let files = references::group(found, &self.root, encoding, |path| match self.buffers.get(path) {
            Some(buffer) => Some(buffer.read(cx).buffer.text()),
            None => std::fs::read_to_string(path).ok(),
        });
        let references = TabKind::of(REFERENCES);
        let tab = match self.layout.find_tab(&references) {
            Some(tab) => tab,
            None => self.layout.add_tab(references.clone(), self.layout.dock_pane(DockSide::Bottom)),
        };
        self.layout.activate(tab);
        self.ensure_item(tab, &references, cx);
        if let Some(view) = self.view_of::<ReferencesView>(tab) {
            view.update(cx, |v, cx| v.set(symbol.to_string(), files, encoding, cx));
        }
        self.changed(cx);
    }

    /// A language server's edits (a rename, a code action). A file held in a
    /// buffer changes there, as one undoable edit; if no tab shows it and it
    /// had no unsaved changes, it is saved. A file not held is edited on disk,
    /// and the servers told.
    pub(crate) fn apply_server_edits(
        &mut self,
        files: &[yaat_lsp::FileEdits],
        encoding: yaat_lsp::Encoding,
        cx: &mut Context<Self>,
    ) {
        let changes = |text: &str, file: &yaat_lsp::FileEdits| -> Vec<Change> {
            yaat_lsp::to_byte_edits(text, &file.edits, encoding).into_iter().map(|(r, t)| Change::new(r, t)).collect()
        };
        let mut written = Vec::new();
        for file in files {
            let shown = self.layout.tabs.values().any(|k| self.shown_file(k, cx).is_some_and(|f| self.root.join(f) == file.path));
            match self.buffers.get(&file.path).cloned() {
                Some(buffer) => buffer.update(cx, |f, cx| {
                    let unsaved = f.buffer.is_dirty();
                    let text = f.buffer.text();
                    if let Err(e) = f.buffer.edit(Author::User, changes(&text, file)) {
                        eprintln!("yaat: server edit to {} not applied: {e}", file.path.display());
                        return;
                    }
                    if !shown && !unsaved && let Err(e) = f.save() {
                        eprintln!("yaat: cannot save {}: {e}", file.path.display());
                    }
                    cx.notify();
                }),
                None => {
                    let edited = std::fs::read_to_string(&file.path).map_err(|e| e.to_string()).and_then(|text| {
                        let mut b = Buffer::new(&text);
                        b.edit(Author::User, changes(&text, file)).map_err(|e| e.to_string())?;
                        std::fs::write(&file.path, b.text()).map_err(|e| e.to_string())
                    });
                    match edited {
                        Ok(()) => written.push(file.path.clone()),
                        Err(e) => eprintln!("yaat: server edit to {} not applied: {e}", file.path.display()),
                    }
                }
            }
        }
        if !written.is_empty()
            && let Some(lsp) = Lsp::global(cx)
        {
            lsp.read(cx).files_changed(&written);
        }
    }

    pub(crate) fn activate_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.layout.activate(tab);
        self.changed(cx);
    }

    pub(crate) fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let closed = self.layout.tabs.get(&tab).cloned();
        self.layout.close(tab);
        // The last tab on a file closed: its language server lets it go.
        if let Some(closed) = closed.filter(|k| k.is(FILE))
            && let Some(relative) = &closed.path
            && !self.layout.tabs.values().any(|k| *k == closed)
            && let Some(lsp) = Lsp::global(cx)
        {
            let path = self.root.join(relative);
            lsp.update(cx, |lsp, cx| lsp.close(&path, cx));
        }
        self.items.remove(&tab);
        self.tab_titles.remove(&tab);
        self.subscriptions.remove(&tab);
        self.changed(cx);
    }

    /// Ctrl B / Ctrl J / Ctrl `: show or hide a dock. An empty dock gets its
    /// default tab: the file tree on the left, an agent on the right, a
    /// terminal at the bottom.
    fn toggle_dock(&mut self, side: DockSide, cx: &mut Context<Self>) {
        let pane = self.layout.dock_pane(side);
        if self.layout.dock_is_empty(side) {
            match side {
                DockSide::Left => match self.layout.find_tab(&TabKind::of(FILE_TREE)) {
                    Some(tree) => self.layout.move_tab(tree, Target::Dock(side)),
                    None => {
                        self.layout.add_tab(TabKind::of(FILE_TREE), pane);
                    }
                },
                DockSide::Right => {
                    self.layout.add_tab(TabKind::of(AGENT), pane);
                }
                DockSide::Bottom => {
                    self.layout.add_tab(TabKind::of(TERMINAL), pane);
                }
            }
            self.layout.dock_mut(side).open = true;
        } else {
            let dock = self.layout.dock_mut(side);
            dock.open = !dock.open;
        }
        self.changed(cx);
    }

    /// A new agent tab where `agent.open_in` says, active, its prompt focused.
    fn add_agent(&mut self, cx: &mut Context<Self>) -> TabId {
        let open_in = registry::settings::<AgentSettings>(cx, None).open_in;
        let l = &mut self.layout;
        let tab = match open_in {
            OpenIn::RightDock => l.add_tab(TabKind::of(AGENT), l.dock_pane(DockSide::Right)),
            // The editor-area pane that holds agents already, else one split
            // off the right of the active pane (an empty one takes it as is).
            OpenIn::Split => {
                let agents = l.center_panes().into_iter().find(|p| l.panes[p].tabs.iter().any(|t| l.tabs[t] .is(AGENT)));
                let pane = agents.unwrap_or(l.active_center);
                let tab = l.add_tab(TabKind::of(AGENT), pane);
                if agents.is_none() {
                    l.move_tab(tab, Target::Split { pane, edge: Edge::Right });
                }
                tab
            }
        };
        self.layout.activate(tab);
        self.focus_agent = Some(tab);
        tab
    }

    /// Ctrl Shift J: a new agent session.
    pub(crate) fn new_agent(&mut self, cx: &mut Context<Self>) {
        self.add_agent(cx);
        self.changed(cx);
    }

    /// A past session, reopened in a new agent tab.
    pub(crate) fn reopen_agent(&mut self, id: String, cx: &mut Context<Self>) {
        let tab = self.add_agent(cx);
        self.ensure_item(tab, &TabKind::of(AGENT), cx);
        if let Some(view) = self.view_of::<AgentView>(tab) {
            view.update(cx, |v, cx| v.reopen(id, cx));
        }
        self.changed(cx);
    }

    /// Whether `tab` is the one showing in the visible left dock: its
    /// activity bar icon is lit, and clicking it again hides the dock.
    fn shown_in_left_dock(&self, tab: TabId) -> bool {
        let l = &self.layout;
        l.dock_visible(DockSide::Left)
            && l.pane_of(tab).is_some_and(|p| l.dock_of(p) == Some(DockSide::Left) && l.panes[&p].active_tab() == Some(tab))
    }

    /// An activity bar icon: shows its view's tab wherever it is; with none,
    /// adds it to the left dock, split below what the dock holds so both
    /// show. On the tab the left dock already shows, hides the dock.
    /// Shows `kind`'s view, never hiding it (unlike its activity icon).
    pub(crate) fn reveal_view(&mut self, kind: TabKind, cx: &mut Context<Self>) {
        self.place_view(kind);
        self.changed(cx);
    }

    pub(crate) fn show_view(&mut self, kind: TabKind, cx: &mut Context<Self>) {
        match self.layout.find_tab(&kind) {
            Some(tab) if self.shown_in_left_dock(tab) => self.layout.left.open = false,
            _ => {
                self.place_view(kind);
            }
        }
        self.changed(cx);
    }

    /// Shows `kind`'s tab wherever it is; with none, adds it to the left
    /// dock, split below what the dock holds.
    fn place_view(&mut self, kind: TabKind) -> TabId {
        let l = &mut self.layout;
        let tab = match l.find_tab(&kind) {
            Some(tab) => tab,
            None => {
                let pane = *l.panes_in(Region::Dock(DockSide::Left)).last().expect("a dock keeps a pane");
                let tab = l.add_tab(kind, pane);
                // A pane with only this tab (an empty dock) refuses the split and keeps it.
                l.move_tab(tab, Target::Split { pane, edge: Edge::Bottom });
                tab
            }
        };
        l.activate(tab);
        tab
    }

    /// Ctrl Shift `: a new shell, as a tab in the bottom dock.
    pub(crate) fn new_terminal(&mut self, cx: &mut Context<Self>) {
        let pane = self.layout.dock_pane(DockSide::Bottom);
        let tab = self.layout.add_tab(TabKind::of(TERMINAL), pane);
        self.layout.activate(tab);
        self.focus_terminal = true;
        self.changed(cx);
    }

    /// An agent wrote a file (already on disk): it becomes that session's
    /// change in the file's buffer, shown for review in any open tab of it.
    pub(crate) fn on_agent_edit(&mut self, session: &str, edit: &yaat_agent::FileEdit, cx: &mut Context<Self>) {
        let before = edit.before.as_deref();
        let buffer = self
            .buffers
            .entry(edit.path.clone())
            .or_insert_with(|| cx.new(|_| FileBuffer::before_agent_write(&edit.path, before)))
            .clone();
        buffer.update(cx, |f, cx| {
            if let Err(e) = f.apply_agent_write(session, before, &edit.after) {
                // Overlaps unsaved changes here: those stay; the agent's
                // version is on disk until the user saves over it.
                eprintln!("scroll: agent write to {} not merged: {e}", edit.path.display());
            }
            cx.notify();
        });
        let relative = edit.path.strip_prefix(&self.root).unwrap_or(&edit.path).to_path_buf();
        if let Some(tab) = self.layout.find_tab(&TabKind::with_path(FILE, relative)) {
            self.origin = Origin::Agent;
            self.flash(Flash::Tab(tab));
        }
        cx.notify();
    }

    fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.target_tab() {
            self.close_tab(tab, cx);
        }
    }

    fn close_other_tabs(&mut self, cx: &mut Context<Self>) {
        let Some(keep) = self.target_tab() else { return };
        let others: Vec<TabId> =
            self.layout.panes[&self.target_pane()].tabs.iter().copied().filter(|t| *t != keep).collect();
        for tab in others {
            self.close_tab(tab, cx);
        }
    }

    fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        for tab in self.layout.panes[&self.target_pane()].tabs.clone() {
            self.close_tab(tab, cx);
        }
    }

    /// Moves the target tab into a new pane beside its own.
    fn split_tab(&mut self, edge: Edge, cx: &mut Context<Self>) {
        let pane = self.target_pane();
        self.move_tab_to(Target::Split { pane, edge }, cx);
    }

    fn move_tab_to(&mut self, target: Target, cx: &mut Context<Self>) {
        let Some(tab) = self.target_tab() else { return };
        self.layout.move_tab(tab, target);
        self.layout.activate(tab);
        self.changed(cx);
    }

    /// Opens the target file; `side`: in a new pane right of the last-used
    /// one (unless that pane would be left empty).
    fn open_target(&mut self, side: bool, cx: &mut Context<Self>) {
        let Some((path, false)) = self.target_path(cx) else { return };
        let beside = self.layout.active_center;
        let kind = self.file_tab_kind(&path, None, cx);
        let tab = self.layout.open(kind);
        if side && self.layout.panes[&beside].tabs.len() > 1 && self.layout.pane_of(tab) == Some(beside) {
            self.layout.move_tab(tab, Target::Split { pane: beside, edge: Edge::Right });
        }
        self.changed(cx);
    }

    /// Moves the target file or folder to the system trash (undoable from
    /// the file manager, so no confirmation). Its open tabs close, their
    /// buffers go, and the tree re-reads the folder.
    fn move_target_to_trash(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path(cx) else { return };
        if path == self.root {
            return;
        }
        if let Err(e) = trash::delete(&path) {
            eprintln!("scroll: cannot move {} to the trash: {e}", path.display());
            return;
        }
        let gone: Vec<TabId> = self
            .layout
            .tabs
            .iter()
            .filter(|(_, k)| self.shown_file(k, cx).is_some_and(|rel| self.root.join(rel).starts_with(&path)))
            .map(|(t, _)| *t)
            .collect();
        for tab in gone {
            self.close_tab(tab, cx);
        }
        self.buffers.retain(|p, _| !p.starts_with(&path));
        self.buffer_subscriptions.retain(|p, _| !p.starts_with(&path));
        self.unsaved.retain(|p, _| !p.starts_with(&path));
        for tree in self.views_of::<FileTreeView>() {
            tree.update(cx, |tree, cx| tree.refresh(cx));
        }
        if let Some(tree) = self.layout.find_tab(&TabKind::of(FILE_TREE)).and_then(|t| self.layout.pane_of(t)) {
            self.flash(Flash::Pane(tree));
        }
        self.changed(cx);
    }

    /// Open With: the target file in viewer `viewer` (`Some("")`: the text
    /// editor; `None`: its default).
    pub fn open_target_with(&mut self, viewer: Option<&str>, cx: &mut Context<Self>) {
        let Some((path, false)) = self.target_path(cx) else { return };
        let kind = self.file_tab_kind(&path, viewer, cx);
        self.origin = Origin::User;
        let tab = self.layout.open(kind);
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    fn copy_target_path(&mut self, relative: bool, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path(cx) else { return };
        let text = match path.strip_prefix(&self.root) {
            Ok(rel) if relative => rel.display().to_string(),
            _ => path.display().to_string(),
        };
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }

    /// Shows the target file in the file tree: brings the tree up (making
    /// one if there is none), opens the folders above the file and glides
    /// its row into view.
    fn reveal_in_tree(&mut self, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path(cx) else { return };
        if let Some(tree) = self.show_tree(&path, cx) {
            tree.update(cx, |tree, cx| tree.reveal(&path, cx));
        }
    }

    /// Brings up the tree `path` is in (Claude's memory, else the project's
    /// files), making one if there is none.
    fn show_tree(&mut self, path: &Path, cx: &mut Context<Self>) -> Option<Entity<FileTreeView>> {
        let memory = yaat_agent::claude::memory::dir(&self.root).is_some_and(|d| path.starts_with(d));
        let kind = TabKind::of(if memory { MEMORY } else { FILE_TREE });
        let tree_tab = match self.layout.find_tab(&kind) {
            Some(tab) => tab,
            None => self.layout.add_tab(kind.clone(), self.layout.dock_pane(DockSide::Left)),
        };
        self.layout.activate(tree_tab);
        self.ensure_item(tree_tab, &kind, cx);
        self.changed(cx);
        self.view_of::<FileTreeView>(tree_tab)
    }

    /// New File / New Folder: a name field in the tree, in the target folder
    /// (the target file's folder; the project's when there is none).
    fn new_in_tree(&mut self, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dir = match self.target_path(cx) {
            Some((path, true)) => path,
            Some((path, false)) => path.parent().map_or_else(|| self.root.clone(), Path::to_path_buf),
            None => self.root.clone(),
        };
        if let Some(tree) = self.show_tree(&dir, cx) {
            tree.update(cx, |tree, cx| tree.start_new(&dir, is_dir, window, cx));
        }
    }

    /// Rename: the target's row in the tree becomes a name field.
    fn rename_in_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path(cx) else { return };
        if path == self.root {
            return;
        }
        if let Some(tree) = self.show_tree(&path, cx) {
            tree.update(cx, |tree, cx| tree.start_rename(&path, window, cx));
        }
    }

    /// `from` was renamed to `to`: the open files under it follow, unsaved
    /// changes and all; their tabs re-open on the new path.
    pub(crate) fn moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        let follow = |path: &Path| path.strip_prefix(from).ok().map(|rest| to.join(rest));
        let moved: Vec<(PathBuf, PathBuf)> =
            self.buffers.keys().filter_map(|old| Some((old.clone(), follow(old)?))).collect();
        for (old, new) in moved {
            let Some(buffer) = self.buffers.remove(&old) else { continue };
            self.buffer_subscriptions.remove(&old);
            self.unsaved.remove(&old);
            if let Some(lsp) = Lsp::global(cx) {
                lsp.update(cx, |lsp, cx| lsp.close(&old, cx));
            }
            buffer.update(cx, |b, _| b.path = new.clone());
            self.buffers.insert(new.clone(), buffer.clone());
            sync_lsp(&new, &buffer, false, cx);
            self.watch_unsaved(new, &buffer, cx);
        }
        let tabs: Vec<(TabId, TabKind)> = self.layout.tabs.iter().map(|(t, k)| (*t, k.clone())).collect();
        for (tab, kind) in tabs {
            let Some(new) = self.shown_file(&kind, cx).and_then(|rel| follow(&self.root.join(rel))) else { continue };
            let Ok(rel) = new.strip_prefix(&self.root).map(Path::to_path_buf) else { continue };
            self.layout.tabs.insert(tab, TabKind { path: Some(rel), ..kind });
            // Made again on the next frame, over the same buffer.
            self.items.remove(&tab);
            self.tab_titles.remove(&tab);
            self.subscriptions.remove(&tab);
        }
        self.changed(cx);
    }

    /// The tab a command acts on: the context menu's, else the active one in
    /// the last-used editor pane.
    fn target_tab(&self) -> Option<TabId> {
        match &self.menus.target {
            Some(menus::MenuTarget::Tab(tab) | menus::MenuTarget::Editor(tab) | menus::MenuTarget::Text(tab)) => Some(*tab),
            Some(menus::MenuTarget::Strip(pane)) => self.layout.panes.get(pane)?.active_tab(),
            Some(menus::MenuTarget::Entry { .. } | menus::MenuTarget::Project { .. }) => None,
            Some(menus::MenuTarget::Status(_)) | None => self.layout.panes[&self.layout.active_center].active_tab(),
        }
    }

    /// The pane a command acts on: the target tab's, else the last-used one.
    fn target_pane(&self) -> PaneId {
        let from_target = match &self.menus.target {
            Some(menus::MenuTarget::Strip(pane)) => Some(*pane),
            Some(menus::MenuTarget::Tab(tab) | menus::MenuTarget::Editor(tab) | menus::MenuTarget::Text(tab)) => {
                self.layout.pane_of(*tab)
            }
            _ => None,
        };
        from_target.filter(|p| self.layout.panes.contains_key(p)).unwrap_or(self.layout.active_center)
    }

    /// The file or folder a command acts on, and whether it is a folder: the
    /// right-clicked tree entry, else the target tab's file.
    pub(crate) fn target_path(&self, cx: &App) -> Option<(PathBuf, bool)> {
        match &self.menus.target {
            Some(menus::MenuTarget::Entry { path, is_dir }) => return Some((path.clone(), *is_dir)),
            Some(menus::MenuTarget::Project { path, .. }) => return Some((path.clone(), true)),
            _ => {}
        }
        let relative = self.shown_file(self.layout.tabs.get(&self.target_tab()?)?, cx)?;
        Some((self.root.join(relative), false))
    }

    fn active_file(&self, cx: &App) -> Option<PathBuf> {
        let tab = self.layout.panes[&self.layout.active_center].active_tab()?;
        Some(self.root.join(self.shown_file(&self.layout.tabs[&tab], cx)?))
    }
}

