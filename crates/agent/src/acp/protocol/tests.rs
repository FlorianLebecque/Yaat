use super::*;

fn recorded() -> (Config, Vec<AgentEvent>) {
    let mut config = Config::default();
    let mut m = Mapper::default();
    let mut events = Vec::new();
    for line in include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/acp-opencode.jsonl")).lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        if v["id"] == 2 {
            config = Config::read(&v["result"]["configOptions"]);
        } else if v["id"] == 4 {
            events.extend(m.finish(Ok(&v["result"])));
        } else {
            events.extend(m.update(&v["params"]["update"]));
        }
    }
    (config, events)
}

#[test]
fn config_options() {
    let (c, _) = recorded();
    assert_eq!(c.model.as_deref(), Some("thor/local-coder"));
    assert_eq!(
        c.events(),
        [
            AgentEvent::PermissionMode("build".into()),
            AgentEvent::Effort("low".into())
        ]
    );
}

#[test]
fn a_turn_reads_like_claude_code() {
    let (_, events) = recorded();
    let calls: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCall { name, input, .. } => Some((name.as_str(), input.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[0], ("Read", json!({ "file_path": "/p/a.txt" })));
    assert_eq!(
        calls[1],
        (
            "Edit",
            json!({ "file_path": "/p/a.txt", "old_string": "hello", "new_string": "goodbye" })
        )
    );
    assert_eq!(calls[2], ("Bash", json!({ "command": "ls", "cwd": "/p" })));
    let results = events
        .iter()
        .filter(|e| {
            matches!(
                e,
                AgentEvent::ToolResult {
                    is_error: false,
                    ..
                }
            )
        })
        .count();
    assert_eq!(results, 3);
    assert!(events.contains(&AgentEvent::ToolResult {
        tool_use_id: "call_042a67ca31fe4d0abe250f8b".into(),
        output: "a.txt\n".into(),
        images: vec![],
        is_error: false,
        parent: None,
    }));
    // One Thinking for the whole thought, the reply whole once streamed.
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::Thinking { .. }))
            .count(),
        1
    );
    assert!(events.contains(&AgentEvent::Text {
        text: "Done. `a.txt` now contains `goodbye`; `ls` shows `a.txt`.".into(),
        parent: None
    }));
    assert!(
        matches!(&events[events.len() - 2], AgentEvent::Usage { usage, .. } if usage.cache_read == 17536)
    );
    assert!(
        matches!(events.last(), Some(AgentEvent::TurnFinished(r)) if r.subtype == "success")
    );
}

#[test]
fn a_reopened_session_replays_its_prompts() {
    let mut m = Mapper::default();
    let chunk = |kind: &str, text: &str| json!({ "sessionUpdate": kind, "content": { "type": "text", "text": text } });
    let mut events = m.update(&chunk("user_message_chunk", "Say "));
    events.extend(m.update(&chunk("user_message_chunk", "hi.")));
    events.extend(m.update(&chunk("agent_message_chunk", "Hi!")));
    events.extend(m.flush_all());
    assert_eq!(events[0], AgentEvent::UserPrompt { text: "Say hi.".into(), images: vec![] });
    assert_eq!(events.last(), Some(&AgentEvent::Text { text: "Hi!".into(), parent: None }));
}

#[test]
fn opencode_lists_its_models() {
    let text = "opencode/big-pickle\n{\n  \"name\": \"Big Pickle\",\n  \"providerID\": \"opencode\",\n  \"variants\": {}\n}\nthor/local-coder\n{\n  \"name\": \"Qwen\",\n  \"variants\": { \"low\": {}, \"high\": {} }\n}\n";
    let m = opencode_models(text);
    assert_eq!(m.len(), 2);
    assert_eq!((m[0].id.as_str(), m[0].name.as_str(), m[0].efforts.len()), ("opencode/big-pickle", "Big Pickle", 0));
    assert_eq!(m[1].efforts, ["low", "high"]);
}

