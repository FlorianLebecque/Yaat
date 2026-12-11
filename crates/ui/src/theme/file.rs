//! A theme file's values on a `Theme`: the keys of its `"style"` and of its
//! `"dark"` and `"light"` variants, its `"modes"`, and the problems found,
//! each bad value keeping what was there. Reading the file, its comments and
//! the theme it `extends` is the app's.

use std::{collections::BTreeSet, sync::Mutex};

use gpui::Hsla;
use serde_json::{Map, Value};

use super::{Corners, Shadow, Style, Texture, Theme, color::{format_color, parse_color}, derive::{self, Palette}};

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

    pub fn names(self) -> &'static [&'static str] {
        match self {
            Self::Both => &["dark", "light"],
            Self::Dark => &["dark"],
            Self::Light => &["light"],
        }
    }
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

/// `["dark"]`, `["light"]` or both; `None` for anything else.
pub fn modes_of(v: &Value) -> Option<Modes> {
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

/// What was wrong in a theme file, each line naming the theme and the key.
pub struct Problems<'a> {
    pub name: &'a str,
    pub list: Vec<String>,
}

impl Problems<'_> {
    pub fn push(&mut self, at: &str, what: &str) {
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
/// Letter spacing in em, either sign.
const TRACKING: &[(&str, Slot<Style, f32>)] =
    &[("label_tracking", |s| &mut s.label_tracking), ("display_tracking", |s| &mut s.display_tracking)];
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
    ("error", |t| &mut t.error),
    ("success", |t| &mut t.success),
    ("info", |t| &mut t.info),
    ("shadow", |t| &mut t.shadow),
    ("texture", |t| &mut t.texture),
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

/// A file's `"style"` object onto `style`, key by key; a bad value keeps
/// what was there and is reported.
pub fn apply_style(style: &mut Style, v: &Value, out: &mut Problems) {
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
        if key == "texture" {
            match v.as_str().and_then(Texture::from_name) {
                Some(texture) => style.texture = texture,
                None => out.push(&at, &format!("{v} is not \"none\", \"scanlines\", \"grid\" or \"confetti\" (ignored)")),
            }
        } else if key == "corners" {
            match v.as_str() {
                Some("round") => style.corners = Corners::Round,
                Some("bevel") => style.corners = Corners::Bevel,
                _ => out.push(&at, &format!("{v} is not \"round\" or \"bevel\" (ignored)")),
            }
        } else if let Some(slot) = find(SHADOWS, key) {
            match shadow_of(v) {
                Some(shadow) => *slot(style) = shadow,
                None => out.push(&at, &format!("{v} is not \"none\", \"soft\" or {{ \"x\": n, \"y\": n }} (ignored)")),
            }
        } else if let Some(slot) = find(NUMBERS, key) {
            match v.as_f64() {
                Some(n) if n.is_finite() && n >= 0. => *slot(style) = n as f32,
                _ => out.push(&at, &format!("{v} is not a number ≥ 0 (ignored)")),
            }
        } else if let Some(slot) = find(TRACKING, key) {
            match v.as_f64() {
                Some(n) if n.is_finite() && n.abs() <= 1. => *slot(style) = n as f32,
                _ => out.push(&at, &format!("{v} is not a letter spacing in em, -1 to 1 (ignored)")),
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

/// A file's `"dark"` or `"light"` object (`variant`) onto `theme`: colours,
/// `syntax`, `origin` and `ansi`; a bad value keeps what was there and is reported.
pub fn apply_colors(theme: &mut Theme, v: &Value, variant: &str, out: &mut Problems) {
    let Some(map) = object(v, variant, out) else { return };
    let set = |slot: Slot<Theme, Hsla>, theme: &mut Theme, v: &Value, at: &str, out: &mut Problems| match color_of(v) {
        Ok(c) => *slot(theme) = c,
        Err(e) => out.push(at, &format!("{e} (ignored)")),
    };
    // The short form first: every colour from a few, then the keys beside it.
    if let Some(v) = map.get("palette") {
        apply_palette(theme, v, variant, out);
    }
    for (key, v) in map.iter().filter(|(k, _)| *k != "palette") {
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
            "confetti" => match v.as_array() {
                Some(list) if list.len() <= 4 => {
                    for (i, v) in list.iter().enumerate() {
                        match color_of(v) {
                            Ok(c) => theme.confetti[i] = c,
                            Err(e) => out.push(&format!("{at}[{i}]"), &format!("{e} (ignored)")),
                        }
                    }
                }
                _ => out.push(&at, "must be a list of at most 4 colours (ignored)"),
            },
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
    // A port's terminal colours are its red, green and blue: a status
    // colour the variant does not name follows the ANSI colour it gives.
    if let Some(list) = map.get("ansi").and_then(Value::as_array).filter(|l| l.len() <= 16) {
        for (key, slot, i) in STATUS_FROM_ANSI {
            if !map.contains_key(*key) && let Some(Ok(c)) = list.get(*i).map(color_of) {
                *slot(theme) = c;
            }
        }
    }
}

/// A variant's `"palette"`: `background`, `foreground` and `accent`, and
/// optionally `second`, from which every colour is derived for the variant
/// (`derive`). Missing or bad base colours leave the theme as it was.
fn apply_palette(theme: &mut Theme, v: &Value, variant: &str, out: &mut Problems) {
    let at = format!("{variant}.palette");
    let Some(map) = object(v, &at, out) else { return };
    let mut get = |key: &str, needed: bool| match map.get(key) {
        Some(v) => match color_of(v) {
            Ok(c) => Some(Some(c)),
            Err(e) => {
                out.push(&format!("{at}.{key}"), &format!("{e} (palette ignored)"));
                None
            }
        },
        None if needed => {
            out.push(&at, &format!("needs \"{key}\" (palette ignored)"));
            None
        }
        None => Some(None),
    };
    let (Some(Some(background)), Some(Some(foreground)), Some(Some(accent)), Some(second)) =
        (get("background", true), get("foreground", true), get("accent", true), get("second", false))
    else {
        return;
    };
    for key in map.keys().filter(|k| !PALETTE_KEYS.contains(&k.as_str())) {
        out.push(&format!("{at}.{key}"), "unknown key (ignored)");
    }
    derive::apply(theme, &Palette { background, foreground, accent, second }, variant == "dark");
}

const PALETTE_KEYS: [&str; 4] = ["background", "foreground", "accent", "second"];

/// The status colours a variant's `ansi` stands in for when it leaves them
/// out: red, green, blue.
const STATUS_FROM_ANSI: &[(&str, Slot<Theme, Hsla>, usize)] =
    &[("error", |t| &mut t.error, 1), ("success", |t| &mut t.success, 2), ("info", |t| &mut t.info, 4)];

fn color_of(v: &Value) -> Result<Hsla, String> {
    match v.as_str() {
        Some(s) => parse_color(s),
        None => Err(format!("{v} is not a colour string")),
    }
}

/// A template's body after `"style": {`: every style value, then each
/// variant's colours, all commented out, so the file starts as `dark` and
/// `light` and each uncommented line changes them.
pub fn commented_values(dark: Theme, light: Theme, modes: Modes) -> String {
    let mut text = String::new();
    let mut style = dark.style;
    let line = |key: &str, value: String| format!("    // {}: {value},\n", Value::from(key));
    for (key, slot) in SWITCHES {
        text += &line(key, slot(&mut style).to_string());
    }
    for (key, slot) in NUMBERS {
        text += &line(key, Value::from(*slot(&mut style) as f64).to_string());
    }
    for (key, slot) in TRACKING {
        text += &line(key, Value::from(*slot(&mut style) as f64).to_string());
    }
    for (key, slot) in SHADOWS {
        text += &line(key, shadow_value(*slot(&mut style)).to_string());
    }
    text += &line("corners", Value::from(if style.corners == Corners::Bevel { "bevel" } else { "round" }).to_string());
    text += &line("texture", Value::from(style.texture.name()).to_string());
    for (key, slot) in FONTS {
        text += &line(key, Value::from(*slot(&mut style)).to_string());
    }
    text += "  },\n";
    for (variant, mut theme) in [("dark", dark), ("light", light)] {
        if !modes.offers(variant == "dark") {
            continue;
        }
        text += &format!("  \"{variant}\": {{\n");
        text += "// The short form: a palette of a few colours derives every colour below\n";
        text += "// (\"second\", optional: a second hue); the keys beside it still win.\n";
        text += &format!(
            "    // \"palette\": {{ \"background\": \"{}\", \"foreground\": \"{}\", \"accent\": \"{}\" }},\n",
            format_color(theme.backdrop),
            format_color(theme.text),
            format_color(theme.accent)
        );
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
        let confetti: Vec<String> = theme.confetti.iter().map(|c| format!("\"{}\"", format_color(*c))).collect();
        text += &format!("    // \"confetti\": [{}],\n", confetti.join(", "));
        let ansi: Vec<String> = theme.ansi.iter().map(|c| format!("\"{}\"", format_color(*c))).collect();
        text += &format!("    // \"ansi\": [{}],\n  }},\n", ansi.join(", "));
    }
    text
}

#[cfg(test)]
mod tests;
