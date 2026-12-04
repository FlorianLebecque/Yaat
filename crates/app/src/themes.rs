//! Themes by name: the built-ins (`glass`, `solid`) and user theme files in
//! `~/.config/scroll/themes/<name>.json`, JSON with comments like settings:
//!
//! ```jsonc
//! {
//!   "extends": "solid",                 // the built-in under it: "glass" or "solid"
//!   "style": { "panel_radius": 6, "depth": false, "font_ui": "IBM Plex Sans" },
//!   "dark":  { "accent": "#7aa2f7", "syntax": { "keyword": "#bb9af7" }, "ansi": ["#15161e"] },
//!   "light": { "accent": "#2e7de9" },
//! }
//! ```
//!
//! Every key is optional and overrides the base. `style` is shared by both
//! variants; colours are `#rgb`, `#rrggbb` or `#rrggbbaa`; `ansi` overrides
//! the first colours of the 16. A bad file falls back to the base (a bad
//! value to the base's value) and says why, it never stops the app.

use std::{collections::BTreeSet, path::PathBuf, sync::Mutex};

use gpui::{Hsla, Rgba};
use scroll_core::settings::strip_jsonc;
use scroll_ui::{Theme, theme::Style};
use serde_json::{Map, Value};

use crate::settings;

/// The themes every install has, in the order `next_theme` offers them.
pub const BUILT_IN: [&str; 2] = ["glass", "solid"];
/// The theme when the settings name none, and the base a file falls back to.
pub const DEFAULT: &str = "solid";

/// `~/.config/scroll/themes`, beside the user settings file.
pub fn dir() -> Option<PathBuf> {
    Some(settings::user_path()?.parent()?.join("themes"))
}

/// A user theme's file; `None` for names that are not plain file names.
pub fn path(name: &str) -> Option<PathBuf> {
    let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\']);
    plain.then(|| dir().map(|d| d.join(format!("{name}.json")))).flatten()
}

/// The built-ins, then the user's theme files by name.
pub fn available() -> Vec<String> {
    let mut user: Vec<String> = dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let path = e.ok()?.path();
            (path.extension()? == "json").then(|| path.file_stem()?.to_str().map(str::to_string)).flatten()
        })
        .filter(|n| path(n).is_some() && !BUILT_IN.contains(&n.as_str()))
        .collect();
    user.sort();
    BUILT_IN.iter().map(|s| s.to_string()).chain(user).collect()
}

