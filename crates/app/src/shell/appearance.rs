//! The `"appearance"` settings and the theme in use: which theme (`solid`,
//! `glass`, a shipped theme file or a user one, see `themes.rs`) in which mode
//! (light, dark, or the desktop's; a theme with one variant shows it in
//! both), switching from the title bar or commands, and the
//! window's translucency to match the theme's style.
//!
//! The theme in use is a GPUI global; views copy it at the top of `render`,
//! so a switch shows on the next frame everywhere. A switch crossfades every
//! colour and size over `motion::THEME`.

use std::{collections::HashMap, time::Instant};

use gpui::{
    App, BorrowAppContext as _, Context, Global, Window, WindowAppearance, WindowBackgroundAppearance, WindowId,
};
use yaat_core::settings::{Field, Kind, Settings, Source, set_value};
use yaat_ui::{Theme, motion};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    shell::registry::{self, Module, Registry},
    shell::settings, shell::themes,
    shell::workspace::Workspace,
};

const NAMESPACE: &str = "appearance";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Follow the desktop's light or dark preference.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    /// The next one the switch button offers.
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        match name {
            "system" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// `"appearance"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// `"system"`, `"light"` or `"dark"`.
    pub mode: ThemeChoice,
    /// `"solid"`, `"glass"`, a shipped theme (`"nord"`, …) or a theme file's name. Before themes it held the
    /// mode; such a value still reads as the mode, with the default theme.
    pub theme: String,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self { mode: ThemeChoice::System, theme: themes::DEFAULT.into() }
    }
}

const MODE_FIELD: Field = Field {
    key: "mode",
    title: "Mode",
    help: "Light, dark, or follow the desktop.",
    kind: Kind::Choice(&["system", "light", "dark"]),
};
const THEME_TITLE: &str = "Theme";
const THEME_HELP: &str =
    "Solid, Glass, a shipped theme (Nord, Dracula, …), or a theme file in ~/.config/yaat/themes (View › New Theme…).";

impl Settings for AppearanceSettings {
    const NAMESPACE: &'static str = NAMESPACE;
    /// The theme's options here are the shipped themes; `refresh_names` adds
    /// the theme files found on disk.
    const FIELDS: &'static [Field] =
        &[MODE_FIELD, Field { key: "theme", title: THEME_TITLE, help: THEME_HELP, kind: Kind::Choice(&themes::SHIPPED) }];
}

pub struct AppearanceModule;

impl Module for AppearanceModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<AppearanceSettings>();
        r.command("appearance.cycle_theme", "Switch Light or Dark", |w, _, cx| w.cycle_theme(cx)).agent_callable();
        r.command("appearance.next_theme", "Next Theme", |w, _, cx| next_theme(w, cx)).agent_callable();
        r.command("appearance.new_theme", "New Theme…", |w, _, cx| new_theme(w, cx));
        for id in ["appearance.cycle_theme", "appearance.next_theme", "appearance.new_theme"] {
            r.menu_command("app.view", id).group("2_appearance");
        }
    }
}

