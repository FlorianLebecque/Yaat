//! Themes by name: the two in code (`solid`, `glass`), the theme files Yaat
//! ships (`crates/app/themes/<name>.json`, embedded: Nord, Dracula, …) and
//! user theme files in `~/.config/yaat/themes/<name>.json`. A name is a
//! user file first, then a shipped file, then `solid` or `glass` (which no
//! file replaces). Shipped and user files are the same JSON with comments:
//!
//! ```jsonc
//! {
//!   "extends": "solid",                 // the theme under it: "solid", "glass" or a shipped one ("nord")
//!   "modes": ["dark"],                  // the variants it has; leave out for both (or inherit the base's)
//!   "style": { "panel_radius": 6, "raised_shadow": { "x": 4, "y": 4 }, "font_display": "Space Grotesk" },
//!   "dark":  { "accent": "#7aa2f7", "syntax": { "keyword": "oklch(0.72 0.14 300)" }, "ansi": ["#15161e"] },
//!   "light": { "accent": "#2e7de9" },
//! }
//! ```
//!
//! Every key is optional and overrides the base. `extends` names a shipped
//! theme as shipped, so a user `nord.json` may extend `"nord"` to adjust it.
//! `modes` is `["dark"]` or `["light"]` for a theme with one variant: in the
//! mode it lacks, it shows the variant it has (Nord stays dark in light
//! mode). Without `modes` a file has the variants of its base. `style` is
//! shared by both variants: sizes are numbers, `panel_shadow` and
//! `raised_shadow` are `"none"`, `"soft"` or a hard offset `{ "x": 4, "y": 4 }`,
//! fonts are family names (Yaat bundles Space Grotesk, Chakra Petch,
//! Righteous and Nunito Sans), `label_tracking` and `display_tracking` letter
//! spacing in em (negative tightens), `corners` `"round"` or `"bevel"`,
//! `texture` `"none"`, `"scanlines"`, `"grid"` or `"confetti"` behind the panels,
//! drawn in a variant's `texture` colour (and `confetti`, four hues). The old `"depth": true` / `false` still reads,
//! as both shadows soft / none, and is reported as deprecated. Colours are
//! `#rgb`, `#rrggbb`, `#rrggbbaa` or `oklch(L C H)` / `oklch(L C H / A)`;
//! A variant's `"palette": { "background", "foreground", "accent" }` (and an
//! optional `"second"` hue) derives all its colours in OKLCh, meeting Yaat's
//! contrast targets; the colours named beside it override what is derived.
//! `ansi` overrides the first colours of the 16, and the status colours a
//! variant leaves out (`error`, `success`, `info`) follow its red, green and
//! blue there. A bad file falls back to the
//! base (a bad value to the base's value) and says why, it never stops the app.

use std::{io, path::PathBuf};

use yaat_core::settings::strip_jsonc;
use yaat_ui::{
    Theme,
    theme::file::{Modes, Problems, apply_colors, apply_style, commented_values, modes_of},
};
use serde_json::Value;

use crate::shell::settings;

/// The themes in code, in the order `next_theme` offers them.
pub const BUILT_IN: [&str; 2] = ["solid", "glass"];
/// The theme when the settings name none, and the base a file falls back to.
pub const DEFAULT: &str = "solid";

/// A theme file Yaat ships, written as a user's would be.
pub struct Embedded {
    /// The file stem, as `appearance.theme` names it.
    pub name: &'static str,
    pub label: &'static str,
    pub text: &'static str,
}

