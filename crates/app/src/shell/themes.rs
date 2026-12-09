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
//! Righteous and Nunito Sans). The old `"depth": true` / `false` still reads,
//! as both shadows soft / none, and is reported as deprecated. Colours are
//! `#rgb`, `#rrggbb`, `#rrggbbaa` or `oklch(L C H)` / `oklch(L C H / A)`;
//! `ansi` overrides the first colours of the 16. A bad file falls back to the
//! base (a bad value to the base's value) and says why, it never stops the app.

use std::{collections::BTreeSet, io, path::PathBuf, sync::Mutex};

use gpui::{Hsla, Rgba};
use yaat_core::settings::strip_jsonc;
use yaat_ui::{
    Theme,
    theme::{Shadow, Style},
};
use serde_json::{Map, Value};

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

/// The variants a theme has: both, or one shown in either mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modes {
    Both,
    Dark,
    Light,
}

impl Modes {
    /// The variant shown when `dark` is asked for: dark or not.
    pub fn shows(self, dark: bool) -> bool {
        match self {
            Self::Both => dark,
            Self::Dark => true,
            Self::Light => false,
        }
    }

    pub fn offers(self, dark: bool) -> bool {
        self.shows(dark) == dark
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            Self::Both => &["dark", "light"],
            Self::Dark => &["dark"],
            Self::Light => &["light"],
        }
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

/// `Style` is `Copy`, so its font names are `&'static str`: each distinct
/// name read from a theme file is leaked once and shared after that.
pub fn intern(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&known) = names.get(name) {
        return known;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(leaked);
    leaked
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

/// `["dark"]`, `["light"]` or both; `None` for anything else.
fn modes_of(v: &Value) -> Option<Modes> {
    let list = v.as_array().filter(|l| !l.is_empty())?;
    let (mut dark, mut light) = (false, false);
    for item in list {
        match item.as_str()? {
            "dark" => dark = true,
            "light" => light = true,
            _ => return None,
        }
    }
    Some(match (dark, light) {
        (true, true) => Modes::Both,
        (true, false) => Modes::Dark,
        _ => Modes::Light,
    })
}

struct Problems<'a> {
    name: &'a str,
    list: Vec<String>,
}

impl Problems<'_> {
    fn push(&mut self, at: &str, what: &str) {
        let at = if at.is_empty() { String::new() } else { format!("{at}: ") };
        self.list.push(format!("theme \"{}\": {at}{what}", self.name));
    }
}

type Slot<T, U> = fn(&mut T) -> &mut U;

const NUMBERS: &[(&str, Slot<Style, f32>)] = &[
    ("panel_gap", |s| &mut s.panel_gap),
    ("panel_radius", |s| &mut s.panel_radius),
    ("raised_radius", |s| &mut s.raised_radius),
    ("row_inset", |s| &mut s.row_inset),
    ("row_radius", |s| &mut s.row_radius),
    ("small_radius", |s| &mut s.small_radius),
    ("row_h", |s| &mut s.row_h),
    ("panel_border", |s| &mut s.panel_border),
    ("border_width", |s| &mut s.border_width),
];
const SWITCHES: &[(&str, Slot<Style, bool>)] = &[("translucent", |s| &mut s.translucent), ("label_caps", |s| &mut s.label_caps)];
const SHADOWS: &[(&str, Slot<Style, Shadow>)] =
    &[("panel_shadow", |s| &mut s.panel_shadow), ("raised_shadow", |s| &mut s.raised_shadow)];
