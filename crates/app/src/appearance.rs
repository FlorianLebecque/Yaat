//! Light and dark: the `"appearance"` settings, the theme in use, and
//! switching between them from the title bar or the `appearance.cycle_theme`
//! command.
//!
//! The theme in use is a GPUI global; views copy it at the top of `render`,
//! so a switch shows on the next frame everywhere. A switch crossfades every
//! colour over `motion::THEME`.

use std::time::Instant;

use gpui::{App, BorrowAppContext as _, Global, Window, WindowAppearance};
use scroll_core::settings::{Settings, Source, set_value};
use scroll_ui::{Theme, motion};
use serde::{Deserialize, Serialize};

use crate::{
    registry::{self, Module, Registry},
    settings,
};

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
}

/// `"appearance"` settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    /// `"system"`, `"light"` or `"dark"`.
    pub theme: ThemeChoice,
}

impl Settings for AppearanceSettings {
    const NAMESPACE: &'static str = "appearance";
    const FIELDS: &'static [scroll_core::settings::Field] = &[scroll_core::settings::Field {
        key: "theme",
        title: "Theme",
        help: "Light, dark, or follow the desktop.",
        kind: scroll_core::settings::Kind::Choice(&["system", "light", "dark"]),
    }];
}

pub struct AppearanceModule;

impl Module for AppearanceModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<AppearanceSettings>();
        r.command("appearance.cycle_theme", "Switch Theme", |w, _, cx| w.cycle_theme(cx)).agent_callable();
        r.menu_command("app.view", "appearance.cycle_theme").group("2_appearance");
    }
}

/// Whether the desktop asks for dark, as GPUI reads it from the window.
pub fn system_is_dark(window: &Window) -> bool {
    matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

pub fn choice(cx: &App) -> ThemeChoice {
    registry::settings::<AppearanceSettings>(cx, None).theme
}

/// A switch under way: the theme in use crossfades from `from` to `to`.
struct Switch {
    from: Theme,
    to: Theme,
    start: Instant,
}

/// The theme the settings ask for, and the switch toward it if one is running.
struct Target {
    dark: bool,
    switch: Option<Switch>,
}

impl Global for Target {}

/// Makes the theme the settings ask for the one in use: at once the first
/// time, then by a crossfade from whatever is showing. True if it changed.
pub fn apply(system_dark: bool, cx: &mut App) -> bool {
    let dark = match choice(cx) {
        ThemeChoice::System => system_dark,
        ThemeChoice::Light => false,
        ThemeChoice::Dark => true,
    };
    let to = if dark { Theme::dark() } else { Theme::light() };
    match cx.try_global::<Target>() {
        Some(target) if target.dark == dark => false,
        Some(_) => {
            // From what is on screen, so a switch mid-switch turns back smoothly.
            let from = *cx.global::<Theme>();
            cx.set_global(Target { dark, switch: Some(Switch { from, to, start: Instant::now() }) });
            true
        }
        None => {
            cx.set_global(Target { dark, switch: None });
            cx.set_global(to);
            true
        }
    }
}

/// Advances a running switch; the workspace calls it first thing in each
/// render, so every view below draws with this frame's colours.
pub fn step(window: &mut Window, cx: &mut App) {
    let Some(switch) = cx.try_global::<Target>().and_then(|t| t.switch.as_ref()) else {
        return;
    };
    let t = switch.start.elapsed().as_secs_f32() / motion::THEME.as_secs_f32();
    if t >= 1. {
        let to = switch.to;
        cx.global_mut::<Target>().switch = None;
        cx.set_global(to);
        return;
    }
    let theme = switch.from.mix(&switch.to, motion::standard()(t));
    cx.set_global(theme);
    window.request_animation_frame();
}

/// Saves `choice` in the user settings file, keeping the rest of the file
/// as it is, and loads it at once.
pub fn save_choice(choice: ThemeChoice, cx: &mut App) -> Result<(), String> {
    let path = settings::user_path().ok_or("no user settings path (HOME is not set)")?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let value = serde_json::to_value(choice).map_err(|e| e.to_string())?;
    let text = set_value(&text, AppearanceSettings::NAMESPACE, "theme", &value)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
    cx.update_global::<Registry, _>(|r, _| r.load_settings(Source::User, Some(&text)));
    Ok(())
}