macro_rules! embedded {
    ($($name:literal => $label:literal),* $(,)?) => {
        &[$(Embedded { name: $name, label: $label, text: include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/themes/", $name, ".json")) }),*]
    };
}

/// The shipped theme files, alphabetical by label (the order they are offered).
pub const EMBEDDED: &[Embedded] = embedded! {
    "amber" => "Amber",
    "brutalist" => "Brutalist",
    "catppuccin" => "Catppuccin",
    "clay" => "Clay",
    "dracula" => "Dracula",
    "github" => "GitHub",
    "gruvbox" => "Gruvbox",
    "nord" => "Nord",
    "nortern" => "Nortern",
    "one" => "One",
    "punk-runner" => "Punk Runner",
    "retro-arcade" => "Retro Arcade",
    "rose-pine" => "Rosé Pine",
    "solarized" => "Solarized",
    "tactical" => "Tactical",
    "tokyo-night" => "Tokyo Night",
};

/// Every theme Yaat ships, in order: `BUILT_IN`, then `EMBEDDED` (a test
/// keeps the two lists in step). The settings' choice before the files are listed.
pub const SHIPPED: [&str; 18] = [
    "solid",
    "glass",
    "amber",
    "brutalist",
    "catppuccin",
    "clay",
    "dracula",
    "github",
    "gruvbox",
    "nord",
    "nortern",
    "one",
    "punk-runner",
    "retro-arcade",
    "rose-pine",
    "solarized",
    "tactical",
    "tokyo-night",
];

/// `~/.config/yaat/themes`, beside the user settings file.
pub fn dir() -> Option<PathBuf> {
    Some(settings::user_path()?.parent()?.join("themes"))
}

/// A user theme's file; `None` for names that are not plain file names.
pub fn path(name: &str) -> Option<PathBuf> {
    let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\']);
    plain.then(|| dir().map(|d| d.join(format!("{name}.json")))).flatten()
}

/// The shipped themes, then the user's other theme files by name.
pub fn available() -> Vec<String> {
    let user: Vec<String> = dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            (path.extension()? == "json").then(|| path.file_stem()?.to_str().map(str::to_string)).flatten()
        })
        .filter(|n| path(n).is_some())
        .collect();
    ordered(user)
}

/// `SHIPPED`, then the user files' names sorted; a user file named like a
/// shipped theme overrides it in its place.
fn ordered(mut user: Vec<String>) -> Vec<String> {
    user.retain(|n| !SHIPPED.contains(&n.as_str()));
    user.sort();
    SHIPPED.iter().map(|s| s.to_string()).chain(user).collect()
}

/// `solid` or `glass`, the themes in code.
pub fn built_in(name: &str, dark: bool) -> Option<Theme> {
    match name {
        "glass" => Some(Theme::glass(dark)),
        "solid" => Some(Theme::solid(dark)),
        _ => None,
    }
}

/// A shipped theme file by name.
pub fn embedded(name: &str) -> Option<&'static Embedded> {
    EMBEDDED.iter().find(|e| e.name == name)
}

/// The name to show: "Solid", "Rosé Pine", or a user file's name.
pub fn label(name: &str) -> String {
    match name {
        "solid" => "Solid".into(),
        "glass" => "Glass".into(),
        _ => embedded(name).map_or_else(|| name.to_string(), |e| e.label.to_string()),
    }
}

/// A shipped theme (`solid`, `glass` or a shipped file, not a user file) in
/// the variant shown for `dark`, with the variants it has.
pub fn shipped(name: &str, dark: bool) -> Option<(Theme, Modes)> {
    if let Some(theme) = built_in(name, dark) {
        return Some((theme, Modes::Both));
    }
    let e = embedded(name)?;
    let (theme, modes, _) = build(e.name, e.text, dark, &mut vec![e.name]);
    Some((theme, modes))
}

/// A theme as loaded: what to show, what was wrong with its file, and the
/// file's text (so a reload can tell whether it changed).
pub struct Loaded {
    pub theme: Theme,
    pub problems: Vec<String>,
    pub text: Option<String>,
}

/// The theme `name` in dark or light (or the variant it has): `solid` or
/// `glass`, else a user file over its base, else a shipped file.
pub fn load(name: &str, dark: bool) -> Loaded {
    load_with(name, dark, |name| path(name).map(|p| std::fs::read_to_string(&p).map_err(|e| (e, p))))
}