pub fn built_in(name: &str, dark: bool) -> Option<Theme> {
    match name {
        "glass" => Some(Theme::glass(dark)),
        "solid" => Some(Theme::solid(dark)),
        _ => None,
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

/// A theme as loaded: what to show, what was wrong with its file, and the
/// file's text (so a reload can tell whether it changed).
pub struct Loaded {
    pub theme: Theme,
    pub problems: Vec<String>,
    pub text: Option<String>,
}

/// The theme `name` in dark or light: a built-in, or a user file over its base.
pub fn load(name: &str, dark: bool) -> Loaded {
    let fallback = || built_in(DEFAULT, dark).expect("the default is built in");
    if let Some(theme) = built_in(name, dark) {
        return Loaded { theme, problems: Vec::new(), text: None };
    }
    let Some(path) = path(name) else {
        let problem = format!("theme \"{name}\": not a theme name; showing {DEFAULT}");
        return Loaded { theme: fallback(), problems: vec![problem], text: None };
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (theme, problems) = from_text(name, &text, dark);
            Loaded { theme, problems, text: Some(text) }
        }
        Err(e) => {
            let problem = format!("theme \"{name}\": cannot read {}: {e}; showing {DEFAULT}", path.display());
            Loaded { theme: fallback(), problems: vec![problem], text: None }
        }
    }
}

/// The base a theme file names in `extends`, if it reads.
pub fn base_of(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(&strip_jsonc(text)).ok()?;
    value.get("extends")?.as_str().filter(|b| BUILT_IN.contains(b)).map(str::to_string)
}

/// A theme file's text over its base, in dark or light, with what was wrong.
pub fn from_text(name: &str, text: &str, dark: bool) -> (Theme, Vec<String>) {
    let mut out = Problems { name, list: Vec::new() };
    let map = match serde_json::from_str::<Value>(&strip_jsonc(text)) {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            out.push("", &format!("the file must hold one {{ … }} object; showing {DEFAULT}"));
            return (built_in(DEFAULT, dark).unwrap(), out.list);
        }
        Err(e) => {
            out.push("", &format!("{e}; showing {DEFAULT}"));
            return (built_in(DEFAULT, dark).unwrap(), out.list);
        }
    };
    let base = match map.get("extends") {
        None => DEFAULT,
        Some(Value::String(s)) if BUILT_IN.contains(&s.as_str()) => BUILT_IN.iter().find(|b| *b == s).unwrap(),
        Some(other) => {
            out.push("extends", &format!("{other} is not \"glass\" or \"solid\"; using {DEFAULT}"));
            DEFAULT
        }
    };
    for key in map.keys().filter(|k| !["extends", "style", "dark", "light"].contains(&k.as_str())) {
        out.push(key, "unknown key (ignored)");
    }
    let style = |theme: &mut Theme, out: &mut Problems| {
        if let Some(v) = map.get("style") {
            apply_style(&mut theme.style, v, out);
        }
    };
    let mut theme = built_in(base, dark).unwrap();
    style(&mut theme, &mut out);
    // Both variants are read, so a mistake in the other shows now too.
    for (variant, is_this) in [("dark", dark), ("light", !dark)] {
        let Some(v) = map.get(variant) else { continue };
        if is_this {
            apply_colors(&mut theme, v, variant, &mut out);
        } else {
            let mut other = built_in(base, !dark).unwrap();
            apply_colors(&mut other, v, variant, &mut out);
        }
    }
    (theme, out.list)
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
];
const SWITCHES: &[(&str, Slot<Style, bool>)] = &[("translucent", |s| &mut s.translucent), ("depth", |s| &mut s.depth)];
const FONTS: &[(&str, Slot<Style, &'static str>)] = &[("font_ui", |s| &mut s.font_ui), ("font_code", |s| &mut s.font_code)];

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
    for (key, v) in map {
        let at = format!("style.{key}");
        if let Some(slot) = find(NUMBERS, key) {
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

/// `#rgb`, `#rrggbb` or `#rrggbbaa`.
pub fn parse_color(s: &str) -> Result<Hsla, String> {
    let bad = || format!("\"{s}\" is not a colour (#rgb, #rrggbb or #rrggbbaa)");
    let hex = s.trim().strip_prefix('#').ok_or_else(bad)?;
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

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn format_color(c: Hsla) -> String {
    let c = c.to_rgb();
    let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u8;
    let (r, g, b, a) = (byte(c.r), byte(c.g), byte(c.b), byte(c.a));
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

/// A new theme file over built-in `base`: every value the base has, commented
/// out, so the file starts as the base and each uncommented line changes it.
pub fn template(name: &str, base: &str) -> String {
    let base = if BUILT_IN.contains(&base) { base } else { DEFAULT };
    let (dark, light) = (built_in(base, true).unwrap(), built_in(base, false).unwrap());
    let mut text = format!(
        "// A Scroll theme. Select it with \"appearance\": {{ \"theme\": \"{name}\" }} in your settings,\n\
         // or View › Next Theme. Below is every value of \"{base}\", commented out:\n\
         // uncomment what you change. Saved changes apply at once.\n\
         // Colours: #rgb, #rrggbb or #rrggbbaa. \"style\" applies to dark and light.\n\
         {{\n  \"extends\": \"{base}\",\n  \"style\": {{\n"
    );
    let mut style = dark.style;
    let line = |key: &str, value: String| format!("    // {}: {value},\n", Value::from(key));
    for (key, slot) in SWITCHES {
        text += &line(key, slot(&mut style).to_string());
    }
    for (key, slot) in NUMBERS {
        text += &line(key, Value::from(*slot(&mut style) as f64).to_string());
    }
    for (key, slot) in FONTS {
        text += &line(key, Value::from(*slot(&mut style)).to_string());
    }
    text += "  },\n";
    for (variant, mut theme) in [("dark", dark), ("light", light)] {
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
mod tests {
    use super::*;

    fn close(a: Hsla, b: Hsla) -> bool {
        let (a, b) = (a.to_rgb(), b.to_rgb());
        [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a].iter().all(|d| d.abs() < 1. / 255.)
    }

    #[test]
    fn colours_parse_in_three_forms() {
        let red = parse_color("#ff0000").unwrap();
        assert!(close(red, parse_color("#f00").unwrap()));
        assert!(close(red, parse_color("#ff0000ff").unwrap()));
        let half = parse_color("#00000080").unwrap().to_rgb();
        assert!((half.a - 128. / 255.).abs() < 1e-4);
        for bad in ["ff0000", "#ff00", "#gg0000", "#ff00000", "", "#"] {
            assert!(parse_color(bad).is_err(), "{bad}");
        }
        assert_eq!(format_color(parse_color("#7aa2f7").unwrap()), "#7aa2f7");
        assert_eq!(format_color(parse_color("#7aa2f780").unwrap()), "#7aa2f780");
    }

    #[test]
    fn a_file_overrides_only_what_it_names() {
        let text = r##"{
            // A comment, and a trailing comma.
            "extends": "glass",
            "style": { "panel_radius": 6, "depth": false, "font_ui": "IBM Plex Sans", },
            "dark": { "accent": "#7aa2f7", "syntax": { "keyword": "#bb9af7" }, "ansi": ["#15161e"] },
            "light": { "accent": "#2e7de9" },
        }"##;
        let (dark, problems) = from_text("night", text, true);
        assert!(problems.is_empty(), "{problems:?}");
        let glass = Theme::glass(true);
        assert_eq!(dark.style.panel_radius, 6.);
        assert!(!dark.style.depth && dark.style.translucent, "unnamed style keys stay glass's");
        assert_eq!(dark.style.font_ui, "IBM Plex Sans");
        assert_eq!(dark.style.font_code, glass.style.font_code);
        assert!(close(dark.accent, parse_color("#7aa2f7").unwrap()));
        assert!(close(dark.syntax.keyword, parse_color("#bb9af7").unwrap()));
        assert!(close(dark.syntax.string, glass.syntax.string));
        assert!(close(dark.ansi[0], parse_color("#15161e").unwrap()));
        assert!(close(dark.ansi[1], glass.ansi[1]));
        assert!(close(dark.editor, glass.editor));
        assert!(dark.is_dark);
        let (light, _) = from_text("night", text, false);
        assert!(close(light.accent, parse_color("#2e7de9").unwrap()) && !light.is_dark);
        assert_eq!(light.style.panel_radius, 6., "style is shared");
        // No extends: solid.
        let (plain, _) = from_text("plain", "{}", true);
        assert_eq!(plain.style, Style::solid());
    }

    #[test]
    fn bad_values_fall_back_and_say_why() {
        let text = r##"{
            "extends": "neon",
            "style": { "row_h": "tall", "glow": 1 },
            "dark": { "accent": "#nope", "syntax": 3, "ansi": [1] },
            "light": { "text": "#zzz" },
            "colours": {}
        }"##;
        let (theme, problems) = from_text("broken", text, true);
        let all = problems.join("\n");
        for part in ["extends", "style.row_h", "style.glow", "dark.accent", "dark.syntax", "dark.ansi[0]", "light.text", "colours"] {
            assert!(all.contains(part), "{part} in {all}");
        }
        assert!(all.lines().all(|l| l.starts_with("theme \"broken\": ")), "{all}");
        let solid = Theme::solid(true);
        assert_eq!(theme.style, solid.style);
        assert!(close(theme.accent, solid.accent));
        // Not JSON at all.
        let (theme, problems) = from_text("broken", "{ \"dark\": ", true);
        assert_eq!(problems.len(), 1);
        assert_eq!(theme.style, solid.style);
    }

    #[test]
    fn interning_shares_one_copy_per_name() {
        let a = intern(&String::from("Some Font"));
        let b = intern(&String::from("Some Font"));
        assert!(std::ptr::eq(a, b));
        assert!(!std::ptr::eq(a, intern("Other Font")));
    }

    #[test]
    fn the_template_uncommented_is_its_base() {
        let text = template("mine", "glass");
        assert!(from_text("mine", &text, true).1.is_empty());
        // Every value line uncommented, the file reads back as glass.
        let open: String = text
            .lines()
            .map(|l| match l.trim_start().strip_prefix("// ") {
                Some(rest) if !l.starts_with("//") => format!("{rest}\n"),
                _ => format!("{l}\n"),
            })
            .collect();
        for dark in [true, false] {
            let (theme, problems) = from_text("mine", &open, dark);
            assert!(problems.is_empty(), "{problems:?}\n{open}");
            let glass = Theme::glass(dark);
            assert_eq!(theme.style, glass.style);
            assert!(close(theme.backdrop, glass.backdrop) && close(theme.syntax.parameter, glass.syntax.parameter));
            assert!(close(theme.ansi[15], glass.ansi[15]) && close(theme.origin.agent, glass.origin.agent));
        }
    }

    #[test]
    fn names_that_are_not_files_are_refused() {
        assert!(path("../evil").is_none() && path(".hidden").is_none() && path("").is_none());
    }
}
