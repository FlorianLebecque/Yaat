//! Settings: each module registers a typed struct with defaults under a
//! namespace; values come from layered JSON-with-comments files
//! (Stele: project/scroll/architecture/registries-commands-menus-settings).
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

use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

/// A module's settings. Every field needs a default, so a file only names
/// what it changes.
pub trait Settings: Serialize + DeserializeOwned + Default + 'static {
    const NAMESPACE: &'static str;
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
}
