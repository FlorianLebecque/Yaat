use super::*;

#[test]
fn edits_apply_together() {
    let at = |line, character| Position { line, character };
    let edit = |s, e, t: &str| TextEdit { range: Range { start: s, end: e }, new_text: t.into() };
    let text = "fn a(){\nlet x=1;\n}\n";
    // Given out of order, against the original text.
    let edits = [edit(at(1, 0), at(1, 0), "    "), edit(at(0, 6), at(0, 6), " "), edit(at(1, 5), at(1, 6), " = ")];
    assert_eq!(apply_edits(text, &edits, Encoding::Utf16), "fn a() {\n    let x = 1;\n}\n");
}

#[test]
fn frames_are_read_one_by_one() {
    let a = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
    let b = r#"{"jsonrpc":"2.0","method":"x"}"#;
    let input = format!("Content-Length: {}\r\nContent-Type: x\r\n\r\n{a}Content-Length: {}\r\n\r\n{b}", a.len(), b.len());
    let mut input = BufReader::new(input.as_bytes());
    assert_eq!(read_message(&mut input).unwrap()["id"], 1);
    assert_eq!(read_message(&mut input).unwrap()["method"], "x");
    assert!(read_message(&mut input).is_none());
}

#[test]
fn positions_count_as_the_server_does() {
    let text = "fn é() {}\n  ab😀c\nlast";
    let c = text.find('c').unwrap();
    assert_eq!(to_position(text, c, Encoding::Utf16), Position { line: 1, character: 6 });
    assert_eq!(to_position(text, c, Encoding::Utf8), Position { line: 1, character: 8 });
    for enc in [Encoding::Utf8, Encoding::Utf16] {
        for offset in [0, 3, c, text.len()] {
            assert_eq!(to_offset(text, to_position(text, offset, enc), enc), offset, "{enc:?} {offset}");
        }
    }
    // Past a line's end, its end; past the last line, the text's end.
    assert_eq!(to_offset(text, Position { line: 0, character: 99 }, Encoding::Utf8), text.find('\n').unwrap());
    assert_eq!(to_offset(text, Position { line: 9, character: 0 }, Encoding::Utf8), text.len());
}

#[test]
fn edits_become_byte_ranges_in_order() {
    let text = "let é = 1;\né + é";
    let at = |line, character| Position { line, character };
    let edit = |s: Position, e: Position| TextEdit { range: Range { start: s, end: e }, new_text: "x".into() };
    let edits = [edit(at(1, 4), at(1, 5)), edit(at(0, 4), at(0, 5)), edit(at(1, 0), at(1, 1))];
    let bytes = to_byte_edits(text, &edits, Encoding::Utf16);
    let ranges: Vec<_> = bytes.iter().map(|(r, _)| &text[r.clone()]).collect();
    assert_eq!(ranges, ["é", "é", "é"]);
    assert!(bytes.windows(2).all(|w| w[0].0.end <= w[1].0.start));
}

#[test]
fn uris_round_trip() {
    let path = Path::new("/home/me/My Project/a#b.php");
    let uri = path_to_uri(path);
    assert_eq!(uri, "file:///home/me/My%20Project/a%23b.php");
    assert_eq!(uri_to_path(&uri).unwrap(), path);
}

