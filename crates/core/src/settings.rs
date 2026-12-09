//! Settings: each module registers a typed struct with defaults under a
//! namespace; values come from layered JSON-with-comments files
//! (Stele: project/yaat/architecture/registries-commands-menus-settings).
//!
//! Layers, last wins: registered defaults < user file < project file <
//! `"[language]"` sections (user's, then project's):
//!
//! ```jsonc
//! {
//!   // Applies everywhere.
//!   "editor": { "font_size": 14 },
//!   "[rust]": { "editor": { "font_size": 13 } },
//! }
//! ```
//!
//! A layer that fails to parse keeps the last good version of that file. A
//! value of the wrong type is skipped (that layer's namespace falls back to
//! the layers under it) and reported by [`SettingsStore::problems`].

pub mod when;

use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

/// A module's settings. Every field needs a default, so a file only names
/// what it changes.
pub trait Settings: Serialize + DeserializeOwned + Default + 'static {
    const NAMESPACE: &'static str;
    /// What the settings tab shows, in order. A field left out is still
    /// read from the files, it just has no control.
    const FIELDS: &'static [Field] = &[];
}

/// One setting as the settings tab shows it.
#[derive(Debug)]
pub struct Field {
    pub key: &'static str,
    pub title: &'static str,
    pub help: &'static str,
    pub kind: Kind,
}

/// The control a setting gets. A set value can be reset (removed from the
/// file), so the layers under it show through again.
#[derive(Debug)]
pub enum Kind {
    Toggle,
    /// One of these strings.
    Choice(&'static [&'static str]),
    /// A stepper; `from` is where it starts when unset.
    Number { min: f64, max: f64, step: f64, from: f64 },
    /// A string; empty means unset (`placeholder` says what that means).
    Text { placeholder: &'static str },
    /// A list of strings, edited as one comma-separated line.
    List,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    User,
    Project,
}

#[derive(Debug, Default)]
struct Layer {
    value: Map<String, Value>,
    error: Option<String>,
}

type Validator = fn(Value) -> Result<(), String>;

#[derive(Default)]
pub struct SettingsStore {
    defaults: BTreeMap<&'static str, Value>,
    fields: BTreeMap<&'static str, &'static [Field]>,
    validators: BTreeMap<&'static str, Validator>,
    layers: BTreeMap<Source, Layer>,
}

