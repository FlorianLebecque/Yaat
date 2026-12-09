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
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, AnyView, App, Context, CursorStyle, Div,
    DragMoveEvent, ElementId, EmptyView, Entity, FocusHandle, FontWeight, MouseButton,
    ScrollEvent, SharedString, Subscription, TextRun, Window, canvas, div, font, prelude::*,
    px, relative,
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, ShadowSize, button_base, glass, icon_button, line, shadows, Surfaces, meter, IconShape, icon_button_base, tip},
    motion::{self, Enter, GLIDE_TAU, Glide},
    theme::{fonts, metrics, space},
};

use crate::{
    agent::sounds::Tune,
    agent::view::{AccountLimits, AgentSettings, AgentView, AgentViewEvent, OpenIn},
    shell::appearance::{self, ThemeChoice},
    editor::buffers::FileBuffer,
    editor::{ActiveEditor, Editor, EditorEvent},
    file_tree::{FileTreeEvent, FileTreeView},
    lang::lsp::Lsp,
    project_switcher::{self, ProjectsEvent, ProjectsView},
    terminal_view::{TerminalView, TerminalViewEvent},
    lang::references::{self, ReferencesEvent, ReferencesView},
    terminals_view::{OpenTerminal, TerminalsEvent, TerminalsView},
    shell::layout::{Axis, DockSide, Edge, Layout, PaneId, Rect, Region, TabId, TabKind, Target, drop_edge},
    shell::registry::{self, Module, Registry, RunCommand, StatusCx, StatusItem, StatusSide},
    agent::sessions::{OpenAgent, SessionsEvent, SessionsView},
    shell::settings, shell::settings_view, text_select,
    viewers::{self, ViewerHost},
};
use yaat_core::{
    buffer::{Author, Buffer, Change},
    settings::Source,
    when,
};

mod menus;

/// The workspace's own commands: docks, tabs, agents, settings, quitting.
pub struct WorkspaceModule;

impl Module for WorkspaceModule {
    fn register(&self, r: &mut Registry) {
        r.command("workspace.toggle_left_dock", "Toggle Left Dock", |w, _, cx| w.toggle_dock(DockSide::Left, cx))
            .key("ctrl-b")
            .agent_callable();
        r.command("workspace.toggle_right_dock", "Toggle Right Dock", |w, _, cx| {
            w.toggle_dock(DockSide::Right, cx);
            let right = &w.layout.panes[&w.layout.dock_pane(DockSide::Right)];
            w.focus_agent = right.active_tab().filter(|_| w.layout.dock_visible(DockSide::Right));
        })
        .key("ctrl-j")
        .agent_callable();
        r.command("workspace.toggle_bottom_dock", "Toggle Bottom Dock", |w, _, cx| {
            w.toggle_dock(DockSide::Bottom, cx);
            w.focus_terminal = w.layout.dock_visible(DockSide::Bottom);
        })
        .key("ctrl-`")
        .agent_callable();
        r.command("workspace.close_tab", "Close Tab", |w, _, cx| w.close_active_tab(cx))
            .key("ctrl-w")
            .when("pane.tab_count > 0");
        r.command("agent.new", "New Agent Session", |w, _, cx| w.new_agent(cx)).key("ctrl-shift-j");
        r.command("terminal.new", "New Terminal", |w, _, cx| w.new_terminal(cx)).key("ctrl-shift-`");
        r.command("settings.open_user", "Open User Settings", |w, _, cx| w.open_settings(Source::User, false, cx))
            .key("ctrl-,");
        r.command("settings.open_project", "Open Project Settings", |w, _, cx| {
            w.open_settings(Source::Project, false, cx)
        });
        r.command("settings.edit_user_json", "Edit User Settings JSON", |w, _, cx| {
            w.open_settings(Source::User, true, cx)
        });
        r.command("settings.edit_project_json", "Edit Project Settings JSON", |w, _, cx| {
            w.open_settings(Source::Project, true, cx)
        });
        r.command("app.quit", "Quit Yaat", |_, _, cx| cx.quit()).key("ctrl-q");
        r.command("app.menu_bar", "Open the Menu Bar", |w, _, cx| w.open_menu_bar_from_keyboard(cx)).key("f10");
        menus::register(r);

        // The application menu bar.
        r.menu_bar("app.file", "File", 0);
        r.menu_bar("app.view", "View", 1);
        r.menu_bar("app.agent", "Agent", 2);
        r.submenu("app.file", "app.file.settings", "Settings").group("1_settings");
        r.menu_command("app.file.settings", "settings.open_user").order(0);
        r.menu_command("app.file.settings", "settings.open_project").order(1);
        r.menu_command("app.file.settings", "settings.edit_user_json").group("2_json").order(0);
        r.menu_command("app.file.settings", "settings.edit_project_json").group("2_json").order(1);
        r.menu_command("app.file", "workspace.close_tab").group("2_close");
        r.menu_command("app.file", "app.quit").group("9_quit");
        r.menu_command("app.view", "workspace.toggle_left_dock").group("1_docks").order(0);
        r.menu_command("app.view", "workspace.toggle_right_dock").group("1_docks").order(1);
        r.menu_command("app.view", "workspace.toggle_bottom_dock").group("1_docks").order(2);
        r.menu_command("app.view", "terminal.new").group("2_terminal");
        r.menu_command("app.agent", "agent.new").group("1_new");

        // Tabs and files: commands act on the context menu's target, else
        // on the active tab.
        r.command("tab.close_others", "Close Other Tabs", |w, _, cx| w.close_other_tabs(cx))
            .when("pane.tab_count > 1");
        r.command("tab.close_all", "Close All Tabs", |w, _, cx| w.close_all_tabs(cx)).when("pane.tab_count > 0");
        // Splits follow a region's free space: side docks stack, the bottom
        // dock goes side by side (Stele: project/yaat/architecture/panel-system).
        r.command("tab.split_right", "Split Right", |w, _, cx| w.split_tab(Edge::Right, cx))
            .when("pane.tab_count > 1 && (pane.region == 'center' || pane.region == 'bottom')");
        r.command("tab.split_down", "Split Down", |w, _, cx| w.split_tab(Edge::Bottom, cx))
            .when("pane.tab_count > 1 && pane.region != 'bottom'");
        r.command("tab.move_to_left_dock", "Left Dock", |w, _, cx| w.move_tab_to(Target::Dock(DockSide::Left), cx))
            .when("tab.kind && pane.region != 'left'");
        r.command("tab.move_to_right_dock", "Right Dock", |w, _, cx| {
            w.move_tab_to(Target::Dock(DockSide::Right), cx)
        })
        .when("tab.kind && pane.region != 'right'");
        r.command("tab.move_to_bottom_dock", "Bottom Dock", |w, _, cx| {
            w.move_tab_to(Target::Dock(DockSide::Bottom), cx)
        })
        .when("tab.kind && pane.region != 'bottom'");
        r.command("tab.move_to_editor_area", "Editor Area", |w, _, cx| {
            let pane = w.layout.active_center;
            w.move_tab_to(Target::Pane { pane, index: None }, cx)
        })
        .when("tab.kind && pane.region != 'center'");
        r.command("file.copy_path", "Copy Path", |w, _, cx| w.copy_target_path(false, cx)).when("resource.path");
        r.command("file.copy_relative_path", "Copy Relative Path", |w, _, cx| w.copy_target_path(true, cx))
            .when("resource.path");
        r.command("file.reveal_in_tree", "Reveal in File Tree", |w, _, cx| w.reveal_in_tree(cx))
            .when("resource.path");

        for (menu, group) in [("tab", "1_close"), ("editor", "3_close")] {
            r.menu_command(menu, "workspace.close_tab").group(group).order(0);
        }
        r.menu_command("tab", "tab.close_others").group("1_close").order(1);
        for menu in ["tab", "editor"] {
            r.menu_command(menu, "tab.split_right").group("2_layout").order(0);
            r.menu_command(menu, "tab.split_down").group("2_layout").order(1);
        }
        r.submenu("tab", "tab.move_to", "Move To").group("2_layout").order(2);
        r.menu_command("tab.move_to", "tab.move_to_editor_area").order(0);
        r.menu_command("tab.move_to", "tab.move_to_left_dock").order(1);
        r.menu_command("tab.move_to", "tab.move_to_right_dock").order(2);
        r.menu_command("tab.move_to", "tab.move_to_bottom_dock").order(3);
        for (menu, group) in [("tab", "3_path"), ("editor", "1_path")] {
            r.menu_command(menu, "file.copy_path").group(group).order(0);
            r.menu_command(menu, "file.copy_relative_path").group(group).order(1);
            r.menu_command(menu, "file.reveal_in_tree").group(group).order(2);
        }
        r.command("file.open", "Open", |w, _, cx| w.open_target(false, cx)).when("resource.path && !resource.is_dir");
        r.command("file.open_to_side", "Open to the Side", |w, _, cx| w.open_target(true, cx))
            .when("resource.path && !resource.is_dir");
        r.command("file.reveal_in_file_manager", "Reveal in File Manager", |w, _, cx| {
            if let Some((path, _)) = w.target_path() {
                cx.reveal_path(&path);
            }
        })
        .when("resource.path");
        r.menu_command("file_tree.entry", "file.open").group("1_open").order(0).when("!resource.is_dir");
        r.menu_command("file_tree.entry", "file.open_to_side").group("1_open").order(1).when("!resource.is_dir");

        // Open With (Stele: project/yaat/architecture/viewer-tabs): the text
        // editor, then each viewer registered for the file (`Registry::viewer`).
        r.command("file.open_in_editor", "Text Editor", |w, _, cx| w.open_target_with(Some(""), cx))
            .when("resource.path && !resource.is_dir");
        r.menu_command(registry::OPEN_WITH, "file.open_in_editor").group("1_editor");
        r.submenu("file_tree.entry", registry::OPEN_WITH, "Open With").group("1_open").order(2);
        r.submenu("tab", registry::OPEN_WITH, "Open With").group("0_open");
        r.submenu("editor", registry::OPEN_WITH, "Open With").group("0_open");
        r.menu_command("file_tree.entry", "file.reveal_in_file_manager").group("2_reveal");
        r.command("file.move_to_trash", "Move to Trash", |w, _, cx| w.move_target_to_trash(cx)).when("resource.path");
        r.menu_command("file_tree.entry", "file.move_to_trash").group("4_trash").order(1);
        r.command("file.new_file", "New File…", |w, window, cx| w.new_in_tree(false, window, cx));
        r.command("file.new_folder", "New Folder…", |w, window, cx| w.new_in_tree(true, window, cx));
        r.command("file.rename", "Rename…", |w, window, cx| w.rename_in_tree(window, cx)).when("resource.path").key("f2");
        r.menu_command("file_tree.entry", "file.new_file").group("0_new").order(0);
        r.menu_command("file_tree.entry", "file.new_folder").group("0_new").order(1);
        r.menu_command("file_tree.entry", "file.rename").group("4_trash").order(0);
        r.menu_command("file_tree.entry", "file.copy_path").group("3_path").order(0);
        r.menu_command("file_tree.entry", "file.copy_relative_path").group("3_path").order(1);

        r.menu_command("pane.strip", "tab.close_all").group("1_close");
        r.menu_command("pane.strip", "agent.new").group("2_new");
    }
}