#[test]
fn permission_requests() {
    let line = r#"{"sessionId":"s","toolCall":{"toolCallId":"call_7b","title":"ls -la /p","kind":"execute","status":"pending","locations":[],"rawInput":{"command":"ls -la /p"}},"options":[{"optionId":"once","kind":"allow_once","name":"Allow once"},{"optionId":"always","kind":"allow_always","name":"Always allow"},{"optionId":"reject","kind":"reject_once","name":"Reject"}]}"#;
    let (r, o) = permission("0".into(), &serde_json::from_str(line).unwrap());
    assert_eq!((r.tool_name.as_str(), &r.input, &r.always[..]), ("Bash", &json!({ "command": "ls -la /p" }), &["Bash".to_string()][..]));
    assert_eq!(r.tool_use_id.as_deref(), Some("call_7b"));
    assert_eq!(o, PermissionOptions { allow_once: Some("once".into()), allow_always: Some("always".into()), reject: Some("reject".into()) });
}

#[test]
fn the_content_before_an_edit() {
    let edit = json!({ "old_string": "gamma", "new_string": "GAMMA" });
    // Caught before the write; a file that was not there is created.
    assert_eq!(baseline("Edit", &edit, "a\nGAMMA\n", Some("a\ngamma\n"), None), Some(Some("a\ngamma\n".into())));
    assert_eq!(baseline("Write", &json!({}), "hi", None, None), Some(None));
    // Caught after: the edit undone, when it can only be undone one way.
    assert_eq!(baseline("Edit", &edit, "a\nGAMMA\n", Some("a\nGAMMA\n"), None), Some(Some("a\ngamma\n".into())));
    let all = json!({ "old_string": "x", "new_string": "y", "replace_all": true });
    assert_eq!(baseline("Edit", &all, "y y", Some("y y"), None), Some(Some("x x".into())));
    let twice = "GAMMA GAMMA";
    assert_eq!(baseline("Edit", &edit, twice, Some(twice), Some("gamma GAMMA")), Some(Some("gamma GAMMA".into())));
    assert_eq!(baseline("Edit", &edit, twice, Some(twice), None), None);
    // A Write over a file the agent read; over one it did not, it created it.
    assert_eq!(baseline("Write", &json!({}), "new", Some("new"), Some("old")), Some(Some("old".into())));
    assert_eq!(baseline("Write", &json!({}), "new", Some("new"), None), Some(None));
}

#[test]
fn files_go_before_the_text() {
    assert_eq!(
        prompt_blocks("hi", &[]),
        json!([{ "type": "text", "text": "hi" }])
    );
    let png = Attachment {
        name: "x.png".into(),
        content: AttachmentContent::Image(Image {
            media_type: "image/png".into(),
            data: b"png".to_vec(),
        }),
    };
    let b = prompt_blocks("look", &[png]);
    assert_eq!(b[0]["type"], "image");
    assert_eq!(b[1]["text"], "look");
}

#[test]
fn images_replay_and_come_back_from_tools() {
    let mut m = Mapper::default();
    let png = json!({ "type": "image", "mimeType": "image/png", "data": "cG5n" });
    let mut events = m.update(&json!({ "sessionUpdate": "user_message_chunk", "content": png }));
    events.extend(m.flush_all());
    let image = Image { media_type: "image/png".into(), data: b"png".to_vec() };
    assert_eq!(events, [AgentEvent::UserPrompt { text: String::new(), images: vec![image.clone()] }]);
    m.update(&json!({ "sessionUpdate": "tool_call", "toolCallId": "c", "title": "shot", "kind": "other", "status": "in_progress", "rawInput": {} }));
    let done = m.update(&json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c", "status": "completed",
        "content": [{ "type": "content", "content": png }] }));
    assert!(done.iter().any(|e| matches!(e, AgentEvent::ToolResult { images, .. } if images == &[image.clone()])));
}