const FONTS: &[(&str, Slot<Style, &'static str>)] = &[
    ("font_ui", |s| &mut s.font_ui),
    ("font_code", |s| &mut s.font_code),
    ("font_display", |s| &mut s.font_display),
    ("font_label", |s| &mut s.font_label),
];
/// The style key `panel_shadow` and `raised_shadow` replaced: still read.
const DEPRECATED_DEPTH: &str = "depth";

const COLORS: &[(&str, Slot<Theme, Hsla>)] = &[
    ("backdrop", |t| &mut t.backdrop),
    ("glass", |t| &mut t.glass),
    ("glass_raised", |t| &mut t.glass_raised),
    ("editor", |t| &mut t.editor),
    ("card", |t| &mut t.card),
    ("card_hover", |t| &mut t.card_hover),
    ("hairline", |t| &mut t.hairline),
    ("highlight", |t| &mut t.highlight),
    ("text", |t| &mut t.text),
    ("text_muted", |t| &mut t.text_muted),
    ("text_faint", |t| &mut t.text_faint),
    ("accent", |t| &mut t.accent),
    ("accent_fill", |t| &mut t.accent_fill),
    ("accent_fill_strong", |t| &mut t.accent_fill_strong),
    ("warning", |t| &mut t.warning),
    ("shadow", |t| &mut t.shadow),
];
const SYNTAX: &[(&str, Slot<Theme, Hsla>)] = &[
    ("keyword", |t| &mut t.syntax.keyword),
    ("function", |t| &mut t.syntax.function),
    ("type", |t| &mut t.syntax.r#type),
    ("string", |t| &mut t.syntax.string),
    ("constant", |t| &mut t.syntax.constant),
    ("comment", |t| &mut t.syntax.comment),
    ("macro", |t| &mut t.syntax.r#macro),
    ("attribute", |t| &mut t.syntax.attribute),
    ("property", |t| &mut t.syntax.property),
    ("punctuation", |t| &mut t.syntax.punctuation),
    ("escape", |t| &mut t.syntax.escape),
    ("module", |t| &mut t.syntax.module),
    ("builtin_variable", |t| &mut t.syntax.builtin_variable),
    ("parameter", |t| &mut t.syntax.parameter),
];
const ORIGINS: &[(&str, Slot<Theme, Hsla>)] =
    &[("user", |t| &mut t.origin.user), ("system", |t| &mut t.origin.system), ("agent", |t| &mut t.origin.agent)];

fn find<T, U>(table: &[(&str, Slot<T, U>)], key: &str) -> Option<Slot<T, U>> {
    table.iter().find(|(k, _)| *k == key).map(|(_, slot)| *slot)
}

fn object<'v>(v: &'v Value, at: &str, out: &mut Problems) -> Option<&'v Map<String, Value>> {
    let map = v.as_object();
    if map.is_none() {
        out.push(at, "must be an object (ignored)");
    }
    map
}

fn apply_style(style: &mut Style, v: &Value, out: &mut Problems) {
    let Some(map) = object(v, "style", out) else { return };
    // First, so the shadow keys it stood for win when a file has both.
    if let Some(v) = map.get(DEPRECATED_DEPTH) {
        let at = format!("style.{DEPRECATED_DEPTH}");
        match v.as_bool() {
            Some(depth) => {
                let shadow = if depth { Shadow::Soft } else { Shadow::None };
                (style.panel_shadow, style.raised_shadow) = (shadow, shadow);
                let was = if depth { "\"soft\"" } else { "\"none\"" };
                out.push(&at, &format!("deprecated: write \"panel_shadow\": {was}, \"raised_shadow\": {was}"));
            }
            None => out.push(&at, &format!("{v} is not true or false (ignored; deprecated, use panel_shadow and raised_shadow)")),
        }
    }
    for (key, v) in map.iter().filter(|(k, _)| *k != DEPRECATED_DEPTH) {
        let at = format!("style.{key}");
        if let Some(slot) = find(SHADOWS, key) {
            match shadow_of(v) {
                Some(shadow) => *slot(style) = shadow,
                None => out.push(&at, &format!("{v} is not \"none\", \"soft\" or {{ \"x\": n, \"y\": n }} (ignored)")),
            }
        } else if let Some(slot) = find(NUMBERS, key) {
            match v.as_f64() {
                Some(n) if n.is_finite() && n >= 0. => *slot(style) = n as f32,
                _ => out.push(&at, &format!("{v} is not a number ≥ 0 (ignored)")),
            }
        } else if let Some(slot) = find(SWITCHES, key) {
            match v.as_bool() {
                Some(b) => *slot(style) = b,
                None => out.push(&at, &format!("{v} is not true or false (ignored)")),
            }
        } else if let Some(slot) = find(FONTS, key) {
            match v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                Some(font) => *slot(style) = intern(font),
                None => out.push(&at, &format!("{v} is not a font name (ignored)")),
            }
        } else {
            out.push(&at, "unknown key (ignored)");
        }
    }
}

