//! The registry modules plug into: commands (with keybindings and `when`
//! conditions), typed settings, viewers, tab kinds, status items and the
//! tools agents may call (Stele: project/yaat/architecture/registries-commands-menus-settings,
//! project/yaat/architecture/agent-tools-over-mcp).
//! A later WASM plugin API wraps these same calls.

use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{Action, AnyView, App, Context, EntityId, Global, KeyBinding, KeyBindingContextPredicate, SharedString, Window};
use serde_json::Value;
use yaat_core::{
    vcs::forge::Forge,
    settings::{Settings, SettingsStore, Source},
    settings::when::{self, When},
};

use crate::{
    viewers::{Viewer, ViewerHost},
    shell::layout::{TabId, TabKind},
    shell::tab::Item,
    shell::workspace::{Origin, Workspace},
};

/// The Open With submenu: the text editor, then every viewer for the file.
pub const OPEN_WITH: &str = "open_with";

/// A feature of Yaat: registers what it contributes, once, at start.
pub trait Module {
    fn register(&self, r: &mut Registry);
}

/// Keybindings dispatch commands by id through this one action.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = scroll, no_json)]
pub struct RunCommand {
    pub id: SharedString,
}

pub type Handler = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;

pub struct Command {
    pub id: SharedString,
    /// What the command palette and menus show.
    pub title: SharedString,
    pub when: Option<When>,
    /// Agents may run it (through Yaat's MCP server). Off unless a module
    /// says so.
    pub agent_callable: bool,
    pub keys: Vec<SharedString>,
    /// GPUI key context the keybindings apply in (`TextEdit`): they act only
    /// while focus is inside an element with that context, so they never
    /// take keys from elsewhere.
    pub key_context: Option<SharedString>,
    pub handler: Handler,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RunError {
    Unknown,
    /// Its `when` condition is false here.
    Unavailable,
    /// An agent asked for a command not marked agent-callable.
    NotForAgents,
}

/// What a menu item does: run a command, or open a submenu.
#[derive(Clone, Debug, PartialEq)]
pub enum MenuEntry {
    Command(SharedString),
    Submenu { menu: SharedString, title: SharedString },
}

/// An item a module adds to a menu.
#[derive(Clone, Debug)]
pub struct MenuItem {
    pub menu: SharedString,
    pub entry: MenuEntry,
    /// Items are grouped by this name, groups sorted by it ("1_open",
    /// "2_close"), with a divider between groups.
    pub group: SharedString,
    pub order: i32,
    pub when: Option<When>,
}

/// A title in the application menu bar, opening the menu `menu`.
#[derive(Clone, Debug)]
pub struct MenuBarEntry {
    pub menu: SharedString,
    pub title: SharedString,
    pub order: i32,
}

/// A menu item ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownItem {
    pub entry: MenuEntry,
    pub title: SharedString,
    /// The first keybinding, as shown ("Ctrl Shift J").
    pub keys: Option<SharedString>,
    pub enabled: bool,
}

/// How a menu treats items whose conditions are false.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// Menu bar: shown, dimmed. The menu keeps its shape.
    Disable,
    /// Context menus: left out. Only what applies is offered.
    Hide,
}

/// Which end of the status bar an item sits at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusSide {
    Left,
    Right,
}

/// What a status item is drawn for.
pub struct StatusCx<'a> {
    pub root: &'a Path,
    pub theme: yaat_ui::Theme,
}

/// Draws a status item; None hides it.
pub type StatusRender = Rc<dyn Fn(&StatusCx, &mut App) -> Option<gpui::AnyElement>>;

/// An item a module shows in the status bar.
#[derive(Clone)]
pub struct StatusItem {
    pub id: SharedString,
    pub side: StatusSide,
    /// Lower first, from its end of the bar inward.
    pub order: i32,
    pub render: StatusRender,
    /// The command a click runs.
    pub command: Option<SharedString>,
}

pub struct StatusItemBuilder<'a> {
    registry: &'a mut Registry,
}

impl StatusItemBuilder<'_> {
    pub fn order(self, order: i32) -> Self {
        if let Some(item) = self.registry.status_items.last_mut() {
            item.order = order;
        }
        self
    }

    pub fn command(self, command: &str) -> Self {
        if let Some(item) = self.registry.status_items.last_mut() {
            item.command = Some(command.to_string().into());
        }
        self
    }
}