impl SettingsStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<T: Settings>(&mut self) {
        let defaults = serde_json::to_value(T::default()).expect("settings serialize");
        self.defaults.insert(T::NAMESPACE, defaults);
        self.fields.insert(T::NAMESPACE, T::FIELDS);
        self.validators
            .insert(T::NAMESPACE, |v| serde_json::from_value::<T>(v).map(|_| ()).map_err(|e| e.to_string()));
    }

    /// Replaces a layer with a file's text. On a parse error the layer keeps
    /// its last good value and the error is kept for [`Self::problems`].
    pub fn set_layer(&mut self, source: Source, text: &str) -> Result<(), String> {
        let layer = self.layers.entry(source).or_default();
        if text.trim().is_empty() {
            *layer = Layer::default();
            return Ok(());
        }
        match serde_json::from_str::<Value>(&strip_jsonc(text)) {
            Ok(Value::Object(map)) => {
                *layer = Layer { value: map, error: None };
                Ok(())
            }
            Ok(_) => Err(layer.error.insert("the file must hold one { … } object".into()).clone()),
            Err(e) => Err(layer.error.insert(e.to_string()).clone()),
        }
    }

    /// Each registered namespace with its defaults, for writing a template.
    pub fn defaults(&self) -> impl Iterator<Item = (&'static str, &Value)> {
        self.defaults.iter().map(|(k, v)| (*k, v))
    }

    /// Each registered namespace with the fields its tab shows.
    pub fn fields(&self) -> impl Iterator<Item = (&'static str, &'static [Field])> {
        self.fields.iter().map(|(k, v)| (*k, *v))
    }

    /// Replaces the fields a registered namespace's tab shows, for controls
    /// whose options are only known at run time (the themes found on disk).
    pub fn set_fields(&mut self, ns: &'static str, fields: &'static [Field]) {
        if self.fields.contains_key(ns) {
            self.fields.insert(ns, fields);
        }
    }

    /// `ns.key` as a file sets it (plain section, not a language's).
    pub fn layer_value(&self, source: Source, ns: &str, key: &str) -> Option<&Value> {
        self.layers.get(&source)?.value.get(ns)?.get(key)
    }

    /// `ns.key` from the layers under `source` (the defaults, then the user
    /// file under the project's): what it is when `source` does not set it.
    pub fn value_under(&self, source: Source, ns: &str, key: &str) -> Value {
        let user = (source == Source::Project).then(|| self.layer_value(Source::User, ns, key)).flatten();
        user.or_else(|| self.defaults.get(ns)?.get(key)).cloned().unwrap_or(Value::Null)
    }

    pub fn clear_layer(&mut self, source: Source) {
        self.layers.remove(&source);
    }

    /// The settings for a module, in a language if given (its id, e.g. "rust").
    pub fn get<T: Settings>(&self, language: Option<&str>) -> T {
        let ns = T::NAMESPACE;
        let mut merged = self.defaults.get(ns).cloned().unwrap_or_else(|| {
            serde_json::to_value(T::default()).expect("settings serialize")
        });
        for patch in self.patches(ns, language) {
            let mut candidate = merged.clone();
            merge(&mut candidate, patch);
            // A layer with a bad value is skipped as a whole for this module.
            if serde_json::from_value::<T>(candidate.clone()).is_ok() {
                merged = candidate;
            }
        }
        serde_json::from_value(merged).unwrap_or_default()
    }

    /// The patches for a namespace, weakest first.
    fn patches<'a>(&'a self, ns: &'a str, language: Option<&'a str>) -> impl Iterator<Item = &'a Value> {
        let plain = self.layers.values().filter_map(move |l| l.value.get(ns));
        let lang = language.into_iter().flat_map(move |lang| {
            let key = format!("[{lang}]");
            self.layers.values().filter_map(move |l| l.value.get(&key)?.get(ns))
        });
        plain.chain(lang)
    }

    /// Everything wrong with the current files, for the user to see.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (source, layer) in &self.layers {
            let file = match source {
                Source::User => "user settings",
                Source::Project => "project settings",
            };
            if let Some(e) = &layer.error {
                out.push(format!("{file}: {e} (kept the last good version)"));
            }
            for (key, value) in &layer.value {
                if key.starts_with('[') && key.ends_with(']') {
                    match value.as_object() {
                        Some(sections) => {
                            for (ns, v) in sections {
                                self.check_section(&mut out, &format!("{file} {key}"), ns, v);
                            }
                        }
                        None => out.push(format!("{file}: {key} must be an object")),
                    }
                } else {
                    self.check_section(&mut out, file, key, value);
                }
            }
        }
        out
    }

    fn check_section(&self, out: &mut Vec<String>, file: &str, ns: &str, value: &Value) {
        let Some(defaults) = self.defaults.get(ns) else {
            out.push(format!("{file}: unknown section \"{ns}\""));
            return;
        };
        if let (Some(given), Some(known)) = (value.as_object(), defaults.as_object()) {
            for key in given.keys().filter(|k| !known.contains_key(*k)) {
                out.push(format!("{file}: unknown setting \"{ns}.{key}\""));
            }
        }
        let mut candidate = defaults.clone();
        merge(&mut candidate, value);
        if let Err(e) = (self.validators[ns])(candidate) {
            out.push(format!("{file}: \"{ns}\": {e} (ignored)"));
        }
    }
}

/// Deep-merges `patch` into `base`: objects merge key by key, anything else
/// replaces.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Turns JSON with comments (`//`, `/* */`) and trailing commas into JSON.
/// Strings are left as they are. Byte offsets shift, line numbers do not:
/// block comments keep their newlines, so parse errors point at the right line.
pub fn strip_jsonc(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                out.push_str(&src[start..i]);
            }
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    if b[i] == b'\n' {
                        out.push('\n');
                    }
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            _ => {
                let ch = src[i..].chars().next().unwrap();
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    drop_trailing_commas(&out)
}

/// Second pass, on comment-free text: a comma followed only by whitespace
/// up to `}` or `]` goes.
fn drop_trailing_commas(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut in_string = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_string {
            if c == b'\\' {
                out.push_str(&src[i..(i + 2).min(b.len())]);
                i += 2;
                continue;
            }
            in_string = c != b'"';
        } else if c == b'"' {
            in_string = true;
        } else if c == b',' {
            let next = b[i + 1..].iter().find(|c| !c.is_ascii_whitespace());
            if matches!(next, Some(b'}' | b']')) {
                i += 1;
                continue;
            }
        }
        let ch = src[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// A JSONC token: its kind and byte range in the source.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tok {
    Str(usize, usize),
    Punct(u8, usize),
    /// Numbers, `true`, `false`, `null`.
    Atom(usize, usize),
}

impl Tok {
    fn start(self) -> usize {
        match self {
            Tok::Str(s, _) | Tok::Atom(s, _) | Tok::Punct(_, s) => s,
        }
    }
    fn end(self) -> usize {
        match self {
            Tok::Str(_, e) | Tok::Atom(_, e) => e,
            Tok::Punct(_, s) => s + 1,
        }
    }
    fn is(self, c: char) -> bool {
        matches!(self, Tok::Punct(p, _) if p as char == c)
    }
}

/// Splits JSONC into tokens, skipping whitespace and comments.
fn tokens(src: &str) -> Vec<Tok> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                out.push(Tok::Str(start, i));
            }
            c @ (b'{' | b'}' | b'[' | b']' | b':' | b',') => {
                out.push(Tok::Punct(c, i));
                i += 1;
            }
            _ => {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !b"{}[]:,\"/".contains(&b[i]) {
                    i += 1;
                }
                out.push(Tok::Atom(start, i.max(start + 1)));
                i = i.max(start + 1);
            }
        }
    }
    out
}