/// `"none"`, `"soft"` or `{ "x": n, "y": n }` (a hard offset, either sign).
fn shadow_of(v: &Value) -> Option<Shadow> {
    match v {
        Value::String(s) => match s.as_str() {
            "none" => Some(Shadow::None),
            "soft" => Some(Shadow::Soft),
            _ => None,
        },
        Value::Object(map) => {
            if map.keys().any(|k| k != "x" && k != "y") {
                return None;
            }
            let n = |k: &str| map.get(k).and_then(Value::as_f64).filter(|n| n.is_finite()).map(|n| n as f32);
            Some(Shadow::Hard { x: n("x")?, y: n("y")? })
        }
        _ => None,
    }
}

/// A shadow as a theme file writes it.
fn shadow_value(shadow: Shadow) -> Value {
    match shadow {
        Shadow::None => Value::from("none"),
        Shadow::Soft => Value::from("soft"),
        Shadow::Hard { x, y } => serde_json::json!({ "x": x as f64, "y": y as f64 }),
    }
}

fn apply_colors(theme: &mut Theme, v: &Value, variant: &str, out: &mut Problems) {
    let Some(map) = object(v, variant, out) else { return };
    let set = |slot: Slot<Theme, Hsla>, theme: &mut Theme, v: &Value, at: &str, out: &mut Problems| match color_of(v) {
        Ok(c) => *slot(theme) = c,
        Err(e) => out.push(at, &format!("{e} (ignored)")),
    };
    for (key, v) in map {
        let at = format!("{variant}.{key}");
        if let Some(slot) = find(COLORS, key) {
            set(slot, theme, v, &at, out);
            continue;
        }
        match key.as_str() {
            "syntax" | "origin" => {
                let table = if key == "syntax" { SYNTAX } else { ORIGINS };
                let Some(inner) = object(v, &at, out) else { continue };
                for (k, v) in inner {
                    let at = format!("{at}.{k}");
                    match find(table, k) {
                        Some(slot) => set(slot, theme, v, &at, out),
                        None => out.push(&at, "unknown key (ignored)"),
                    }
                }
            }
            "ansi" => match v.as_array() {
                Some(list) if list.len() <= 16 => {
                    for (i, v) in list.iter().enumerate() {
                        match color_of(v) {
                            Ok(c) => theme.ansi[i] = c,
                            Err(e) => out.push(&format!("{at}[{i}]"), &format!("{e} (ignored)")),
                        }
                    }
                }
                _ => out.push(&at, "must be a list of at most 16 colours (ignored)"),
            },
            _ => out.push(&at, "unknown key (ignored)"),
        }
    }
}

fn color_of(v: &Value) -> Result<Hsla, String> {
    match v.as_str() {
        Some(s) => parse_color(s),
        None => Err(format!("{v} is not a colour string")),
    }
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `oklch(L C H)` or `oklch(L C H / A)`.
pub fn parse_color(s: &str) -> Result<Hsla, String> {
    let bad = || format!("\"{s}\" is not a colour (#rgb, #rrggbb, #rrggbbaa or oklch(L C H / A))");
    let trimmed = s.trim();
    if trimmed.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("oklch(")) {
        return parse_oklch(&trimmed[6..]).ok_or_else(bad);
    }
    let hex = trimmed.strip_prefix('#').ok_or_else(bad)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let full = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>() + "ff",
        6 => format!("{hex}ff"),
        8 => hex.to_string(),
        _ => return Err(bad()),
    };
    let n = u32::from_str_radix(&full, 16).map_err(|_| bad())?;
    let channel = |shift: u32| ((n >> shift) & 0xff) as f32 / 255.;
    Ok(Hsla::from(Rgba { r: channel(24), g: channel(16), b: channel(8), a: channel(0) }))
}