/// What a module does when a project opens in a window: start watching it.
pub type ProjectHook = Rc<dyn Fn(&Path, &mut Context<Workspace>)>;

/// A tab's title: from its kind, the project folder, and the title its view
/// set (an agent's first prompt, a shell's command), if any.
pub type TabTitle = Rc<dyn Fn(&TabKind, &Path, Option<&SharedString>) -> SharedString>;

/// Makes a tab's view the first time it shows, subscribed to its events.
/// None: it cannot be shown (a viewer gone); a tab with a path then shows
/// its file as text.
pub type TabBuild = Rc<dyn Fn(&mut Workspace, TabId, &TabKind, &mut Context<Workspace>) -> Option<Item>>;

/// A kind of tab, registered by the module that owns it.
pub struct TabKindDef {
    /// `TabKind::kind`, and the `tab.kind` context key.
    pub id: &'static str,
    /// A panel every project has once (the file tree, the Terminals list):
    /// where it sits in the docks is shared by every project.
    pub panel: bool,
    /// Its path is a project file it shows: renaming the file follows it,
    /// a file gone closes it, commands on the target file act on it.
    pub shows_file: bool,
    pub title: TabTitle,
    pub build: TabBuild,
}

/// An agent tool that runs in the app, on the workspace of the agent that
/// called it: its text, or an error the agent reads.
pub type AgentToolHandler =
    Rc<dyn Fn(&yaat_mcp::Call, &mut Workspace, &mut Window, &mut Context<Workspace>) -> Result<String, String>>;

/// A call to an app tool, on its way from an agent session's thread to the
/// main thread.
struct AppCall {
    tool: String,
    call: yaat_mcp::Call,
    reply: yaat_mcp::Reply,
}

struct AppCalls {
    tx: async_channel::Sender<AppCall>,
    rx: async_channel::Receiver<AppCall>,
}

impl Default for AppCalls {
    fn default() -> Self {
        let (tx, rx) = async_channel::unbounded();
        Self { tx, rx }
    }
}

#[derive(Default)]
pub struct Registry {
    commands: BTreeMap<SharedString, Command>,
    /// Every tool agents may call, handed to each session; shared once
    /// registering is over.
    mcp: Arc<yaat_mcp::Tools>,
    agent_tools: BTreeMap<String, AgentToolHandler>,
    app_calls: AppCalls,
    /// The agent tools on a Unix socket, for agents that start MCP servers
    /// as processes (`yaat mcp`).
    mcp_socket: Option<(PathBuf, yaat_mcp::socket::Listener)>,
    menu_items: Vec<MenuItem>,
    menu_bar: Vec<MenuBarEntry>,
    viewers: Vec<Viewer>,
    tab_kinds: BTreeMap<&'static str, TabKindDef>,
    forges: Vec<Arc<dyn Forge>>,
    status_items: Vec<StatusItem>,
    project_hooks: Vec<ProjectHook>,
    pub settings: SettingsStore,
    /// Bumped whenever a settings layer changes; drops the cache.
    settings_generation: u64,
    /// Each file's text as last loaded.
    layer_texts: BTreeMap<Source, String>,
    cache: RefCell<HashMap<(TypeId, Option<String>), (u64, Rc<dyn Any>)>>,
    /// Problems found while registering (bad `when` conditions).
    problems: Vec<String>,
    /// What is wrong with the theme file in use (`appearance::apply`).
    pub theme_problems: Vec<String>,
}

impl Global for Registry {}

/// Builder returned by [`Registry::command`].
pub struct CommandBuilder<'a> {
    registry: &'a mut Registry,
    id: SharedString,
}