/// One `"key": value` of an object: the key, and the value's first and last tokens.
struct Member {
    key: String,
    value: (usize, usize),
}

/// The members of the object opening at token `open`, and the token
/// closing it.
fn members(src: &str, toks: &[Tok], open: usize) -> Result<(Vec<Member>, usize), String> {
    let bad = || "the file is not valid JSON with comments".to_string();
    let mut out = Vec::new();
    let mut i = open + 1;
    loop {
        match toks.get(i) {
            Some(t) if t.is('}') => return Ok((out, i)),
            Some(t) if t.is(',') => i += 1,
            Some(&Tok::Str(s, e)) => {
                let key: String = serde_json::from_str(&src[s..e]).map_err(|_| bad())?;
                if !toks.get(i + 1).is_some_and(|t| t.is(':')) {
                    return Err(bad());
                }
                let first = i + 2;
                // A value is one token, or a bracketed run.
                let mut last = first;
                let mut depth = 0i32;
                loop {
                    let t = *toks.get(last).ok_or_else(bad)?;
                    if t.is('{') || t.is('[') {
                        depth += 1;
                    } else if t.is('}') || t.is(']') {
                        depth -= 1;
                    }
                    if depth <= 0 {
                        break;
                    }
                    last += 1;
                }
                out.push(Member { key, value: (first, last) });
                i = last + 1;
            }
            _ => return Err(bad()),
        }
    }
}

/// Sets `ns.key` to `value` in a settings file's text, leaving every other
/// character (comments, layout, other settings) as it was.
pub fn set_value(src: &str, ns: &str, key: &str, value: &Value) -> Result<String, String> {
    let quote = |s: &str| serde_json::to_string(s).expect("string serializes");
    let value = serde_json::to_string(value).map_err(|e| e.to_string())?;
    let pair = format!("{}: {value}", quote(key));
    let toks = tokens(src);
    let Some(first) = toks.first() else {
        // Empty, or only comments: add the object after them.
        let sep = if src.is_empty() || src.ends_with('\n') { "" } else { "\n" };
        return Ok(format!("{src}{sep}{{\n  {}: {{ {pair} }},\n}}\n", quote(ns)));
    };
    if !first.is('{') {
        return Err("the file must hold one { … } object".into());
    }
    let (top, _) = members(src, &toks, 0)?;
    let splice = |at: (usize, usize), with: &str| format!("{}{with}{}", &src[..at.0], &src[at.1..]);
    // The last occurrence is the one that counts.
    let Some(section) = top.iter().rev().find(|m| m.key == ns) else {
        let at = first.end();
        return Ok(splice((at, at), &format!("\n  {}: {{ {pair} }},", quote(ns))));
    };
    let (vs, ve) = section.value;
    if !toks[vs].is('{') {
        return Ok(splice((toks[vs].start(), toks[ve].end()), &format!("{{ {pair} }}")));
    }
    let (inner, close) = members(src, &toks, vs)?;
    if let Some(m) = inner.iter().rev().find(|m| m.key == key) {
        return Ok(splice((toks[m.value.0].start(), toks[m.value.1].end()), &value));
    }
    let open = toks[vs].end();
    if inner.is_empty() {
        return Ok(splice((open, toks[close].start()), &format!(" {pair} ")));
    }
    // Before the first member, on its own line if the object spans lines.
    let first_key = toks[inner[0].value.0 - 2].start();
    let line_start = src[..first_key].rfind('\n').map(|n| n + 1);
    match line_start {
        Some(ls) if ls > open => {
            let indent = &src[ls..first_key];
            Ok(splice((ls, ls), &format!("{indent}{pair},\n")))
        }
        _ => Ok(splice((open, open), &format!(" {pair},"))),
    }
}