/// Whether the desktop asks for dark, as GPUI reads it from the window.
pub fn system_is_dark(window: &Window) -> bool {
    matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

/// The mode and theme name the settings ask for. `mode_set`: some file sets
/// `appearance.mode`, so an old `"theme": "dark"` no longer decides it.
fn selection_of(s: &AppearanceSettings, mode_set: bool) -> (ThemeChoice, String) {
    match ThemeChoice::from_name(&s.theme) {
        Some(old) => (if mode_set { s.mode } else { old }, themes::DEFAULT.to_string()),
        None => (s.mode, s.theme.clone()),
    }
}

fn mode_set(cx: &App) -> bool {
    let store = &cx.global::<Registry>().settings;
    [Source::User, Source::Project].into_iter().any(|s| store.layer_value(s, NAMESPACE, "mode").is_some())
}

/// The mode and theme name in use.
pub fn selection(cx: &App) -> (ThemeChoice, String) {
    selection_of(&registry::settings::<AppearanceSettings>(cx, None), mode_set(cx))
}

/// The mode in use.
pub fn choice(cx: &App) -> ThemeChoice {
    selection(cx).0
}

/// A switch under way: the theme in use crossfades from `from` to `to`.
struct Switch {
    from: Theme,
    to: Theme,
    start: Instant,
}

/// What the theme in use was made from: a change to any of it is a switch.
#[derive(PartialEq)]
struct Key {
    name: String,
    dark: bool,
    /// The theme file's text, user or shipped (so a user file appearing over
    /// a shipped one, or going, is a change); `None` for `solid` and `glass`.
    text: Option<String>,
}

/// The theme the settings ask for, and the switch toward it if one is running.
struct Target {
    key: Key,
    switch: Option<Switch>,
    /// As last passed to `apply`, for `reapply`.
    system_dark: bool,
    /// Each window's background as last set: translucent or not.
    backgrounds: HashMap<WindowId, bool>,
}

impl Global for Target {}

/// The theme names the settings tab offers, as last listed.
struct Names(Vec<String>);

impl Global for Names {}

/// Makes the theme the settings ask for the one in use: at once the first
/// time, then by a crossfade from whatever is showing. True if it changed.
/// Rereads the theme file, so an edit to it is a change.
pub fn apply(system_dark: bool, cx: &mut App) -> bool {
    let (mode, name) = selection(cx);
    let dark = match mode {
        ThemeChoice::System => system_dark,
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
    };
    let loaded = themes::load(&name, dark);
    report(loaded.problems, cx);
    refresh_names(cx);
    let key = Key { name, dark, text: loaded.text };
    let to = loaded.theme;
    match cx.try_global::<Target>() {
        Some(target) if target.key == key => {
            cx.global_mut::<Target>().system_dark = system_dark;
            false
        }
        Some(_) => {
            // From what is on screen, so a switch mid-switch turns back smoothly.
            let from = *cx.global::<Theme>();
            let target = cx.global_mut::<Target>();
            target.key = key;
            target.system_dark = system_dark;
            target.switch = Some(Switch { from, to, start: Instant::now() });
            true
        }
        None => {
            cx.set_global(Target { key, switch: None, system_dark, backgrounds: HashMap::new() });
            cx.set_global(to);
            true
        }
    }
}

/// `apply` with the desktop's preference as last seen; false before the
/// first `apply`.
pub fn reapply(cx: &mut App) -> bool {
    match cx.try_global::<Target>().map(|t| t.system_dark) {
        Some(system_dark) => apply(system_dark, cx),
        None => false,
    }
}

/// The theme file's problems join the settings problems (status bar, log).
fn report(problems: Vec<String>, cx: &mut App) {
    if cx.global::<Registry>().theme_problems == problems {
        return;
    }
    for problem in &problems {
        eprintln!("scroll: {problem}");
    }
    cx.update_global::<Registry, _>(|r, _| r.theme_problems = problems);
}

/// Offers the theme files on disk in the settings tab, beside the built-ins.
fn refresh_names(cx: &mut App) {
    let names = themes::available();
    if cx.try_global::<Names>().is_some_and(|n| n.0 == names) {
        return;
    }
    // Field lists are 'static; a new one leaks only when the files change.
    let options: &'static [&'static str] = Box::leak(names.iter().map(|n| yaat_ui::theme::file::intern(n)).collect());
    let fields: &'static [Field] = Box::leak(Box::new([
        MODE_FIELD,
        Field { key: "theme", title: THEME_TITLE, help: THEME_HELP, kind: Kind::Choice(options) },
    ]));
    cx.update_global::<Registry, _>(|r, _| r.settings.set_fields(NAMESPACE, fields));
    cx.set_global(Names(names));
}

/// The selected theme's user file, watched for edits. For a shipped theme
/// file it is the path a user file would override it from, so one appearing
/// or going away shows at once; `solid` and `glass` have none.
pub fn theme_file(cx: &App) -> Option<std::path::PathBuf> {
    let (_, name) = selection(cx);
    themes::built_in(&name, true).is_none().then(|| themes::path(&name)).flatten()
}

/// Advances a running switch, and sets the window's background to the
/// theme's; the workspace calls it first thing in each render, so every view
/// below draws with this frame's colours.
pub fn step(window: &mut Window, cx: &mut App) {
    let switch = cx.try_global::<Target>().and_then(|t| t.switch.as_ref()).map(|s| (s.from, s.to, s.start));
    if let Some((from, to, start)) = switch {
        let t = start.elapsed().as_secs_f32() / motion::THEME.as_secs_f32();
        if t >= 1. {
            cx.global_mut::<Target>().switch = None;
            cx.set_global(to);
        } else {
            cx.set_global(from.mix(&to, motion::standard()(t)));
            window.request_animation_frame();
        }
    }
    match_background(window, cx);
}

/// Blurred for translucent styles, opaque for the rest. Mid-switch it flips
/// with the style, halfway.
fn match_background(window: &Window, cx: &mut App) {
    let Some(translucent) = cx.try_global::<Theme>().map(|t| t.style.translucent) else { return };
    let id = window.window_handle().window_id();
    let Some(target) = cx.try_global::<Target>() else { return };
    if target.backgrounds.get(&id) == Some(&translucent) {
        return;
    }
    window.set_background_appearance(background(translucent));
    cx.global_mut::<Target>().backgrounds.insert(id, translucent);
}

fn background(translucent: bool) -> WindowBackgroundAppearance {
    if translucent { WindowBackgroundAppearance::Blurred } else { WindowBackgroundAppearance::Opaque }
}