impl CommandBuilder<'_> {
    fn command(&mut self) -> &mut Command {
        self.registry.commands.get_mut(&self.id).unwrap()
    }

    /// Available only when the condition holds (see `yaat_core::settings::when`).
    pub fn when(mut self, condition: &str) -> Self {
        match When::parse(condition) {
            Ok(w) => self.command().when = Some(w),
            Err(e) => {
                let id = self.id.clone();
                self.registry.problems.push(format!("command {id}: when \"{condition}\": {e}"));
                // A broken condition never holds: the command stays off.
                self.command().when = When::parse("false").ok();
            }
        }
        self
    }

    /// A default keybinding, in GPUI's notation (`ctrl-b`, `ctrl-shift-j`).
    pub fn key(mut self, keystrokes: &str) -> Self {
        self.command().keys.push(keystrokes.to_string().into());
        self
    }

    pub fn agent_callable(mut self) -> Self {
        self.command().agent_callable = true;
        self
    }

    /// Binds the keys only inside this GPUI key context (see `Command::key_context`).
    pub fn key_context(mut self, context: &str) -> Self {
        self.command().key_context = Some(context.to_string().into());
        self
    }
}

/// Builder returned by [`Registry::menu_command`] and [`Registry::submenu`].
pub struct MenuItemBuilder<'a> {
    registry: &'a mut Registry,
}

impl MenuItemBuilder<'_> {
    fn item(&mut self) -> &mut MenuItem {
        self.registry.menu_items.last_mut().unwrap()
    }

    pub fn group(mut self, group: &str) -> Self {
        self.item().group = group.to_string().into();
        self
    }

    pub fn order(mut self, order: i32) -> Self {
        self.item().order = order;
        self
    }

    /// Shown (or enabled) only when the condition holds, on top of the
    /// command's own condition.
    pub fn when(mut self, condition: &str) -> Self {
        match When::parse(condition) {
            Ok(w) => self.item().when = Some(w),
            Err(e) => {
                let menu = self.item().menu.clone();
                self.registry.problems.push(format!("menu {menu}: when \"{condition}\": {e}"));
                self.item().when = When::parse("false").ok();
            }
        }
        self
    }
}