/// What follows `oklch(`: `L C H)` or `L C H / A)`, as CSS Color 4 writes
/// it. L is 0–1 or a percentage, C a number (or a percentage of 0.4), H in
/// degrees (`deg` allowed), A 0–1 or a percentage.
fn parse_oklch(rest: &str) -> Option<Hsla> {
    let inner = rest.strip_suffix(')')?;
    let (lch, alpha) = match inner.split_once('/') {
        Some((lch, a)) => (lch, Some(a.trim())),
        None => (inner, None),
    };
    let number = |s: &str| s.parse::<f64>().ok().filter(|n| n.is_finite());
    // A plain number, or a percentage of `full`.
    let amount = |s: &str, full: f64| match s.strip_suffix('%') {
        Some(p) => number(p).map(|p| p / 100. * full),
        None => number(s),
    };
    let parts: Vec<&str> = lch.split_whitespace().collect();
    let [l, c, h] = parts[..] else { return None };
    let l = amount(l, 1.)?.clamp(0., 1.);
    let c = amount(c, 0.4)?.max(0.);
    let h = number(h.strip_suffix("deg").unwrap_or(h))?;
    let a = match alpha {
        Some(a) => amount(a, 1.)?.clamp(0., 1.),
        None => 1.,
    };
    let [r, g, b] = oklch_to_srgb(l, c, h);
    Some(Hsla::from(Rgba { r: r as f32, g: g as f32, b: b as f32, a: a as f32 }))
}

/// OKLCh to gamma-encoded sRGB, 0–1 (Björn Ottosson's OKLab matrices). A
/// colour outside sRGB keeps its lightness and hue and loses chroma until
/// it fits (CSS Color 4's gamut mapping, by bisection), then rounding is clipped.
fn oklch_to_srgb(l: f64, c: f64, h: f64) -> [f64; 3] {
    let linear = |c: f64| {
        let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
        let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
        let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
        let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
        [
            4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
            -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
            -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701_0 * s_,
        ]
    };
    // A hair outside counts as inside: the clip below absorbs it.
    let fits = |rgb: [f64; 3]| rgb.iter().all(|x| (-1e-3..=1. + 1e-3).contains(x));
    let mut rgb = linear(c);
    if !fits(rgb) {
        let (mut lo, mut hi) = (0., c);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.;
            if fits(linear(mid)) { lo = mid } else { hi = mid }
        }
        rgb = linear(lo);
    }
    rgb.map(|x| {
        let x = x.clamp(0., 1.);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }
    })
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn format_color(c: Hsla) -> String {
    let c = c.to_rgb();
    let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u8;
    let (r, g, b, a) = (byte(c.r), byte(c.g), byte(c.b), byte(c.a));
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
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
    let mut style = dark.style;
    let line = |key: &str, value: String| format!("    // {}: {value},\n", Value::from(key));
    for (key, slot) in SWITCHES {
        text += &line(key, slot(&mut style).to_string());
    }
    for (key, slot) in NUMBERS {
        text += &line(key, Value::from(*slot(&mut style) as f64).to_string());
    }
    for (key, slot) in SHADOWS {
        text += &line(key, shadow_value(*slot(&mut style)).to_string());
    }
    for (key, slot) in FONTS {
        text += &line(key, Value::from(*slot(&mut style)).to_string());
    }
    text += "  },\n";
    for (variant, mut theme) in [("dark", dark), ("light", light)] {
        if !modes.offers(variant == "dark") {
            continue;
        }
        text += &format!("  \"{variant}\": {{\n");
        for (key, slot) in COLORS {
            text += &line(key, Value::from(format_color(*slot(&mut theme))).to_string());
        }
        for (group, table) in [("syntax", SYNTAX), ("origin", ORIGINS)] {
            text += &format!("    // \"{group}\": {{\n");
            for (key, slot) in table {
                text += &format!("    //   \"{key}\": \"{}\",\n", format_color(*slot(&mut theme)));
            }
            text += "    // },\n";
        }
        let ansi: Vec<String> = theme.ansi.iter().map(|c| format!("\"{}\"", format_color(*c))).collect();
        text += &format!("    // \"ansi\": [{}],\n  }},\n", ansi.join(", "));
    }
    text += "}\n";
    text
}

#[cfg(test)]
mod tests;