/// `load`, reading user files through `read`: `None` when the name has no
/// user file path, else the file's text or why it could not be read.
fn load_with(name: &str, dark: bool, read: impl Fn(&str) -> Option<Result<String, (io::Error, PathBuf)>>) -> Loaded {
    if let Some(theme) = built_in(name, dark) {
        return Loaded { theme, problems: Vec::new(), text: None };
    }
    let mut problems = Vec::new();
    match read(name) {
        Some(Ok(text)) => {
            let (theme, problems) = from_text(name, &text, dark);
            return Loaded { theme, problems, text: Some(text) };
        }
        Some(Err((e, _))) if e.kind() == io::ErrorKind::NotFound && embedded(name).is_some() => {}
        Some(Err((e, path))) => {
            let instead = embedded(name).map_or(DEFAULT, |e| e.name);
            problems.push(format!("theme \"{name}\": cannot read {}: {e}; showing {instead}", path.display()));
        }
        None => {}
    }
    match embedded(name) {
        Some(e) => {
            let (theme, _, more) = build(e.name, e.text, dark, &mut vec![e.name]);
            problems.extend(more);
            // The text tells a reload this from a user file of the same name.
            Loaded { theme, problems, text: Some(e.text.to_string()) }
        }
        None => {
            if problems.is_empty() {
                problems.push(format!("theme \"{name}\": no such theme; showing {DEFAULT}"));
            }
            Loaded { theme: built_in(DEFAULT, dark).expect("the default is built in"), problems, text: None }
        }
    }
}

/// The base a theme file names in `extends`, if it reads and is shipped.
pub fn base_of(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(&strip_jsonc(text)).ok()?;
    value.get("extends")?.as_str().filter(|b| SHIPPED.contains(b)).map(str::to_string)
}

/// A user theme file's text over its base, in dark or light (or the variant
/// it has), with what was wrong.
pub fn from_text(name: &str, text: &str, dark: bool) -> (Theme, Vec<String>) {
    let (theme, _, problems) = build(name, text, dark, &mut Vec::new());
    (theme, problems)
}