/// `ctrl-shift-j` as people read it: `Ctrl Shift J`.
pub fn pretty_keys(keys: &str) -> String {
    let word = |part: &str| match part {
        "ctrl" => "Ctrl".to_string(),
        "shift" => "Shift".to_string(),
        "alt" => "Alt".to_string(),
        "cmd" | "super" | "secondary" => "Super".to_string(),
        p if p.chars().count() == 1 => p.to_uppercase(),
        p => {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
        }
    };
    keys.split(' ')
        .map(|stroke| {
            // The key is what follows the last `-` separator; it can itself
            // be `-` (`ctrl--`).
            let (mods, key) = match stroke.strip_suffix("--") {
                Some(mods) => (mods, "-"),
                None => stroke.rsplit_once('-').unwrap_or(("", stroke)),
            };
            mods.split('-').filter(|m| !m.is_empty()).map(word).chain([word(key)]).collect::<Vec<_>>().join(" ")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Registry {
    pub fn command(
        &mut self,
        id: &str,
        title: &str,
        handler: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
    ) -> CommandBuilder<'_> {
        let id: SharedString = id.to_string().into();
        if self.commands.contains_key(&id) {
            self.problems.push(format!("command {id} registered twice; the last one wins"));
        }
        self.commands.insert(
            id.clone(),
            Command {
                id: id.clone(),
                title: title.to_string().into(),
                when: None,
                agent_callable: false,
                keys: Vec::new(),
                key_context: None,
                handler: Rc::new(handler),
            },
        );
        CommandBuilder { registry: self, id }
    }

    /// Adds a title to the application menu bar.
    pub fn menu_bar(&mut self, menu: &str, title: &str, order: i32) {
        self.menu_bar.push(MenuBarEntry { menu: menu.to_string().into(), title: title.to_string().into(), order });
        self.menu_bar.sort_by_key(|e| e.order);
    }

    /// Adds a command to a menu.
    pub fn menu_command(&mut self, menu: &str, command: &str) -> MenuItemBuilder<'_> {
        self.add_menu_item(menu, MenuEntry::Command(command.to_string().into()))
    }

    /// Adds a submenu to a menu; items go into `submenu` like any menu.
    pub fn submenu(&mut self, menu: &str, submenu: &str, title: &str) -> MenuItemBuilder<'_> {
        let entry = MenuEntry::Submenu { menu: submenu.to_string().into(), title: title.to_string().into() };
        self.add_menu_item(menu, entry)
    }

    fn add_menu_item(&mut self, menu: &str, entry: MenuEntry) -> MenuItemBuilder<'_> {
        self.menu_items.push(MenuItem { menu: menu.to_string().into(), entry, group: "".into(), order: 0, when: None });
        MenuItemBuilder { registry: self }
    }

    /// Registers a viewer for files with these extensions (no dot), and the
    /// command `viewer.open.<id>` that opens the target file in it, listed in
    /// the Open With menu. `default`: files with these extensions open in it
    /// rather than the text editor.
    pub fn viewer(
        &mut self,
        id: &str,
        title: &str,
        extensions: &[&str],
        default: bool,
        build: impl Fn(ViewerHost, &mut App) -> AnyView + 'static,
    ) {
        let viewer = Viewer {
            id: id.to_string().into(),
            extensions: extensions.iter().map(|e| e.to_lowercase()).collect(),
            default,
            build: Rc::new(build),
        };
        let (command, condition) = (viewer.command_id(), viewer.condition());
        let viewer_id = viewer.id.clone();
        if self.viewers.iter().any(|v| v.id == viewer.id) {
            self.problems.push(format!("viewer {id} registered twice; the last one wins"));
            self.viewers.retain(|v| v.id != viewer.id);
        }
        self.viewers.push(viewer);
        // No extensions: only its module's own commands open it.
        if extensions.is_empty() {
            return;
        }
        self.command(&command, title, move |w, _, cx| w.open_target_with(Some(&viewer_id), cx))
            .when(&condition);
        self.menu_command(OPEN_WITH, &command).group("2_viewers");
    }

    pub fn viewers(&self) -> &[Viewer] {
        &self.viewers
    }

    /// Registers a kind of tab.
    pub fn tab_kind(&mut self, def: TabKindDef) {
        if self.tab_kinds.contains_key(def.id) {
            self.problems.push(format!("tab kind {} registered twice; the last one wins", def.id));
        }
        self.tab_kinds.insert(def.id, def);
    }

    pub fn tab_kind_by_id(&self, id: &str) -> Option<&TabKindDef> {
        self.tab_kinds.get(id)
    }

    /// Whether tabs of `kind` are panels (`TabKindDef::panel`).
    pub fn is_panel(&self, kind: &TabKind) -> bool {
        self.tab_kind_by_id(&kind.kind).is_some_and(|d| d.panel)
    }

    /// The project file a tab of `kind` shows, relative to the root.
    pub fn shown_file<'a>(&self, kind: &'a TabKind) -> Option<&'a Path> {
        let def = self.tab_kind_by_id(&kind.kind)?;
        kind.path.as_deref().filter(|_| def.shows_file)
    }

    /// Registers an issue tracker (`yaat_core::vcs::forge`): a project's issues
    /// come from the first one that serves its remote's host.
    pub fn forge(&mut self, forge: impl Forge + 'static) {
        self.forges.push(Arc::new(forge));
    }

    pub fn forges(&self) -> &[Arc<dyn Forge>] {
        &self.forges
    }

    /// Registers an item of the status bar: `render` draws it each frame
    /// (None hides it). The view redraws when the workspace does: a module
    /// whose state changes notifies it (see `on_project_open`).
    pub fn status_item(
        &mut self,
        id: &str,
        side: StatusSide,
        render: impl Fn(&StatusCx, &mut App) -> Option<gpui::AnyElement> + 'static,
    ) -> StatusItemBuilder<'_> {
        if self.status_items.iter().any(|i| i.id == id) {
            self.problems.push(format!("status item {id} registered twice; the last one wins"));
            self.status_items.retain(|i| i.id != id);
        }
        self.status_items.push(StatusItem { id: id.to_string().into(), side, order: 0, render: Rc::new(render), command: None });
        StatusItemBuilder { registry: self }
    }

    pub fn status_items(&self) -> &[StatusItem] {
        &self.status_items
    }

    /// Runs `hook` whenever a project opens in a window, before anything of
    /// it is shown.
    pub fn on_project_open(&mut self, hook: impl Fn(&Path, &mut Context<Workspace>) + 'static) {
        self.project_hooks.push(Rc::new(hook));
    }

    pub fn project_hooks(&self) -> Vec<ProjectHook> {
        self.project_hooks.clone()
    }

    pub fn viewer_by_id(&self, id: &str) -> Option<&Viewer> {
        self.viewers.iter().find(|v| v.id == id)
    }

    pub fn menu_bar_entries(&self) -> &[MenuBarEntry] {
        &self.menu_bar
    }

    /// A menu's items for these context keys, in groups, ready to draw.
    /// An item is available when its own condition and its command's hold;
    /// a submenu with nothing available in it counts as unavailable.
    pub fn menu(&self, menu: &str, keys: &when::Context, unavailable: Unavailable) -> Vec<Vec<ShownItem>> {
        let mut items: Vec<&MenuItem> = self.menu_items.iter().filter(|i| i.menu == menu).collect();
        items.sort_by(|a, b| a.group.cmp(&b.group).then(a.order.cmp(&b.order)));
        let mut groups: Vec<(SharedString, Vec<ShownItem>)> = Vec::new();
        for item in items {
            let holds = item.when.as_ref().is_none_or(|w| w.eval(keys));
            let shown = match &item.entry {
                MenuEntry::Command(id) => {
                    let Some(command) = self.commands.get(id) else {
                        continue;
                    };
                    let enabled = holds && command.when.as_ref().is_none_or(|w| w.eval(keys));
                    ShownItem {
                        entry: item.entry.clone(),
                        title: command.title.clone(),
                        keys: command.keys.first().map(|k| pretty_keys(k).into()),
                        enabled,
                    }
                }
                MenuEntry::Submenu { menu, title } => {
                    let inner = self.menu(menu, keys, Unavailable::Hide);
                    ShownItem {
                        entry: item.entry.clone(),
                        title: title.clone(),
                        keys: None,
                        enabled: holds && !inner.is_empty(),
                    }
                }
            };
            if !shown.enabled && unavailable == Unavailable::Hide {
                continue;
            }
            match groups.last_mut() {
                Some((group, list)) if *group == item.group => list.push(shown),
                _ => groups.push((item.group.clone(), vec![shown])),
            }
        }
        groups.into_iter().map(|(_, list)| list).collect()
    }

    pub fn settings<T: Settings>(&mut self) {
        self.settings.register::<T>();
    }

    /// Whether `origin` may run command `id` with these context keys; its
    /// handler if so.
    pub fn check(&self, id: &str, origin: Origin, keys: &when::Context) -> Result<Handler, RunError> {
        let command = self.get(id).ok_or(RunError::Unknown)?;
        if origin == Origin::Agent && !command.agent_callable {
            return Err(RunError::NotForAgents);
        }
        if command.when.as_ref().is_some_and(|w| !w.eval(keys)) {
            return Err(RunError::Unavailable);
        }
        Ok(command.handler.clone())
    }

    /// Every command, by id: for the command palette and agents.
    pub fn commands(&self) -> impl Iterator<Item = &Command> {
        self.commands.values()
    }

    /// Agent tools that need no app (a GPUI-free crate's `register`), and
    /// the paragraphs of `instructions` agents get.
    pub fn mcp(&mut self) -> &mut yaat_mcp::Tools {
        Arc::get_mut(&mut self.mcp).expect("agent tools are registered at start")
    }

    /// Registers an agent tool that runs in the app, on the workspace of the
    /// agent that called it.
    pub fn agent_tool(
        &mut self,
        name: &str,
        description: &str,
        schema: Value,
        handler: impl Fn(&yaat_mcp::Call, &mut Workspace, &mut Window, &mut Context<Workspace>) -> Result<String, String>
        + 'static,
    ) {
        self.agent_tools.insert(name.to_string(), Rc::new(handler));
        let (calls, tool) = (self.app_calls.tx.clone(), name.to_string());
        self.mcp().add(name, description, schema, move |call, reply| {
            if let Err(e) = calls.try_send(AppCall { tool: tool.clone(), call, reply }) {
                e.into_inner().reply.error("Yaat is closing");
            }
        });
    }

    /// The socket agents reach the agent tools at (through `yaat mcp`).
    #[allow(dead_code)] // ACP sessions read it next (Gitea #56).
    pub fn mcp_socket(&self) -> Option<&Path> {
        self.mcp_socket.as_ref().map(|(path, _)| path.as_path())
    }

    /// Every agent tool, for a new session.
    pub fn agent_tools(&self) -> Arc<yaat_mcp::Tools> {
        self.mcp.clone()
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.get(id)
    }

    /// Loads a settings file's text into its layer (`None`: the file is gone).
    pub fn load_settings(&mut self, source: Source, text: Option<&str>) {
        match text {
            Some(text) => self.layer_texts.insert(source, text.to_string()),
            None => self.layer_texts.remove(&source),
        };
        match text {
            Some(text) => {
                if let Err(e) = self.settings.set_layer(source, text) {
                    eprintln!("scroll: {source:?} settings: {e}");
                }
            }
            None => self.settings.clear_layer(source),
        }
        self.settings_generation += 1;
    }

    /// A settings file's text as last loaded.
    pub fn layer_text(&self, source: Source) -> Option<&str> {
        self.layer_texts.get(&source).map(String::as_str)
    }

    pub fn problems(&self) -> Vec<String> {
        let mut out = self.problems.clone();
        out.extend(self.settings.problems());
        out.extend(self.theme_problems.iter().cloned());
        out
    }

    /// Builds the registry from modules, binds their keys and makes it global.
    pub fn install(modules: &[&dyn Module], user_settings: Option<&Path>, cx: &mut App) {
        let mut registry = Registry::default();
        for module in modules {
            module.register(&mut registry);
        }
        if let Some(path) = user_settings {
            registry.load_settings(Source::User, std::fs::read_to_string(path).ok().as_deref());
        }
        let mut bindings = Vec::new();
        for c in registry.commands.values() {
            let predicate = match c.key_context.as_deref().map(KeyBindingContextPredicate::parse) {
                None => None,
                Some(Ok(p)) => Some(Rc::new(p)),
                Some(Err(e)) => {
                    registry.problems.push(format!("command {}: key context: {e}", c.id));
                    continue;
                }
            };
            for k in &c.keys {
                let action = Box::new(RunCommand { id: c.id.clone() });
                match KeyBinding::load(k, action, predicate.clone(), false, None, cx) {
                    Ok(binding) => bindings.push(binding),
                    Err(e) => registry.problems.push(format!("command {}: key \"{k}\": {e}", c.id)),
                }
            }
        }
        for problem in registry.problems() {
            eprintln!("scroll: {problem}");
        }
        cx.bind_keys(bindings);
        let calls = registry.app_calls.rx.clone();
        let server = yaat_mcp::Server::new(vec![registry.agent_tools()]);
        registry.mcp_socket = yaat_mcp::socket::path().and_then(|path| match yaat_mcp::socket::listen(&path, server) {
            Ok(listener) => Some((path, listener)),
            Err(e) => {
                eprintln!("scroll: agent tools: cannot listen at {}: {e}", path.display());
                None
            }
        });
        cx.set_global(registry);
        cx.spawn(async move |cx| {
            while let Ok(call) = calls.recv().await {
                cx.update(|cx| answer(call, cx));
            }
        })
        .detach();
    }
}