/// Removes `ns.key` from a settings file's text, with its comma and, when it
/// had the line to itself, its line. Every other character stays. A file
/// without it comes back as it was.
pub fn remove_value(src: &str, ns: &str, key: &str) -> Result<String, String> {
    let toks = tokens(src);
    let Some(first) = toks.first() else { return Ok(src.to_string()) };
    if !first.is('{') {
        return Err("the file must hold one { … } object".into());
    }
    let (top, _) = members(src, &toks, 0)?;
    let Some(section) = top.iter().rev().find(|m| m.key == ns) else { return Ok(src.to_string()) };
    if !toks[section.value.0].is('{') {
        return Ok(src.to_string());
    }
    let (inner, _) = members(src, &toks, section.value.0)?;
    let Some(m) = inner.iter().rev().find(|m| m.key == key) else { return Ok(src.to_string()) };
    let mut start = toks[m.value.0 - 2].start();
    let mut end = toks[m.value.1].end();
    match toks.get(m.value.1 + 1) {
        Some(t) if t.is(',') => end = t.end(),
        // The last member: its comma is the one before it.
        _ if m.value.0 >= 3 && toks[m.value.0 - 3].is(',') => start = toks[m.value.0 - 3].start(),
        _ => {}
    }
    // Alone on its line: the line goes too.
    let line_start = src[..start].rfind('\n').map_or(0, |n| n + 1);
    let line_end = src[end..].find('\n').map_or(src.len(), |n| end + n + 1);
    if line_start > 0 && src[line_start..start].trim().is_empty() && src[end..line_end].trim().is_empty() {
        return Ok(format!("{}{}", &src[..line_start], &src[line_end..]));
    }
    Ok(format!("{}{}", src[..start].trim_end_matches(' '), &src[end..]))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    struct Editor {
        font_size: f32,
        font_family: String,
        wrap: bool,
    }

    impl Default for Editor {
        fn default() -> Self {
            Self { font_size: 14., font_family: "JetBrains Mono".into(), wrap: false }
        }
    }

    impl Settings for Editor {
        const NAMESPACE: &'static str = "editor";
    }

    fn store() -> SettingsStore {
        let mut s = SettingsStore::new();
        s.register::<Editor>();
        s
    }

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let src = r#"{
            // a comment with "quotes" and a , comma
            "a": "keeps // and /* inside strings",
            /* block
               comment */ "b": [1, 2,],
            "c": "escaped \" quote, still a string",
        }"#;
        let v: Value = serde_json::from_str(&strip_jsonc(src)).unwrap();
        assert_eq!(v["a"], "keeps // and /* inside strings");
        assert_eq!(v["b"], serde_json::json!([1, 2]));
        assert_eq!(v["c"], "escaped \" quote, still a string");
    }

    #[test]
    fn layers_win_in_order() {
        let mut s = store();
        assert_eq!(s.get::<Editor>(None), Editor::default());

        s.set_layer(Source::User, r#"{ "editor": { "font_size": 15, "wrap": true } }"#).unwrap();
        s.set_layer(Source::Project, r#"{ "editor": { "font_size": 16 } }"#).unwrap();
        let e = s.get::<Editor>(None);
        assert_eq!((e.font_size, e.wrap), (16., true), "project over user, user still applies");

        // Language sections beat both files' plain sections.
        s.set_layer(Source::User, r#"{ "editor": { "wrap": true }, "[rust]": { "editor": { "font_size": 13 } } }"#)
            .unwrap();
        assert_eq!(s.get::<Editor>(Some("rust")).font_size, 13.);
        assert_eq!(s.get::<Editor>(Some("python")).font_size, 16.);
        assert_eq!(s.get::<Editor>(None).font_size, 16.);
    }

    #[test]
    fn bad_files_keep_the_last_good_version() {
        let mut s = store();
        s.set_layer(Source::User, r#"{ "editor": { "font_size": 18 } }"#).unwrap();
        assert!(s.set_layer(Source::User, r#"{ "editor": { "font_size": "#).is_err());
        assert_eq!(s.get::<Editor>(None).font_size, 18.);
        assert!(s.problems()[0].contains("kept the last good version"));
    }

    #[test]
    fn wrong_types_and_unknown_keys_are_reported_and_ignored() {
        let mut s = store();
        s.set_layer(
            Source::User,
            r#"{ "editor": { "font_size": 20 },
                 "terminal": {},
                 "[rust]": { "editor": { "font_size": "big", "colour": 1 } } }"#,
        )
        .unwrap();
        // The bad [rust] section is skipped; the plain one still applies.
        assert_eq!(s.get::<Editor>(Some("rust")).font_size, 20.);
        let problems = s.problems().join("\n");
        assert!(problems.contains("unknown section \"terminal\""), "{problems}");
        assert!(problems.contains("unknown setting \"editor.colour\""), "{problems}");
        assert!(problems.contains("[rust]: \"editor\""), "{problems}");
    }

    fn parsed(text: &str) -> Value {
        serde_json::from_str(&strip_jsonc(text)).unwrap()
    }

    #[test]
    fn set_value_replaces_in_place_and_keeps_comments() {
        let src = "{\n  // pick one\n  \"appearance\": { \"theme\": \"dark\" /* was light */ },\n  \"x\": \"{ \\\"theme\\\": 1 }\",\n}\n";
        let out = set_value(src, "appearance", "theme", &"light".into()).unwrap();
        assert_eq!(out, src.replace("\"dark\"", "\"light\""));
    }

    #[test]
    fn set_value_adds_what_is_missing() {
        // No file yet.
        let out = set_value("", "appearance", "theme", &"light".into()).unwrap();
        assert_eq!(parsed(&out)["appearance"]["theme"], "light");

        // The template: every section commented out.
        let template = "// Yaat settings.\n{\n  // \"appearance\":\n  // {\"theme\": \"system\"},\n}\n";
        let out = set_value(template, "appearance", "theme", &"dark".into()).unwrap();
        assert_eq!(parsed(&out)["appearance"]["theme"], "dark");
        assert!(out.contains("// {\"theme\": \"system\"},"), "comments stay: {out}");

        // The section is there, without the key: it joins the others.
        let src = "{\n  \"appearance\": {\n    \"other\": 1\n  }\n}";
        let out = set_value(src, "appearance", "theme", &"light".into()).unwrap();
        assert_eq!(out, "{\n  \"appearance\": {\n    \"theme\": \"light\",\n    \"other\": 1\n  }\n}");
        assert_eq!(parsed(&set_value("{ \"appearance\": {} }", "appearance", "theme", &"light".into()).unwrap())["appearance"]["theme"], "light");

        // A section of the wrong type is replaced.
        let out = set_value("{ \"appearance\": 3 }", "appearance", "theme", &"light".into()).unwrap();
        assert_eq!(parsed(&out)["appearance"]["theme"], "light");
    }

    #[test]
    fn remove_value_takes_the_key_its_comma_and_its_line() {
        let src = "{\n  \"editor\": {\n    \"font_size\": 15,\n    // keep me\n    \"motion\": 2\n  },\n}\n";
        let out = remove_value(src, "editor", "font_size").unwrap();
        assert_eq!(out, "{\n  \"editor\": {\n    // keep me\n    \"motion\": 2\n  },\n}\n");
        // The last one takes the comma before it (none here), then its line.
        let out = remove_value(&out, "editor", "motion").unwrap();
        assert_eq!(parsed(&out), serde_json::json!({ "editor": {} }));
        assert!(out.contains("// keep me"), "{out}");
        // On one line.
        let out = remove_value("{ \"a\": { \"x\": 1, \"y\": 2 } }", "a", "y").unwrap();
        assert_eq!(out, "{ \"a\": { \"x\": 1 } }");
        let out = remove_value("{ \"a\": { \"x\": 1, \"y\": 2 } }", "a", "x").unwrap();
        assert_eq!(parsed(&out), serde_json::json!({ "a": { "y": 2 } }));
        // Nothing to remove.
        assert_eq!(remove_value("// hi\n", "a", "x").unwrap(), "// hi\n");
        assert_eq!(remove_value("{ \"a\": 3 }", "a", "x").unwrap(), "{ \"a\": 3 }");
    }

    #[test]
    fn value_under_reads_the_layers_below() {
        let mut s = store();
        assert_eq!(s.value_under(Source::User, "editor", "font_size"), serde_json::json!(14.0));
        s.set_layer(Source::User, r#"{ "editor": { "font_size": 15 } }"#).unwrap();
        assert_eq!(s.value_under(Source::Project, "editor", "font_size"), serde_json::json!(15));
        assert_eq!(s.value_under(Source::User, "editor", "font_size"), serde_json::json!(14.0));
        assert_eq!(s.layer_value(Source::User, "editor", "font_size"), Some(&serde_json::json!(15)));
    }

    #[test]
    fn set_value_refuses_what_it_cannot_read() {
        assert!(set_value("[1]", "a", "b", &1.into()).is_err());
        assert!(set_value("{ \"a\": ", "a", "b", &1.into()).is_err());
    }
}