/// The background a new window opens with: the selected theme's. Style is
/// the same in dark and light, so the mode does not matter here.
pub fn startup_background(cx: &App) -> WindowBackgroundAppearance {
    let (_, name) = selection(cx);
    background(themes::load(&name, true).theme.style.translucent)
}

/// Sets `appearance.<key>` in the user settings file, keeping the rest of
/// the file as it is, and loads it at once.
fn save(values: &[(&str, Value)], cx: &mut App) -> Result<(), String> {
    let path = settings::user_path().ok_or("no user settings path (HOME is not set)")?;
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    for (key, value) in values {
        text = set_value(&text, NAMESPACE, key, value).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    cx.update_global::<Registry, _>(|r, _| r.load_settings(Source::User, Some(&text)));
    Ok(())
}

/// The user file's `appearance.theme`, when it still holds a mode.
fn old_user_mode(cx: &App) -> Option<ThemeChoice> {
    let store = &cx.global::<Registry>().settings;
    store.layer_value(Source::User, NAMESPACE, "theme")?.as_str().and_then(ThemeChoice::from_name)
}

/// Saves the mode; an old mode in `appearance.theme` becomes the default theme.
pub fn save_choice(choice: ThemeChoice, cx: &mut App) -> Result<(), String> {
    let mut values = vec![("mode", serde_json::to_value(choice).map_err(|e| e.to_string())?)];
    if old_user_mode(cx).is_some() {
        values.push(("theme", Value::from(themes::DEFAULT)));
    }
    save(&values, cx)
}

/// Saves the theme; an old mode it replaces moves to `appearance.mode`.
pub fn save_theme(name: &str, cx: &mut App) -> Result<(), String> {
    let mut values = vec![("theme", Value::from(name))];
    if let Some(old) = old_user_mode(cx).filter(|_| !mode_set(cx)) {
        values.push(("mode", serde_json::to_value(old).map_err(|e| e.to_string())?));
    }
    save(&values, cx)
}

/// Solid, Glass, the shipped theme files, then the user's: saved in the user
/// settings, shown at once.
fn next_theme(w: &mut Workspace, cx: &mut Context<Workspace>) {
    let names = themes::available();
    let (_, current) = selection(cx);
    let next = names[names.iter().position(|n| *n == current).map_or(0, |i| (i + 1) % names.len())].clone();
    match save_theme(&next, cx) {
        Err(e) => eprintln!("scroll: could not save the theme: {e}"),
        Ok(()) if selection(cx).1 != next => {
            eprintln!("scroll: project settings set \"appearance.theme\"; Next Theme saved yours under it")
        }
        Ok(()) => {}
    }
    w.settings_changed(Source::User, cx);
    cx.refresh_windows();
}

/// The file `New Theme…` writes and opens.
const NEW_THEME: &str = "my-theme";

/// Writes `themes/my-theme.json` if there is none, over the base of the theme
/// in use with every value listed, selects it and opens it in a tab.
fn new_theme(w: &mut Workspace, cx: &mut Context<Workspace>) {
    let Some(path) = themes::path(NEW_THEME) else {
        eprintln!("scroll: no themes folder (HOME is not set)");
        return;
    };
    if !path.exists() {
        let (_, current) = selection(cx);
        // A user file's base; else the shipped theme in use itself.
        let user = themes::built_in(&current, true)
            .is_none()
            .then(|| themes::path(&current).and_then(|p| std::fs::read_to_string(p).ok()))
            .flatten();
        let base = match user {
            Some(text) => themes::base_of(&text).unwrap_or_else(|| themes::DEFAULT.to_string()),
            None if themes::SHIPPED.contains(&current.as_str()) => current,
            None => themes::DEFAULT.to_string(),
        };
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&path, themes::template(NEW_THEME, &base)));
        if let Err(e) = written {
            eprintln!("scroll: cannot create {}: {e}", path.display());
            return;
        }
    }
    if let Err(e) = save_theme(NEW_THEME, cx) {
        eprintln!("scroll: could not save the theme: {e}");
    }
    w.settings_changed(Source::User, cx);
    w.open_file(&path, cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(json: &str) -> AppearanceSettings {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn an_old_theme_setting_reads_as_the_mode() {
        let old = settings(r#"{ "theme": "dark" }"#);
        assert_eq!(selection_of(&old, false), (ThemeChoice::Dark, "solid".into()));
        // A file that sets the mode too: the mode wins.
        let both = settings(r#"{ "theme": "dark", "mode": "light" }"#);
        assert_eq!(selection_of(&both, true), (ThemeChoice::Light, "solid".into()));
        let new = settings(r#"{ "theme": "glass", "mode": "dark" }"#);
        assert_eq!(selection_of(&new, true), (ThemeChoice::Dark, "glass".into()));
        assert_eq!(selection_of(&AppearanceSettings::default(), false), (ThemeChoice::System, "solid".into()));
    }
}