/// A module's settings for a language (its id, e.g. "rust"), cached until a
/// settings file changes.
pub fn settings<T: Settings + Clone>(cx: &App, language: Option<&str>) -> T {
    let registry = cx.global::<Registry>();
    let key = (TypeId::of::<T>(), language.map(str::to_string));
    if let Some((generation, value)) = registry.cache.borrow().get(&key)
        && *generation == registry.settings_generation
        && let Some(value) = value.downcast_ref::<T>()
    {
        return value.clone();
    }
    let value: T = registry.settings.get(language);
    registry.cache.borrow_mut().insert(key, (registry.settings_generation, Rc::new(value.clone())));
    value
}

/// The token naming an agent view's session to Yaat's tools.
pub fn session_token(view: EntityId) -> String {
    format!("agent-{}", view.as_u64())
}

/// Runs an app tool on the workspace holding the agent that called it.
fn answer(c: AppCall, cx: &mut App) {
    let AppCall { tool, call, reply } = c;
    let Some(handler) = cx.global::<Registry>().agent_tools.get(&tool).cloned() else {
        return reply.error(format!("Yaat has no tool {tool}"));
    };
    for window in cx.windows() {
        let Some(workspace) = window.downcast::<Workspace>() else { continue };
        let result = workspace.update(cx, |w, window, cx| {
            w.holds_agent(&call.session.token).then(|| {
                w.set_origin(Origin::Agent);
                handler(&call, w, window, cx)
            })
        });
        if let Ok(Some(result)) = result {
            return reply.done(result);
        }
    }
    reply.error("the agent's tab is closed");
}