#[test]
fn results_are_read_in_their_shapes() {
    let at = json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 5 } });
    let loc = json!({ "uri": "file:///a.rs", "range": at });
    let link = json!({ "targetUri": "file:///b.rs", "targetRange": at, "targetSelectionRange": at });
    assert_eq!(locations(&loc)[0].path, PathBuf::from("/a.rs"));
    assert_eq!(locations(&json!([link]))[0].path, PathBuf::from("/b.rs"));
    assert!(locations(&Value::Null).is_empty());
    assert_eq!(hover_markdown(&json!({ "kind": "markdown", "value": "**x**" })).unwrap(), "**x**");
    assert_eq!(hover_markdown(&json!([{ "language": "php", "value": "$a" }, "doc"])).unwrap(), "```php\n$a\n```\n\ndoc");
    let edit = |t: &str| json!({ "range": at, "newText": t });
    let changes = json!({ "changes": { "file:///a.rs": [edit("x")], "file:///b.rs": [] } });
    assert_eq!(workspace_edit(&changes), [FileEdits { path: "/a.rs".into(), edits: vec![TextEdit { range: range(&at).unwrap(), new_text: "x".into() }] }]);
    let docs = json!({ "documentChanges": [
        { "textDocument": { "uri": "file:///a.rs", "version": 1 }, "edits": [edit("x")] },
        { "kind": "create", "uri": "file:///c.rs" },
        { "textDocument": { "uri": "file:///a.rs", "version": 1 }, "edits": [edit("y")] },
    ] });
    let files = workspace_edit(&docs);
    assert_eq!((files.len(), files[0].edits.len()), (1, 2));
    assert_eq!(renamable(&Value::Null), Renamable::No);
    assert_eq!(renamable(&json!({ "defaultBehavior": true })), Renamable::Word);
    assert_eq!(renamable(&json!({ "range": at, "placeholder": "p" })), Renamable::Range { range: range(&at).unwrap(), placeholder: Some("p".into()) });
    assert!(matches!(renamable(&at), Renamable::Range { placeholder: None, .. }));
    let list = completions(&json!({ "isIncomplete": true, "items": [
        { "label": "push", "kind": 2, "textEdit": { "range": at, "newText": "push" }, "additionalTextEdits": [edit("use x;")] },
        { "label": "len", "insertText": "len()", "sortText": "0" },
        { "label": "map", "textEdit": { "insert": at, "replace": at, "newText": "map" } },
    ] }));
    assert!(list.incomplete);
    assert_eq!((list.items[0].kind, list.items[0].additional_edits.len()), (Some(2), 1));
    assert_eq!((list.items[1].insert_text.as_str(), list.items[1].range), ("len()", None));
    assert_eq!(list.items[2].range, range(&at));
    assert_eq!(completions(&json!([{ "label": "a" }])).items[0].filter_text, "a");
    let d = diagnostic(&json!({ "range": at, "message": "bad", "severity": 2 })).unwrap();
    assert_eq!((d.severity, d.message.as_str()), (Severity::Warning, "bad"));
    // Code actions: one with its edit, a bare command, one disabled.
    let fix = code_action(&json!({ "title": "Import", "kind": "quickfix", "isPreferred": true, "edit": changes })).unwrap();
    assert_eq!((fix.kind.as_deref(), fix.preferred, fix.edits.len(), fix.command), (Some("quickfix"), true, 1, None));
    let bare = code_action(&json!({ "title": "Run", "command": "x.run", "arguments": [1] })).unwrap();
    assert_eq!(bare.command.unwrap()["arguments"], json!([1]));
    let with = code_action(&json!({ "title": "Fix", "command": { "title": "Fix", "command": "x.fix" } })).unwrap();
    assert_eq!(with.command.unwrap()["command"], "x.fix");
    let off = code_action(&json!({ "title": "Extract", "disabled": { "reason": "No selection" } })).unwrap();
    assert_eq!(off.disabled.as_deref(), Some("No selection"));
    assert!(code_action(&json!({ "kind": "quickfix" })).is_none());
    // Inlay hints: a string label, or parts, padded as asked.
    let p = json!({ "line": 2, "character": 9 });
    let ty = inlay_hint(&json!({ "position": p, "label": ": i32", "kind": 1 })).unwrap();
    assert_eq!((ty.position, ty.label.as_str(), ty.kind), (Position { line: 2, character: 9 }, ": i32", Some(1)));
    let parts = json!({ "position": p, "label": [{ "value": "count" }, { "value": ":" }], "paddingRight": true });
    assert_eq!(inlay_hint(&parts).unwrap().label, "count: ");
    assert!(inlay_hint(&json!({ "position": p, "label": "" })).is_none());
}

fn problem(message: &str, source: Option<&str>, code: Value, href: Option<&str>) -> Diagnostic {
    let at = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
    let mut v = json!({ "range": at, "message": message, "code": code });
    if let Some(s) = source {
        v["source"] = json!(s);
    }
    if let Some(h) = href {
        v["codeDescription"] = json!({ "href": h });
    }
    diagnostic(&v).unwrap()
}

#[test]
fn messages_read_with_their_names_as_code() {
    // TypeScript quotes types in single quotes; an apostrophe stays one.
    let ts = problem("Type 'string' is not assignable to type 'number'. It can't be.", Some("ts"), json!(2322), None);
    assert_eq!(readable(&ts), "Type `string` is not assignable to type `number`. It can't be.\n\n*ts(2322)*");
    // rust-analyzer's backticks stay code; lines break; the code links.
    let rust = problem("cannot find type `HashMap<K, V>` in this scope\nuse of undeclared type", Some("rustc"), json!("E0433"), Some("https://doc.rust-lang.org/error_codes/E0433.html"));
    assert_eq!(
        readable(&rust),
        "cannot find type `HashMap<K, V>` in this scope\\\nuse of undeclared type\n\n*rustc([E0433](https://doc.rust-lang.org/error_codes/E0433.html))*"
    );
    // Markdown's punctuation outside code reads as written.
    assert_eq!(readable(&problem("__init__ is *not* <defined>", None, Value::Null, None)), "\\_\\_init\\_\\_ is \\*not\\* \\<defined\\>");
    let hint = problem("consider importing this struct: `use std::collections::HashMap;\n\n`", None, Value::Null, None);
    assert_eq!(readable(&hint), "consider importing this struct: `use std::collections::HashMap;`");
}

#[test]
fn long_types_stand_as_blocks() {
    let long = "{ name: string; age: number; email: string; address: string }";
    let d = problem(&format!("Type '{long}' is missing 'id'."), None, Value::Null, None);
    assert_eq!(readable(&d), format!("Type\n\n```\n{long}\n```\n\nis missing `id`."));
    assert_eq!(code_span("a`b"), "``a`b``");
}