/// What `extends` names.
#[derive(Clone, Copy)]
enum Base {
    Code(&'static str),
    File(&'static Embedded),
}

impl Base {
    /// The base in the variant shown for `dark`, its variants and problems.
    fn build(self, dark: bool, chain: &mut Vec<&'static str>) -> (Theme, Modes, Vec<String>) {
        match self {
            Self::Code(name) => (built_in(name, dark).unwrap(), Modes::Both, Vec::new()),
            Self::File(e) => {
                chain.push(e.name);
                let built = build(e.name, e.text, dark, chain);
                chain.pop();
                built
            }
        }
    }
}

/// A theme file's text over its base: the variant shown for `dark`, the
/// variants it has, and what was wrong (the base's first). `chain` holds the
/// shipped themes being built, to refuse an `extends` that loops back.
fn build(name: &str, text: &str, dark: bool, chain: &mut Vec<&'static str>) -> (Theme, Modes, Vec<String>) {
    let mut out = Problems { name, list: Vec::new() };
    let map = match serde_json::from_str::<Value>(&strip_jsonc(text)) {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            out.push("", &format!("the file must hold one {{ … }} object; showing {DEFAULT}"));
            return (built_in(DEFAULT, dark).unwrap(), Modes::Both, out.list);
        }
        Err(e) => {
            out.push("", &format!("{e}; showing {DEFAULT}"));
            return (built_in(DEFAULT, dark).unwrap(), Modes::Both, out.list);
        }
    };
    let base = match map.get("extends") {
        None => Base::Code(DEFAULT),
        Some(Value::String(s)) => {
            if let Some(b) = BUILT_IN.iter().find(|b| *b == s) {
                Base::Code(*b)
            } else if let Some(e) = embedded(s) {
                if chain.contains(&e.name) {
                    out.push("extends", &format!("\"{s}\" leads back to this theme; using {DEFAULT}"));
                    Base::Code(DEFAULT)
                } else {
                    Base::File(e)
                }
            } else {
                out.push("extends", &format!("\"{s}\" is not a shipped theme (\"solid\", \"glass\", \"nord\", …); using {DEFAULT}"));
                Base::Code(DEFAULT)
            }
        }
        Some(other) => {
            out.push("extends", &format!("{other} is not a theme name; using {DEFAULT}"));
            Base::Code(DEFAULT)
        }
    };
    for key in map.keys().filter(|k| !["extends", "modes", "style", "dark", "light"].contains(&k.as_str())) {
        out.push(key, "unknown key (ignored)");
    }
    let own_modes = map.get("modes").and_then(|v| {
        let modes = modes_of(v);
        if modes.is_none() {
            out.push("modes", &format!("{v} is not [\"dark\"], [\"light\"] or both (ignored)"));
        }
        modes
    });
    // The base built for the mode asked; again for the variant shown, if
    // this file's modes make that the other one.
    let (mut theme, base_modes, mut base_problems) = base.build(dark, chain);
    let modes = own_modes.unwrap_or(base_modes);
    let shown = modes.shows(dark);
    if theme.is_dark != shown {
        (theme, _, base_problems) = base.build(shown, chain);
    }
    theme.is_dark = shown;
    if let Some(v) = map.get("style") {
        apply_style(&mut theme.style, v, &mut out);
    }
    // Both variants are read, so a mistake in the other shows now too.
    for (variant, is_dark) in [("dark", true), ("light", false)] {
        let Some(v) = map.get(variant) else { continue };
        if !modes.offers(is_dark) {
            out.push(variant, &format!("not among the theme's \"modes\" {:?} (ignored)", modes.names()));
        }
        if is_dark == shown && modes.offers(is_dark) {
            apply_colors(&mut theme, v, variant, &mut out);
        } else {
            let mut other = built_in(DEFAULT, is_dark).unwrap();
            apply_colors(&mut other, v, variant, &mut out);
        }
    }
    base_problems.extend(out.list);
    (theme, modes, base_problems)
}

/// A new theme file over shipped theme `base`: every value the base has,
/// commented out, so the file starts as the base and each uncommented line
/// changes it.
pub fn template(name: &str, base: &str) -> String {
    let base = if SHIPPED.contains(&base) { base } else { DEFAULT };
    let (dark, modes) = shipped(base, true).unwrap();
    let light = shipped(base, false).unwrap().0;
    let modes_list: Vec<String> = modes.names().iter().map(|m| format!("\"{m}\"")).collect();
    let mut text = format!(
        "// A Yaat theme. Select it with \"appearance\": {{ \"theme\": \"{name}\" }} in your settings,\n\
         // or View › Next Theme. Below is every value of \"{base}\", commented out:\n\
         // uncomment what you change. Saved changes apply at once.\n\
         // Colours: #rgb, #rrggbb, #rrggbbaa or oklch(L C H) / oklch(L C H / A), L and A\n\
         // 0-1 or a percentage, H in degrees. \"style\" applies to dark and light: shadows\n\
         // are \"none\", \"soft\" or a hard offset {{ \"x\": 4, \"y\": 4 }}; fonts are family names\n\
         // (bundled: Space Grotesk, Chakra Petch, Righteous, Nunito Sans).\n\
         // \"modes\": the variants the theme has, [\"dark\"] or [\"light\"] for one; in the mode\n\
         // it lacks it shows the one it has. Left out, the theme has its base's.\n\
         {{\n  \"extends\": \"{base}\",\n  // \"modes\": [{}],\n  \"style\": {{\n",
        modes_list.join(", ")
    );
    text += &commented_values(dark, light, modes);
    text += "}\n";
    text
}

#[cfg(test)]
mod tests;