/// Runs a command for whoever asked. Checks its condition against the
/// workspace's context keys, and that an agent may run it.
pub fn run(
    id: &str,
    origin: Origin,
    workspace: &mut Workspace,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Result<(), RunError> {
    let keys = workspace.context_keys(cx);
    let handler = cx.global::<Registry>().check(id, origin, &keys)?;
    workspace.set_origin(origin);
    handler(workspace, window, cx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        let mut r = Registry::default();
        r.command("tab.close", "Close Tab", |_, _, _| {}).key("ctrl-w").when("pane.tab_count > 0");
        r.command("dock.toggle", "Toggle Dock", |_, _, _| {}).agent_callable();
        r.command("broken", "Broken", |_, _, _| {}).when("pane.tab_count >");
        r
    }

    #[test]
    fn conditions_gate_commands() {
        let r = registry();
        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 0usize);
        assert_eq!(r.check("tab.close", Origin::User, &keys).err(), Some(RunError::Unavailable));
        keys.set("pane.tab_count", 2usize);
        assert!(r.check("tab.close", Origin::User, &keys).is_ok());
        assert_eq!(r.check("nope", Origin::User, &keys).err(), Some(RunError::Unknown));
    }

    #[test]
    fn a_viewer_adds_its_command_to_open_with_for_its_files() {
        let mut r = Registry::default();
        r.viewer("c4", "C4 Diagram", &["C4"], false, |_, _| unreachable!());
        assert_eq!(r.viewer_by_id("c4").unwrap().extensions, ["c4"]);
        let mut keys = when::Context::new();
        keys.set("resource.path", "/p/model.c4").set("resource.is_dir", false).set("resource.ext", "c4");
        let titles = |r: &Registry, keys: &when::Context| -> Vec<SharedString> {
            r.menu(OPEN_WITH, keys, Unavailable::Hide).concat().into_iter().map(|i| i.title).collect()
        };
        assert_eq!(titles(&r, &keys), ["C4 Diagram"]);
        assert!(r.check("viewer.open.c4", Origin::User, &keys).is_ok());
        keys.set("resource.ext", "rs");
        assert!(titles(&r, &keys).is_empty());
        assert!(r.problems().is_empty());
    }

    #[test]
    fn agents_only_run_what_is_marked_for_them() {
        let r = registry();
        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 1usize);
        assert_eq!(r.check("tab.close", Origin::Agent, &keys).err(), Some(RunError::NotForAgents));
        assert!(r.check("dock.toggle", Origin::Agent, &keys).is_ok());
        assert!(r.check("tab.close", Origin::System, &keys).is_ok());
    }

    #[test]
    fn menus_group_order_and_gate_items() {
        let mut r = registry();
        r.menu_bar("app.view", "View", 1);
        r.menu_bar("app.file", "File", 0);
        r.menu_command("app.file", "tab.close").group("2_close");
        r.menu_command("app.file", "dock.toggle").group("1_view").order(2);
        r.submenu("app.file", "app.file.more", "More").group("1_view").order(1);
        r.menu_command("app.file.more", "dock.toggle").when("dock.visible");
        r.menu_command("app.file", "missing.command").group("3_gone");

        let titles: Vec<_> = r.menu_bar_entries().iter().map(|e| e.title.to_string()).collect();
        assert_eq!(titles, ["File", "View"]);

        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 0usize);
        let groups = r.menu("app.file", &keys, Unavailable::Disable);
        let shape: Vec<Vec<(String, bool)>> = groups
            .iter()
            .map(|g| g.iter().map(|i| (i.title.to_string(), i.enabled)).collect())
            .collect();
        // Groups by name, items by order; an empty submenu and a command
        // whose condition fails are dimmed; unknown commands are dropped.
        assert_eq!(
            shape,
            [vec![("More".into(), false), ("Toggle Dock".into(), true)], vec![("Close Tab".into(), false)]]
        );
        assert_eq!(groups[1][0].keys.as_deref(), Some("Ctrl W"));

        // Context menus leave out what does not apply.
        let hidden = r.menu("app.file", &keys, Unavailable::Hide);
        assert_eq!(hidden.len(), 1);
        keys.set("dock.visible", true);
        assert!(r.menu("app.file", &keys, Unavailable::Hide)[0][0].enabled, "the submenu has an item now");
    }

    #[test]
    fn the_workspace_menus_offer_what_applies() {
        let mut r = Registry::default();
        crate::shell::workspace::WorkspaceModule.register(&mut r);
        assert_eq!(r.problems(), Vec::<String>::new(), "every condition and key parses");

        let titles = |keys: &when::Context, menu: &str| -> Vec<String> {
            r.menu(menu, keys, Unavailable::Hide).into_iter().flatten().map(|i| i.title.to_string()).collect()
        };
        // A lone file tab in the editor area: nothing to close besides it,
        // no split (its pane would be left empty), no move to where it is.
        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 1usize).set("pane.region", "center").set("tab.kind", "file");
        keys.set("resource.path", "/p/a.rs").set("menu.surface", "tab");
        let lone = titles(&keys, "tab");
        assert!(lone.contains(&"Close Tab".to_string()));
        assert!(!lone.contains(&"Close Other Tabs".to_string()));
        assert!(!lone.contains(&"Split Right".to_string()));
        assert!(lone.contains(&"Move To".to_string()));
        assert!(!titles(&keys, "tab.move_to").contains(&"Editor Area".to_string()));

        // Two tabs in the left dock: it stacks, so only Split Down.
        keys.set("pane.tab_count", 2usize).set("pane.region", "left");
        let docked = titles(&keys, "tab");
        assert!(docked.contains(&"Split Down".to_string()) && !docked.contains(&"Split Right".to_string()));
        assert!(docked.contains(&"Close Other Tabs".to_string()));
        assert_eq!(titles(&keys, "tab.move_to"), ["Editor Area", "Right Dock", "Bottom Dock"]);

        // A folder in the tree: nothing to open, still paths to copy.
        let mut folder = when::Context::new();
        folder.set("resource.path", "/p/src").set("resource.is_dir", true).set("menu.surface", "file_tree.entry");
        assert_eq!(
            titles(&folder, "file_tree.entry"),
            ["New File…", "New Folder…", "Reveal in File Manager", "Copy Path", "Copy Relative Path", "Rename…", "Move to Trash"]
        );
        folder.set("resource.is_dir", false);
        assert_eq!(titles(&folder, "file_tree.entry")[2..4], ["Open", "Open to the Side"]);
    }

    #[test]
    fn keys_read_like_people_say_them() {
        assert_eq!(pretty_keys("ctrl-shift-j"), "Ctrl Shift J");
        assert_eq!(pretty_keys("ctrl-,"), "Ctrl ,");
        assert_eq!(pretty_keys("ctrl-k ctrl-s"), "Ctrl K, Ctrl S");
        assert_eq!(pretty_keys("ctrl-`"), "Ctrl `");
        assert_eq!(pretty_keys("ctrl--"), "Ctrl -");
    }

    #[test]
    fn a_broken_condition_is_reported_and_keeps_the_command_off() {
        let r = registry();
        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 5usize);
        assert_eq!(r.check("broken", Origin::User, &keys).err(), Some(RunError::Unavailable));
        assert!(r.problems().iter().any(|p| p.starts_with("command broken: when")));
        let titles: Vec<_> = r.commands().map(|c| (c.id.to_string(), c.title.to_string(), c.keys.len())).collect();
        assert!(titles.contains(&("tab.close".into(), "Close Tab".into(), 1)));
    }

    #[test]
    fn app_tools_queue_their_calls_for_the_main_thread() {
        let mut r = Registry::default();
        r.agent_tool("where", "", serde_json::json!({ "type": "object" }), |_, _, _, _| Ok(String::new()));
        let server = yaat_mcp::Server::new(vec![r.agent_tools()]);
        let token = session_token(EntityId::from(3u64));
        let session = yaat_mcp::Session { token: token.clone(), root: "/p".into() };
        let msg = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "where", "arguments": {} } });
        server.handle(&msg, &session, |_| {});
        let queued = r.app_calls.rx.try_recv().unwrap();
        assert_eq!((queued.tool.as_str(), queued.call.session.token), ("where", token));
    }
}
