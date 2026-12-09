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