const TITLEBAR_H: f32 = 40.;
const TAB_STRIP_H: f32 = 38.;
const TAB_H: f32 = 28.;
const TAB_GAP: f32 = 2.;
/// Tab width beyond its title: left padding, gap, close button, right padding.
const TAB_CHROME: f32 = space::S12 + space::S6 + TAB_CLOSE + space::S6;
/// A tab's close button.
const TAB_CLOSE: f32 = 18.;
/// A tab's unsaved dot, full size (it grows in from half).
const UNSAVED_DOT: f32 = 8.;
/// The theme switch's disc.
const THEME_DISC: f32 = 10.;
/// A resize handle's grip: length and thickness.
const GRIP_LEN: f32 = 40.;
const GRIP_W: f32 = 2.;
/// A hidden dock's edge hint: thickness, and its inset from the window edge.
const EDGE_HINT: f32 = 3.;
/// How close to the window edge a dragged tab opens a hidden dock.
const EDGE_ZONE: f32 = 44.;
const SAVE_AFTER: Duration = Duration::from_millis(400);
/// How long edits pause before the unsaved text is kept.
const BACKUP_AFTER: Duration = Duration::from_millis(500);
/// The least space around the activity bar's buttons: flush, where no panel
/// gap pads them, they keep this much from the window edge and the hairlines.
const ACTIVITY_PAD: f32 = space::S4;
/// The titlebar's accent dot, centred over the activity bar.
const DOT: f32 = 8.;

/// Theme-dependent sizes of the workspace chrome, from `Theme::style`.
trait Chrome {
    /// A tab strip's padding before its first tab and after its last.
    fn strip_pad(&self) -> f32;
    /// The activity bar's padding left of its buttons: the panel gap, at
    /// least `ACTIVITY_PAD`. On their right, `main`'s left padding (the panel
    /// gap) plus whatever is short of the same, so the buttons sit centred.
    fn activity_pad(&self) -> f32;
    /// The thickness of a resize handle's grab area: the gap it fills, or,
    /// flush, `metrics::HANDLE` centred on the hairline.
    fn handle_w(&self) -> f32;
}

impl Chrome for Theme {
    fn strip_pad(&self) -> f32 {
        self.style.row_inset + 1.
    }

    fn activity_pad(&self) -> f32 {
        self.style.panel_gap.max(ACTIVITY_PAD)
    }

    fn handle_w(&self) -> f32 {
        if self.style.flush() { metrics::HANDLE } else { self.style.panel_gap }
    }
}

/// What a dragged tab carries.
#[derive(Clone)]
struct DraggedTab {
    tab: TabId,
    title: SharedString,
}

#[derive(Clone, Copy)]
struct DockResize(DockSide);

#[derive(Clone)]
struct SplitResize {
    region: Region,
    path: Vec<usize>,
    index: usize,
    axis: Axis,
    /// The split's rect in unit space; resizing never moves it.
    split: Rect,
}

#[derive(Clone, Copy, PartialEq)]
enum DragKind {
    Tab(TabId),
    Resize,
}

/// The chip under the pointer while a tab is dragged. It lifts in: fades up
/// from a little below, with a raised shadow.
struct TabChip {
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
            .raised(&t)
            .border_color(t.accent_fill_strong)
            .font_family(t.style.font_label)
            .text_size(px(fonts::BODY))
            .text_color(t.text)
            .child(SharedString::from(t.style.label(&self.title).into_owned()))
            .rise_in("chip-lift", space::S6)
    }
}

enum Item {
    Tree(Entity<FileTreeView>),
    Editor(Entity<Editor>),
    Agent(Entity<AgentView>),
    Sessions(Entity<SessionsView>),
    Terminal(Entity<TerminalView>),
    Terminals(Entity<TerminalsView>),
    Projects(Entity<ProjectsView>),
    References(Entity<ReferencesView>),
    Viewer(AnyView),
}

