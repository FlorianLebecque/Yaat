//! Drives `ClaudeSession` against a fake `claude` (tests/fixtures/fake_claude.py).

use yaat_agent::{AgentEvent, AgentSession, PermissionDecision, claude::{ClaudeConfig, ClaudeSession}};

#[test]
fn edits_permissions_modes_and_shutdown_wait_for_background_work() {
    let dir = std::env::temp_dir().join(format!("yaat-agent-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("hello.txt"), "hello world\n").unwrap();

    let mut config = ClaudeConfig::new(&dir);
    config.effort = Some("high".into());
    config.program = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_claude.py").into();
    let (session, events) = ClaudeSession::spawn(config).unwrap();
    session.prompt("go", &[]).unwrap();
    session.set_permission_mode("plan").unwrap();
    session.set_effort("max").unwrap();

    let mut seen = Vec::new();
    let mut results = 0;
    while let Ok(e) = pollster::block_on(events.recv()) {
        match &e {
            AgentEvent::PermissionRequest(p) => {
                assert_eq!(p.tool_name, "Bash");
                assert_eq!(p.always, ["Bash(ls)"]);
                session.respond_permission(&p.request_id, PermissionDecision::Allow { updated_input: None, always: true }).unwrap();
            }
            AgentEvent::TurnFinished(_) => {
                results += 1;
                if results == 1 {
                    // A background task is still live: the session must not close yet.
                    session.shutdown();
                }
            }
            AgentEvent::Log(l) => eprintln!("log: {l}"),
            _ => {}
        }
        seen.push(e);
    }

    let edit = seen.iter().find_map(|e| match e { AgentEvent::FileEdited(f) => Some(f), _ => None }).expect("file edit");
    assert_eq!(edit.before.as_deref(), Some("hello world\n"));
    assert_eq!(edit.tool_use_id.as_deref(), Some("toolu_1"));
    assert_eq!(std::fs::read_to_string(dir.join("hello.txt")).unwrap(), "bye world\n");
    assert!(seen.iter().any(|e| matches!(e, AgentEvent::Text { text, .. } if text == "decision=allow cmd=ls saved=True")));
    assert!(seen.contains(&AgentEvent::PermissionMode("plan".into())));
    // The level in use at start (the fake ignores the flag's value), then the one set.
    assert!(seen.contains(&AgentEvent::Effort("medium".into())));
    assert!(seen.contains(&AgentEvent::Effort("max".into())));
    assert_eq!(results, 2, "the second turn, after the background task, must arrive");
    assert!(matches!(seen.last(), Some(AgentEvent::Exited { code: Some(0) })), "last: {:?}", seen.last());
    std::fs::remove_dir_all(&dir).unwrap();
}
