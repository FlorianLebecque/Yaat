//! The registry modules plug into: commands (with keybindings and `when`
//! conditions) and typed settings
//! (Stele: project/scroll/architecture/registries-commands-menus-settings).
//! A later WASM plugin API wraps these same calls.

use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    path::Path,
    rc::Rc,
};

use gpui::{Action, App, Context, Global, KeyBinding, SharedString, Window};
use scroll_core::{
    settings::{Settings, SettingsStore, Source},
    when::{self, When},
};

use crate::workspace::{Origin, Workspace};

/// A feature of Scroll: registers what it contributes, once, at start.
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
    #[allow(dead_code)] // The palette (and #28's menus) read it next.
    pub title: SharedString,
    pub when: Option<When>,
    /// Agents may run it (through Scroll's MCP server). Off unless a module
    /// says so.
    pub agent_callable: bool,
    pub keys: Vec<SharedString>,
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

#[derive(Default)]
pub struct Registry {
    commands: BTreeMap<SharedString, Command>,
    pub settings: SettingsStore,
    /// Bumped whenever a settings layer changes; drops the cache.
    settings_generation: u64,
    cache: RefCell<HashMap<(TypeId, Option<String>), (u64, Rc<dyn Any>)>>,
    /// Problems found while registering (bad `when` conditions).
    problems: Vec<String>,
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

    /// Available only when the condition holds (see `scroll_core::when`).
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
                handler: Rc::new(handler),
            },
        );
        CommandBuilder { registry: self, id }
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
    #[allow(dead_code)] // The palette and the MCP listing read it next.
    pub fn commands(&self) -> impl Iterator<Item = &Command> {
        self.commands.values()
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.get(id)
    }

    /// Loads a settings file's text into its layer (`None`: the file is gone).
    pub fn load_settings(&mut self, source: Source, text: Option<&str>) {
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

    pub fn problems(&self) -> Vec<String> {
        let mut out = self.problems.clone();
        out.extend(self.settings.problems());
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
            for k in &c.keys {
                let action = Box::new(RunCommand { id: c.id.clone() });
                match KeyBinding::load(k, action, None, false, None, cx) {
                    Ok(binding) => bindings.push(binding),
                    Err(e) => registry.problems.push(format!("command {}: key \"{k}\": {e}", c.id)),
                }
            }
        }
        for problem in registry.problems() {
            eprintln!("scroll: {problem}");
        }
        cx.bind_keys(bindings);
        cx.set_global(registry);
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
    fn agents_only_run_what_is_marked_for_them() {
        let r = registry();
        let mut keys = when::Context::new();
        keys.set("pane.tab_count", 1usize);
        assert_eq!(r.check("tab.close", Origin::Agent, &keys).err(), Some(RunError::NotForAgents));
        assert!(r.check("dock.toggle", Origin::Agent, &keys).is_ok());
        assert!(r.check("tab.close", Origin::System, &keys).is_ok());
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
}