impl Item {
    fn view(&self) -> AnyView {
        match self {
            Item::Tree(e) => e.clone().into(),
            Item::Editor(e) => e.clone().into(),
            Item::Agent(e) => e.clone().into(),
            Item::Sessions(e) => e.clone().into(),
            Item::Terminal(e) => e.clone().into(),
            Item::Terminals(e) => e.clone().into(),
            Item::Projects(e) => e.clone().into(),
            Item::References(e) => e.clone().into(),
            Item::Viewer(v) => v.clone(),
        }
    }
}

/// A dock stays mounted while its close animation runs.
#[derive(Default)]
struct DockAnim {
    visible: bool,
    mounted: bool,
    /// Bumped on each change: restarts the animation, cancels a stale unmount.
    generation: usize,
}

/// An editor-area pane's drawn rect (unit space) and opacity, gliding
/// toward where the layout puts it.
struct PaneAnim {
    rect: [Glide; 4],
    opacity: Glide,
}

impl PaneAnim {
    fn new(from: Rect, to: Rect, opacity_from: f32) -> Self {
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

    fn current(&self) -> Rect {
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
struct Ghost {
    rect: Rect,
    opacity: Glide,
}

/// A tab's slot in its strip: slides when tabs open, close or reorder, and
/// grows in when it arrives.
struct TabAnim {
    pane: PaneId,
    title: SharedString,
    x: Glide,
    w: Glide,
    opacity: Glide,
}

/// A closed (or moved-away) tab shrinking out of its strip.
struct LeavingTab {
    pane: PaneId,
    title: SharedString,
    x: f32,
    w: Glide,
    opacity: Glide,
}

/// Who caused a change. Its flash takes the origin's tint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    User,
    System,
    Agent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Flash {
    Tab(TabId),
    Pane(PaneId),
}

/// How long a flash lingers: it fades by `e` every FLASH_TAU.
const FLASH_TAU: f32 = 0.22;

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
        let layout = load_layout(&root);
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
        project_switcher::remember(&root);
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
            let kind = match &l.tabs[&tab] {
                TabKind::FileTree => "file_tree",
                TabKind::File(_) => "file",
                TabKind::Agent => "agent",
                TabKind::Agents => "agents",
                TabKind::Terminal => "terminal",
                TabKind::Terminals => "terminals",
                TabKind::Projects => "projects",
                TabKind::References => "references",
                TabKind::Problems => "problems",
                TabKind::Viewer { .. } => "viewer",
                TabKind::GitDiff { .. } => "git_diff",
                TabKind::SourceControl => "source_control",
                TabKind::GitHistory(_) => "git_history",
                TabKind::GitGraph(_) => "git_graph",
                TabKind::Issue(_) => "issue",
            };
            keys.set("tab.kind", kind);
            if let TabKind::Viewer { viewer, .. } = &l.tabs[&tab] {
                keys.set("tab.viewer", viewer.clone());
            }
        }
        if let Some((path, is_dir)) = self.target_path() {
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
        keys.set("agent.count", l.tabs.values().filter(|k| **k == TabKind::Agent).count());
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
                let view = self.items.get(tab)?.view().entity_id();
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

    /// The bar along the window's bottom: the items modules registered, each
    /// running its command when clicked.
    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mut items: Vec<StatusItem> = cx.global::<Registry>().status_items().to_vec();
        items.sort_by_key(|i| i.order);
        let status = StatusCx { root: &self.root, theme: t };
        let mut sides: [Vec<gpui::AnyElement>; 2] = Default::default();
        for item in items {
            let Some(content) = (item.render)(&status, cx) else { continue };
            let el = div()
                .id(ElementId::Name(item.id.clone()))
                .h_full()
                .min_w_0()
                .flex()
                .items_center()
                .px(px(space::S6))
                .rounded(px(t.style.row_radius))
                .child(line(content))
                .when_some(item.command, |d, command| {
                    d.cursor_pointer().hover(|d| d.bg(t.card_hover)).on_click(cx.listener(move |this, _, window, cx| {
                        if let Err(e) = registry::run(&command, Origin::User, this, window, cx) {
                            eprintln!("yaat: command {command}: {e:?}");
                        }
                    }))
                });
            let side = if item.side == StatusSide::Left { 0 } else { 1 };
            sides[side].push(el.into_any_element());
        }
        let [left, mut right] = sides;
        // The right side reads from the window's edge inward.
        right.reverse();
        div()
            .flex_none()
            .h(px(t.style.row_h))
            .flex()
            .items_center()
            .gap(px(space::S6))
            .px(px(t.style.panel_gap + space::S4))
            .text_size(px(fonts::CAPTION))
            .text_color(t.text_muted)
            .children(left)
            .child(div().flex_1())
            .children(right)
    }

    /// Opens the project at `path` in a new window, or in this one in place
    /// of this project, whose layout is saved first.
    fn open_project(&mut self, path: &Path, new_window: bool, cx: &mut Context<Self>) {
        if new_window {
            project_switcher::open_in_new_window(path);
        } else if path != self.root {
            save_layout(&self.root, &self.layout);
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
        for item in self.items.values() {
            if let Item::Projects(view) = item {
                view.update(cx, |view, cx| view.edit_tags(&path, window, cx));
            }
        }
    }

    /// Searches the project folders again.
    pub fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        for item in self.items.values() {
            if let Item::Projects(view) = item {
                view.update(cx, |view, cx| view.scan(cx));
            }
        }
    }

    /// Ctrl Alt P: shows the Projects panel and focuses its filter.
    pub fn show_projects(&mut self, cx: &mut Context<Self>) {
        let tab = self.place_view(TabKind::Projects);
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
            this.update(cx, |this, _| {
                if this.save_generation == generation {
                    save_layout(&this.root, &this.layout);
                }
            })
            .ok();
        })
        .detach();
    }

    fn ensure_item(&mut self, tab: TabId, kind: &TabKind, cx: &mut Context<Self>) {
        if self.items.contains_key(&tab) {
            return;
        }
        let theme = self.theme;
        let item = match kind {
            TabKind::FileTree => {
                let (root, expanded) = (self.root.clone(), self.layout.expanded.clone());
                let view = cx.new(|cx| FileTreeView::new(root, &expanded, theme, cx));
                let sub = cx.subscribe(&view, |this, view, event, cx| match event {
                    FileTreeEvent::Open(path) => {
                        this.origin = Origin::User;
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::ExpandedChanged => {
                        this.layout.expanded = view.read(cx).expanded();
                        this.changed(cx);
                    }
                    FileTreeEvent::ContextMenu { path, is_dir, position } => {
                        let target = menus::MenuTarget::Entry { path: path.clone(), is_dir: *is_dir };
                        this.open_context_menu(target, *position, cx);
                    }
                    FileTreeEvent::Created { path, is_dir: false } => {
                        this.origin = Origin::User;
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::Created { .. } => {}
                    FileTreeEvent::Renamed { from, to } => this.moved(from, to, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Tree(view)
            }
            TabKind::File(relative) => {
                let buffer = self.buffer_for(self.root.join(relative), cx);
                let editor = cx.new(|cx| Editor::new(buffer, theme, cx));
                if let Some(folds) = self.layout.folds.get(&tab) {
                    editor.update(cx, |e, _| e.restore_folds(folds));
                }
                let sub = cx.subscribe(&editor, move |this, _, event, cx| match event {
                    // Go to definition in another file opens it there.
                    EditorEvent::OpenAt { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                    EditorEvent::Folds(lines) => {
                        if lines.is_empty() {
                            this.layout.folds.remove(&tab);
                        } else {
                            this.layout.folds.insert(tab, lines.clone());
                        }
                        this.changed(cx);
                    }
                    EditorEvent::References { symbol, found, encoding } => {
                        this.show_references(symbol, found, *encoding, cx)
                    }
                    EditorEvent::ApplyEdits { files, encoding } => this.apply_server_edits(files, *encoding, cx),
                    _ => {}
                });
                self.subscriptions.insert(tab, sub);
                Item::Editor(editor)
            }
            TabKind::Agent => {
                let root = self.root.clone();
                let view = cx.new(|cx| AgentView::new(root, theme, cx));
                let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                    AgentViewEvent::FileEdited { session, edit } => this.on_agent_edit(session, edit, cx),
                    AgentViewEvent::Titled(title) => {
                        let line = title.lines().next().unwrap_or("");
                        let short: String = line.chars().take(24).collect();
                        let short = if short.len() < line.len() { format!("{short}…") } else { short };
                        this.tab_titles.insert(tab, short.into());
                        cx.notify();
                    }
                    AgentViewEvent::Alert(tune) => {
                        if !this.layout.shows(tab) {
                            this.marks.insert(tab, *tune);
                            cx.notify();
                        }
                        // Yaat in the background: the desktop says it.
                        if cx.active_window().is_none() && registry::settings::<AgentSettings>(cx, None).notifications {
                            let project = this.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let what = match tune {
                                Tune::Finished => "finished",
                                Tune::NeedsYou => "needs you",
                            };
                            cx.show_system_notification(gpui::SystemNotification {
                                // A newer word from the same agent replaces the last;
                            // clicking it brings the tab (`on_notification_click`).
                                tag: notification_tag(cx.entity_id(), tab).into(),
                                title: this.tab_title(tab, &TabKind::Agent),
                                body: format!("The agent {what}, in {project}.").into(),
                                actions: Vec::new(),
                            });
                        }
                    }
                    AgentViewEvent::Session(id) => {
                        if this.layout.sessions.get(&tab) != Some(id) {
                            this.layout.sessions.insert(tab, id.clone());
                            this.changed(cx);
                        }
                    }
                });
                self.subscriptions.insert(tab, sub);
                if let Some(id) = self.layout.sessions.get(&tab).cloned() {
                    view.update(cx, |v, cx| v.reopen(id, cx));
                }
                Item::Agent(view)
            }
            TabKind::Agents => {
                let view = cx.new(|cx| SessionsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    SessionsEvent::Focus(tab) => this.activate_tab(*tab, cx),
                    SessionsEvent::Reopen(id) => this.reopen_agent(id.clone(), cx),
                    SessionsEvent::New => this.new_agent(cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Sessions(view)
            }
            TabKind::Terminal => {
                let view = cx.new(|cx| TerminalView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                    TerminalViewEvent::Titled(title) => {
                        let short: String = title.chars().take(24).collect();
                        let short = if short.len() < title.len() { format!("{short}…") } else { short };
                        this.tab_titles.insert(tab, short.into());
                        cx.notify();
                    }
                    TerminalViewEvent::Exited => this.close_tab(tab, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Terminal(view)
            }
            TabKind::Projects => {
                let view = cx.new(|cx| ProjectsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    // The project chosen opens in this window in place of
                    // this one, whose layout is saved first.
                    ProjectsEvent::Open { path, new_window } => this.open_project(path, *new_window, cx),
                    ProjectsEvent::ContextMenu { path, is_project, position } => {
                        let target = menus::MenuTarget::Project { path: path.clone(), is_project: *is_project };
                        this.open_context_menu(target, *position, cx);
                    }
                    ProjectsEvent::Dismiss => {
                        this.refocus = true;
                        cx.notify();
                    }
                });
                self.subscriptions.insert(tab, sub);
                Item::Projects(view)
            }
            TabKind::Terminals => {
                let view = cx.new(|_| TerminalsView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    TerminalsEvent::Focus(tab) => {
                        this.focus_tab = Some(*tab);
                        this.activate_tab(*tab, cx);
                    }
                    TerminalsEvent::New => this.new_terminal(cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Terminals(view)
            }
            TabKind::SourceControl => {
                let workspace = cx.entity().downgrade();
                let open: crate::git::scm::OpenBuffers = Rc::new(move |under, cx| {
                    workspace
                        .read_with(cx, |w, _| {
                            w.buffers.iter().filter(|(p, _)| p.starts_with(under)).map(|(_, b)| b.clone()).collect()
                        })
                        .unwrap_or_default()
                });
                Item::Viewer(cx.new(|cx| crate::git::scm::ScmView::new(open, theme, cx)).into())
            }
            TabKind::GitGraph(path) => {
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::commit_graph::GraphView::new(path, theme, cx)).into())
            }
            TabKind::Issue(number) => {
                let workspace = cx.entity().downgrade();
                let set_title: crate::viewers::SetTitle = Rc::new(move |title, cx| {
                    workspace
                        .update(cx, |this, cx| {
                            this.tab_titles.insert(tab, title);
                            cx.notify();
                        })
                        .ok();
                });
                Item::Viewer(cx.new(|cx| crate::git::issues::IssueView::new(*number, set_title, theme, cx)).into())
            }
            TabKind::GitHistory(path) => {
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::history::HistoryView::new(path, theme, cx)).into())
            }
            TabKind::GitDiff { path, of } => {
                let workspace = cx.entity().downgrade();
                let full = self.root.join(path);
                let buffer: crate::git::diff::BufferFor =
                    Rc::new(move |cx| workspace.update(cx, |this, cx| this.buffer_for(full.clone(), cx)).ok());
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::diff::DiffView::new(path, of.clone(), buffer, theme, cx)).into())
            }
            TabKind::References => {
                let view = cx.new(|_| ReferencesView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    ReferencesEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::References(view)
            }
            TabKind::Problems => {
                let view = cx.new(|cx| crate::lang::problems::ProblemsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    crate::lang::problems::ProblemsEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Viewer(view.into())
            }
            TabKind::Viewer { viewer, path } => {
                let workspace = cx.entity().downgrade();
                let (weak, full) = (workspace.clone(), self.root.join(path));
                let host = ViewerHost {
                    path: self.root.join(path),
                    theme,
                    buffer: Rc::new(move |cx| weak.update(cx, |this, cx| this.buffer_for(full.clone(), cx)).ok()),
                    set_title: Rc::new(move |title, cx| {
                        workspace
                            .update(cx, |this, cx| {
                                this.tab_titles.insert(tab, title);
                                cx.notify();
                            })
                            .ok();
                    }),
                };
                let Some(build) = cx.global::<Registry>().viewer_by_id(viewer).map(|v| v.build.clone()) else {
                    // Its module is gone (a layout from another build): the
                    // file opens as text instead.
                    eprintln!("scroll: no viewer {viewer}; showing {} as text", path.display());
                    let kind = TabKind::File(path.clone());
                    self.layout.tabs.insert(tab, kind.clone());
                    return self.ensure_item(tab, &kind, cx);
                };
                Item::Viewer(build(host, cx))
            }
        };
        self.items.insert(tab, item);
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
                let shows_agent = |l: &Layout, p: &PaneId| l.panes[p].active_tab().is_some_and(|t| l.tabs[&t] == TabKind::Agent);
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

    /// Opens `path` beside the agent (`open_beside`): at a 1-based line and
    /// column in the text editor, else in its default viewer.
    pub(crate) fn open_file_beside(&mut self, path: &Path, line: Option<u32>, column: Option<u32>, cx: &mut Context<Self>) {
        let kind = self.file_tab_kind(path, line.map(|_| ""), cx);
        let tab = self.open_beside(kind.clone(), cx);
        let Some(line) = line else { return };
        self.ensure_item(tab, &kind, cx);
        if let Some(Item::Editor(editor)) = self.items.get(&tab) {
            let at = yaat_lsp::Position { line: line.saturating_sub(1), character: column.unwrap_or(1).saturating_sub(1) };
            editor.update(cx, |e, cx| e.go_to_position(at, yaat_lsp::Encoding::Utf8, cx));
        }
    }

    /// Opens `path` in the text editor with the caret at a language server's
    /// position (`path` may lie outside the project: a library's source).
    fn open_file_at(&mut self, path: &Path, at: yaat_lsp::Position, encoding: yaat_lsp::Encoding, cx: &mut Context<Self>) {
        let kind = self.file_tab_kind(path, Some(""), cx);
        let tab = self.layout.open(kind.clone());
        self.ensure_item(tab, &kind, cx);
        if let Some(Item::Editor(editor)) = self.items.get(&tab) {
            editor.update(cx, |e, cx| e.go_to_position(at, encoding, cx));
        }
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    /// Shows the Problems tab, in the bottom dock unless it was moved.
    pub fn show_problems(&mut self, cx: &mut Context<Self>) {
        let tab = match self.layout.find_tab(&TabKind::Problems) {
            Some(tab) => tab,
            None => self.layout.add_tab(TabKind::Problems, self.layout.dock_pane(DockSide::Bottom)),
        };
        self.layout.activate(tab);
        self.ensure_item(tab, &TabKind::Problems, cx);
        self.changed(cx);
    }

    /// Lists a symbol's references in the References tab, in the bottom dock
    /// unless it was moved; open files give their unsaved text.
    fn show_references(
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
        let tab = match self.layout.find_tab(&TabKind::References) {
            Some(tab) => tab,
            None => self.layout.add_tab(TabKind::References, self.layout.dock_pane(DockSide::Bottom)),
        };
        self.layout.activate(tab);
        self.ensure_item(tab, &TabKind::References, cx);
        if let Some(Item::References(view)) = self.items.get(&tab) {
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
            let shown = self.layout.tabs.values().any(|k| k.file().is_some_and(|f| self.root.join(f) == file.path));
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

    /// The tab that shows `path`: in viewer `viewer` (`Some("")`: the text
    /// editor), else in its default viewer, else in the text editor.
    fn file_tab_kind(&self, path: &Path, viewer: Option<&str>, cx: &App) -> TabKind {
        let path = path.strip_prefix(&self.root).unwrap_or(path).to_path_buf();
        let registry = cx.global::<Registry>();
        let viewer = match viewer {
            Some("") => None,
            Some(id) => registry.viewer_by_id(id),
            None => viewers::default_for(registry.viewers(), &path),
        };
        match viewer {
            Some(v) => TabKind::Viewer { viewer: v.id.to_string(), path },
            None => TabKind::File(path),
        }
    }

    fn activate_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        self.layout.activate(tab);
        self.changed(cx);
    }

    fn close_tab(&mut self, tab: TabId, cx: &mut Context<Self>) {
        let closed = self.layout.tabs.get(&tab).cloned();
        self.layout.close(tab);
        // The last tab on a file closed: its language server lets it go.
        if let Some(TabKind::File(relative)) = closed
            && !self.layout.tabs.values().any(|k| *k == TabKind::File(relative.clone()))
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
                DockSide::Left => match self.layout.find_tab(&TabKind::FileTree) {
                    Some(tree) => self.layout.move_tab(tree, Target::Dock(side)),
                    None => {
                        self.layout.add_tab(TabKind::FileTree, pane);
                    }
                },
                DockSide::Right => {
                    self.layout.add_tab(TabKind::Agent, pane);
                }
                DockSide::Bottom => {
                    self.layout.add_tab(TabKind::Terminal, pane);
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
            OpenIn::RightDock => l.add_tab(TabKind::Agent, l.dock_pane(DockSide::Right)),
            // The editor-area pane that holds agents already, else one split
            // off the right of the active pane (an empty one takes it as is).
            OpenIn::Split => {
                let agents = l.center_panes().into_iter().find(|p| l.panes[p].tabs.iter().any(|t| l.tabs[t] == TabKind::Agent));
                let pane = agents.unwrap_or(l.active_center);
                let tab = l.add_tab(TabKind::Agent, pane);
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
    fn new_agent(&mut self, cx: &mut Context<Self>) {
        self.add_agent(cx);
        self.changed(cx);
    }

    /// A past session, reopened in a new agent tab.
    fn reopen_agent(&mut self, id: String, cx: &mut Context<Self>) {
        let tab = self.add_agent(cx);
        self.ensure_item(tab, &TabKind::Agent, cx);
        if let Some(Item::Agent(view)) = self.items.get(&tab) {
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

    /// The strip of view icons at the window's left edge.
    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Lucide `folder`, `bot`, `square-terminal`, `git-branch` and `folder-git-2` (ISC).
        const FILES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>"#;
        const AGENTS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/></svg>"#;
        const TERMINALS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/></svg>"#;
        const PROJECTS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M18 19a5 5 0 0 1-5-5v8"/><path d="M9 20H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2v5"/><circle cx="13" cy="12" r="2"/><circle cx="20" cy="19" r="2"/></svg>"#;
        const GIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/></svg>"#;
        let t = self.theme;
        let icons = [
            ("activity-files", FILES, TabKind::FileTree),
            ("activity-git", GIT, TabKind::SourceControl),
            ("activity-agents", AGENTS, TabKind::Agents),
            ("activity-terminals", TERMINALS, TabKind::Terminals),
            ("activity-projects", PROJECTS, TabKind::Projects),
        ];
        let (gap, pad) = (t.style.panel_gap, t.activity_pad());
        div()
            .pl(px(pad))
            .pr(px(pad - gap))
            .pt(px(pad - gap))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.style.row_inset))
            // Flush, a `panel_border` wide rule parts the bar from the panels.
            .when(t.style.flush(), |d| d.border_r(px(t.style.panel_border)).border_color(t.hairline))
            .children(icons.into_iter().map(|(id, icon, kind)| {
                let lit = self.layout.find_tab(&kind).is_some_and(|tab| self.shown_in_left_dock(tab));
                icon_button(&t, id, icon, metrics::ICON_BUTTON, lit)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_view(kind.clone(), cx)))
            }))
    }

    /// Ctrl Shift `: a new shell, as a tab in the bottom dock.
    fn new_terminal(&mut self, cx: &mut Context<Self>) {
        let pane = self.layout.dock_pane(DockSide::Bottom);
        let tab = self.layout.add_tab(TabKind::Terminal, pane);
        self.layout.activate(tab);
        self.focus_terminal = true;
        self.changed(cx);
    }

    /// An agent wrote a file (already on disk): it becomes that session's
    /// change in the file's buffer, shown for review in any open tab of it.
    fn on_agent_edit(&mut self, session: &str, edit: &yaat_agent::FileEdit, cx: &mut Context<Self>) {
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
        if let Some(tab) = self.layout.find_tab(&TabKind::File(relative)) {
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
        let Some((path, false)) = self.target_path() else { return };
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
        let Some((path, _)) = self.target_path() else { return };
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
            .filter(|(_, k)| k.file().is_some_and(|rel| self.root.join(rel).starts_with(&path)))
            .map(|(t, _)| *t)
            .collect();
        for tab in gone {
            self.close_tab(tab, cx);
        }
        self.buffers.retain(|p, _| !p.starts_with(&path));
        self.buffer_subscriptions.retain(|p, _| !p.starts_with(&path));
        self.unsaved.retain(|p, _| !p.starts_with(&path));
        for item in self.items.values() {
            if let Item::Tree(tree) = item {
                tree.update(cx, |tree, cx| tree.refresh(cx));
            }
        }
        if let Some(tree) = self.layout.find_tab(&TabKind::FileTree).and_then(|t| self.layout.pane_of(t)) {
            self.flash(Flash::Pane(tree));
        }
        self.changed(cx);
    }

    /// Open With: the target file in viewer `viewer` (`Some("")`: the text
    /// editor; `None`: its default).
    pub fn open_target_with(&mut self, viewer: Option<&str>, cx: &mut Context<Self>) {
        let Some((path, false)) = self.target_path() else { return };
        let kind = self.file_tab_kind(&path, viewer, cx);
        self.origin = Origin::User;
        let tab = self.layout.open(kind);
        self.focus_tab = Some(tab);
        self.changed(cx);
    }

    fn copy_target_path(&mut self, relative: bool, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path() else { return };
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
        let Some((path, _)) = self.target_path() else { return };
        if let Some(tree) = self.show_tree(cx) {
            tree.update(cx, |tree, cx| tree.reveal(&path, cx));
        }
    }

    /// Brings the file tree up, making one if there is none.
    fn show_tree(&mut self, cx: &mut Context<Self>) -> Option<Entity<FileTreeView>> {
        let tree_tab = match self.layout.find_tab(&TabKind::FileTree) {
            Some(tab) => tab,
            None => self.layout.add_tab(TabKind::FileTree, self.layout.dock_pane(DockSide::Left)),
        };
        self.layout.activate(tree_tab);
        self.ensure_item(tree_tab, &TabKind::FileTree, cx);
        self.changed(cx);
        match self.items.get(&tree_tab) {
            Some(Item::Tree(tree)) => Some(tree.clone()),
            _ => None,
        }
    }

    /// New File / New Folder: a name field in the tree, in the target folder
    /// (the target file's folder; the project's when there is none).
    fn new_in_tree(&mut self, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let dir = match self.target_path() {
            Some((path, true)) => path,
            Some((path, false)) => path.parent().map_or_else(|| self.root.clone(), Path::to_path_buf),
            None => self.root.clone(),
        };
        if let Some(tree) = self.show_tree(cx) {
            tree.update(cx, |tree, cx| tree.start_new(&dir, is_dir, window, cx));
        }
    }

    /// Rename: the target's row in the tree becomes a name field.
    fn rename_in_tree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, _)) = self.target_path() else { return };
        if path == self.root {
            return;
        }
        if let Some(tree) = self.show_tree(cx) {
            tree.update(cx, |tree, cx| tree.start_rename(&path, window, cx));
        }
    }

    /// `from` was renamed to `to`: the open files under it follow, unsaved
    /// changes and all; their tabs re-open on the new path.
    fn moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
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
            let Some(new) = kind.file().and_then(|rel| follow(&self.root.join(rel))) else { continue };
            let Ok(rel) = new.strip_prefix(&self.root).map(Path::to_path_buf) else { continue };
            let kind = match kind {
                TabKind::Viewer { viewer, .. } => TabKind::Viewer { viewer, path: rel },
                _ => TabKind::File(rel),
            };
            self.layout.tabs.insert(tab, kind);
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
    pub(crate) fn target_path(&self) -> Option<(PathBuf, bool)> {
        match &self.menus.target {
            Some(menus::MenuTarget::Entry { path, is_dir }) => return Some((path.clone(), *is_dir)),
            Some(menus::MenuTarget::Project { path, .. }) => return Some((path.clone(), true)),
            _ => {}
        }
        let relative = self.layout.tabs.get(&self.target_tab()?)?.file()?;
        Some((self.root.join(relative), false))
    }

    fn active_file(&self) -> Option<PathBuf> {
        let tab = self.layout.panes[&self.layout.active_center].active_tab()?;
        Some(self.root.join(self.layout.tabs[&tab].file()?))
    }

    fn dragged_tab(&self, cx: &App) -> Option<TabId> {
        match self.drag.get() {
            Some(DragKind::Tab(tab)) if cx.has_active_drag() => Some(tab),
            _ => None,
        }
    }

    fn resizing(&self, cx: &App) -> bool {
        cx.has_active_drag() && self.drag.get() == Some(DragKind::Resize)
    }

    fn tab_title(&self, tab: TabId, kind: &TabKind) -> SharedString {
        match kind {
            TabKind::FileTree => self
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".into())
                .into(),
            TabKind::File(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
            // An agent tab is named after its first prompt.
            TabKind::Agent => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| "Agent".into()),
            TabKind::Agents => "Agents".into(),
            // A shell may title its tab (the running command, the folder).
            TabKind::Terminal => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| "Terminal".into()),
            TabKind::Terminals => "Terminals".into(),
            TabKind::Projects => "Projects".into(),
            TabKind::SourceControl => "Source Control".into(),
            TabKind::Issue(number) => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| format!("#{number}").into()),
            TabKind::GitGraph(path) => match path.file_name() {
                Some(name) => format!("{} (graph)", name.to_string_lossy()).into(),
                None => "Commit Graph".into(),
            },
            TabKind::GitHistory(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{name} (history)").into()
            }
            TabKind::GitDiff { path, of } => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match of {
                    crate::shell::layout::DiffOf::Unstaged => format!("{name} (changes)"),
                    crate::shell::layout::DiffOf::Staged => format!("{name} (staged)"),
                    crate::shell::layout::DiffOf::Commit(sha) => format!("{name} ({})", &sha[..sha.len().min(7)]),
                }
                .into()
            }
            TabKind::References => "References".into(),
            TabKind::Problems => "Problems".into(),
            // A viewer names its tab; until then, the file name.
            TabKind::Viewer { path, .. } => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| {
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
            }),
        }
    }

    /// Where each tab of a pane sits in its strip: (tab, x, width).
    fn tab_slots(&self, layout: &Layout, pane: PaneId, window: &Window) -> Vec<(TabId, f32, f32)> {
        let mut x = self.theme.strip_pad();
        layout.panes[&pane]
            .tabs
            .iter()
            .map(|&tab| {
                // Measured as drawn: the label font, in capitals if the style says.
                let title = self.tab_title(tab, &layout.tabs[&tab]);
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
                    .as_f32();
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

    fn hit_test(&self, tab: TabId, main: Rect, x: f32, y: f32, window: &Window) -> Option<Target> {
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
                    .tab_slots(l, pane, window)
                    .iter()
                    .filter(|(t, sx, w)| *t != tab && sx + w / 2. < local)
                    .count();
                // `index` counts the other tabs. In its own strip the
                // dragged tab still holds a slot, which `move_tab` removes
                // first: step over it when it sits before the drop point.
                let own = l.panes[&pane].tabs.iter().position(|t| *t == tab);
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

    fn on_tab_drag_move(&mut self, event: &DragMoveEvent<DraggedTab>, window: &mut Window, cx: &mut Context<Self>) {
        let tab = event.drag(cx).tab;
        let b = event.bounds;
        let main = Rect {
            x: b.left().as_f32(),
            y: b.top().as_f32(),
            w: b.size.width.as_f32(),
            h: b.size.height.as_f32(),
        };
        self.main_px = main;
        let p = event.event.position;
        let target = self.hit_test(tab, main, p.x.as_f32(), p.y.as_f32(), window);
        // A target that changes nothing previews nothing.
        let target = target.filter(|t| {
            let mut after = self.layout.clone();
            after.move_tab(tab, *t);
            after != self.layout
        });
        if target != self.drop_target {
            self.drop_target = target;
            cx.notify();
        }
    }

    fn on_tab_drop(&mut self, dragged: &DraggedTab, cx: &mut Context<Self>) {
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
            self.layout.move_tab(dragged.tab, target);
            self.changed(cx);
        }
    }

    fn strip_offset(&self, pane: PaneId) -> f32 {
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
    fn ghost_rect(&self, target: Target, window: &Window) -> Option<Rect> {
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
                let slots = self.tab_slots(&self.layout, pane, window);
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

    fn resize_dock(&mut self, event: &DragMoveEvent<DockResize>, cx: &mut Context<Self>) {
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

    fn resize_split(&mut self, region: Region, event: &DragMoveEvent<SplitResize>, cx: &mut Context<Self>) {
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
    fn on_strip_scroll(&mut self, pane: PaneId, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let d = event.delta.pixel_delta(px(TAB_H));
        let (dx, dy) = (d.x.as_f32(), d.y.as_f32());
        let delta = -if dx.abs() > dy.abs() { dx } else { dy };
        let max = self.strip_max(&self.layout, pane, window);
        let scroll = self.strip_scroll.entry(pane).or_insert(Glide::new(0.));
        scroll.target = (scroll.target + delta).clamp(0., max);
        if event.delta.precise() {
            // A touchpad already moves smoothly: follow it directly.
            scroll.snap();
        }
        cx.notify();
    }

    /// How far a strip can scroll: its tabs' width past its visible width.
    fn strip_max(&self, layout: &Layout, pane: PaneId, window: &Window) -> f32 {
        let width = self.strip_widths.borrow().get(&pane).copied().unwrap_or(f32::MAX);
        let content = self.tab_slots(layout, pane, window).last().map_or(0., |(_, x, w)| x + w + self.theme.strip_pad());
        (content - width).max(0.)
    }

    /// Keeps `path`'s unsaved dot in step with its buffer. Saving flashes
    /// its tabs: the user's change reached the disk.
    /// The open buffer of a file, loaded on first use and shared by its tabs.
    fn buffer_for(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Entity<FileBuffer> {
        let fallback = registry::settings::<crate::editor::buffers::FilesSettings>(cx, None).fallback();
        let kept = self.backups.0.get(&path).cloned();
        let buffer = self
            .buffers
            .entry(path.clone())
            .or_insert_with(|| {
                cx.new(|_| {
                    let mut file = FileBuffer::load(&path, fallback);
                    // Left unsaved when Yaat last closed: it comes back.
                    if let Some(text) = kept {
                        file.restore(&text);
                    }
                    file
                })
            })
            .clone();
        sync_lsp(&path, &buffer, false, cx);
        self.watch_unsaved(path, &buffer, cx);
        buffer
    }

    /// Writes what is unsaved a moment after changes pause.
    fn backup_soon(&mut self, cx: &mut Context<Self>) {
        self.backup_generation += 1;
        let generation = self.backup_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BACKUP_AFTER).await;
            this.update(cx, |this, cx| {
                if this.backup_generation == generation {
                    this.write_backups(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Keeps every unsaved buffer's text (and what was kept for files not
    /// opened since) in the project's backups; nothing unsaved removes them.
    fn write_backups(&mut self, cx: &App) {
        let mut kept: std::collections::BTreeMap<PathBuf, String> =
            self.backups.0.iter().filter(|(p, _)| !self.buffers.contains_key(*p)).map(|(p, t)| (p.clone(), t.clone())).collect();
        for (path, buffer) in &self.buffers {
            let file = buffer.read(cx);
            if file.buffer.is_dirty() && file.unreadable.is_none() {
                kept.insert(path.clone(), file.buffer.text());
            }
        }
        if kept == self.backups.0 {
            return;
        }
        self.backups.0 = kept;
        if let Some(file) = crate::editor::buffers::Backups::path(&self.root)
            && let Err(e) = self.backups.save(&file)
        {
            eprintln!("yaat: cannot keep the unsaved files in {}: {e}", file.display());
        }
    }

    fn watch_unsaved(&mut self, path: PathBuf, buffer: &Entity<FileBuffer>, cx: &mut Context<Self>) {
        if self.buffer_subscriptions.contains_key(&path) {
            return;
        }
        let dirty = buffer.read(cx).buffer.is_dirty();
        self.unsaved.insert(path.clone(), Glide::new(if dirty { 1. } else { 0. }));
        let watched = path.clone();
        let sub = cx.observe(buffer, move |this, buffer, cx| {
            this.backup_soon(cx);
            let target = if buffer.read(cx).buffer.is_dirty() { 1. } else { 0. };
            // Written to disk: it was unsaved and is no longer.
            let saved = target == 0. && this.unsaved.get(&watched).is_some_and(|g| g.target == 1.);
            sync_lsp(&watched, &buffer, saved, cx);
            let Some(g) = this.unsaved.get_mut(&watched) else { return };
            if g.target == target {
                return;
            }
            g.target = target;
            if target == 0. {
                let tabs: Vec<TabId> = this
                    .layout
                    .tabs
                    .iter()
                    .filter(|(_, k)| matches!(k, TabKind::File(rel) if this.root.join(rel) == watched))
                    .map(|(t, _)| *t)
                    .collect();
                let origin = std::mem::replace(&mut this.origin, Origin::User);
                for tab in tabs {
                    this.flash(Flash::Tab(tab));
                }
                this.origin = origin;
            }
            cx.notify();
        });
        self.buffer_subscriptions.insert(path, sub);
    }

    /// How much a tab's unsaved dot shows (0 to 1); 0 for tabs that are not files.
    fn unsaved_level(&self, kind: &TabKind) -> f32 {
        match kind {
            TabKind::File(rel) => self.unsaved.get(&self.root.join(rel)).map_or(0., |g| g.value),
            _ => 0.,
        }
    }

    /// Marks a change with its origin's tint, fading out.
    fn flash(&mut self, what: Flash) {
        self.flashes.insert(what, (self.origin, Glide::from_to(1., 0.)));
    }

    fn flash_level(&self, what: Flash) -> Option<(Origin, f32)> {
        self.flashes.get(&what).map(|(o, g)| (*o, g.value)).filter(|(_, v)| *v > 0.01)
    }

    fn origin_color(&self, origin: Origin) -> gpui::Hsla {
        let o = self.theme.origin;
        match origin {
            Origin::User => o.user,
            Origin::System => o.system,
            Origin::Agent => o.agent,
        }
    }

    fn sync_dock_anim(&mut self, side: DockSide, visible: bool, cx: &mut Context<Self>) {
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
    fn animate(&mut self, shown: &Layout, ghost_target: Option<Rect>, window: &Window, snap: bool) -> bool {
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
            let slots = self.tab_slots(shown, pane, window);
            // Keep the strip in range, and bring a newly active tab into view.
            let max = self.strip_max(shown, pane, window);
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
                let title = self.tab_title(tab, &shown.tabs[&tab]);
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

    fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        // Each project's own colour, so windows tell apart at a glance.
        let tint = registry::settings::<project_switcher::ProjectsSettings>(cx, None)
            .title_bar_tint
            .then(|| project_switcher::title_tint(&self.root, t.is_dark, window.is_window_active()));
        let project = self.root.file_name().map_or_else(|| self.root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let file = self.active_file().map(|path| path.strip_prefix(&self.root).unwrap_or(&path).display().to_string());
        let title_color = tint.map_or(t.text_muted, |(_, fg)| fg);
        div()
            .id("titlebar")
            .h(px(TITLEBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(t.activity_pad() + (metrics::ICON_BUTTON - DOT) / 2.))
            .pr(px(metrics::GAP * 1.5))
            .gap(px(metrics::GAP))
            // Flush, a `panel_border` wide rule parts the bar from the panels below.
            .when(t.style.flush(), |d| d.border_b(px(t.style.panel_border)).border_color(t.hairline))
            .when_some(tint, |d, (bg, _)| d.bg(bg))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(div().size(px(DOT)).rounded_full().bg(t.accent))
            .child(self.render_menu_bar(cx))
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .font_family(t.style.font_display)
                    .text_size(px(fonts::BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    // The project's name opens the Projects panel to switch.
                    .child(
                        button_base(&t, "titlebar-project", ButtonKind::Ghost, ButtonSize::Medium)
                            .flex_none()
                            .text_color(title_color)
                            .child(line(project))
                            .tooltip(tip("Switch Project… (Ctrl Alt P)"))
                            // Keep the window from starting a move under the button.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.show_projects(cx))),
                    )
                    .when_some(file, |d, file| {
                        d.child(div().flex_none().opacity(0.5).child("/")).child(line(file).ml(px(space::S6)))
                    }),
            )
            .child(div().flex_1())
            .children(cx.try_global::<AccountLimits>().map(|AccountLimits(l)| {
                let percent = |w: &Option<yaat_agent::LimitWindow>| w.as_ref().map(|w| w.utilization * 100.);
                div()
                    .flex()
                    .gap(px(space::S12))
                    .text_size(px(fonts::CAPTION))
                    .child(meter(&t, "5h", percent(&l.five_hour)))
                    .child(meter(&t, "Week", percent(&l.seven_day)))
            }))
            .child(self.render_theme_switch(cx))
            .map(|d| match self.settings_problems.first() {
                // A settings problem says so, and opens the file on click.
                Some(first) => d.child(
                    button_base(&t, "settings-problems", ButtonKind::Ghost, ButtonSize::Medium)
                        // A long problem shrinks to its line, not past the title bar.
                        .flex_shrink(1.)
                        .min_w_0()
                        .text_size(px(fonts::SECONDARY))
                        .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(t.origin.system))
                        .child(line(match self.settings_problems.len() {
                            1 => first.clone(),
                            n => format!("{first} (+{} more)", n - 1),
                        }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.origin = Origin::User;
                            // Problems are fixed in the text.
                            this.open_settings(Source::User, true, cx);
                        })),
                ),
                None => d.child(
                    div()
                        .text_size(px(fonts::SECONDARY))
                        .text_color(t.text_faint)
                        .child("Ctrl B files · Ctrl J agent · Ctrl , settings · Ctrl W close"),
                ),
            })
    }

    /// The theme switch: a disc (hollow light, half system, full dark) and
    /// the current choice; a click moves to the next.
    fn render_theme_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let choice = appearance::choice(cx);
        let fill = match choice {
            ThemeChoice::Light => 0.,
            ThemeChoice::System => 0.5,
            ThemeChoice::Dark => 1.,
        };
        button_base(&t, "theme-switch", ButtonKind::Ghost, ButtonSize::Medium)
            .text_size(px(fonts::SECONDARY))
            .child(
                div()
                    .size(px(THEME_DISC))
                    .rounded_full()
                    .border_1()
                    .border_color(t.text_muted)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fill)).bg(t.text_muted)),
            )
            .child(div().font_family(t.style.font_label).child(t.style.label(choice.label()).into_owned()))
            // Keep the window from starting a move under the button.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.origin = Origin::User;
                this.cycle_theme(cx);
            }))
    }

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

    /// While a tab is dragged, each hidden dock shows a faint bar at its
    /// window edge: bring the tab there to open it.
    fn render_edge_hints(&self, shown: &Layout) -> Vec<AnyElement> {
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
}

impl Workspace {
    /// The drop ghost: a translucent accent island, or a caret between tabs.
    fn render_ghost(&self) -> Option<AnyElement> {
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

/// An agent notification's tag: the workspace and the tab it brings back.
fn notification_tag(workspace: gpui::EntityId, tab: TabId) -> String {
    format!("agent-{}-{tab}", workspace.as_u64())
}

/// A click on an agent notification: its window comes forward, showing the tab.
pub fn on_notification_click(response: gpui::SystemNotificationResponse, cx: &mut App) {
    for handle in cx.windows() {
        let Some(handle) = handle.downcast::<Workspace>() else { continue };
        let _ = handle.update(cx, |this, window, cx| {
            let entity = cx.entity_id();
            let Some(&tab) = this.layout.tabs.keys().find(|&&tab| response.tag.as_ref() == notification_tag(entity, tab)) else {
                return;
            };
            window.activate_window();
            this.origin = Origin::User;
            this.activate_tab(tab, cx);
        });
    }
}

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

/// Tells the language servers what `path`'s buffer holds now.
fn sync_lsp(path: &Path, buffer: &Entity<FileBuffer>, saved: bool, cx: &mut App) {
    let Some(lsp) = Lsp::global(cx) else { return };
    let version = buffer.read(cx).buffer.version();
    lsp.update(cx, |lsp, cx| lsp.sync(path, version, |cx| buffer.read(cx).buffer.text(), saved, cx));
}

/// Layouts are saved per project under `$XDG_STATE_HOME/yaat/layouts`,
/// outside the project so they never show up in its git status.
/// Yaat's state folder (`$XDG_STATE_HOME/yaat`).
pub(crate) fn state_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("yaat"))
}

fn layout_path(root: &Path) -> Option<PathBuf> {
    let name = root.to_string_lossy().replace('/', "%");
    Some(state_dir()?.join("layouts").join(format!("{name}.json")))
}

/// Where the docks' arrangement every project shares is kept.
fn shared_docks_path() -> Option<PathBuf> {
    Some(state_dir()?.join("docks.json"))
}

/// The project's layout, its docks arranged as every project shares them.
fn load_layout(root: &Path) -> Layout {
    let saved = layout_path(root)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|json| serde_json::from_str::<Layout>(&json).ok());
    let mut layout = match saved {
        Some(mut layout) => {
            layout.sanitize(root);
            layout
        }
        None => Layout::default(),
    };
    let shared = shared_docks_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|json| serde_json::from_str::<crate::shell::layout::SharedDocks>(&json).ok());
    if let Some(shared) = shared {
        layout.apply_shared_docks(&shared);
    }
    layout
}

fn save_layout(root: &Path, layout: &Layout) {
    let Some(path) = layout_path(root) else { return };
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(layout).unwrap_or_default()));
    if let Err(e) = result {
        eprintln!("scroll: cannot save layout to {}: {e}", path.display());
    }
    // The docks' arrangement, for every project.
    if let Some(path) = shared_docks_path()
        && let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&layout.shared_docks()).unwrap_or_default())
    {
        eprintln!("yaat: cannot save the docks to {}: {e}", path.display());
    }
}
