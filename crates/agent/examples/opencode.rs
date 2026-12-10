//! Runs an OpenCode session over ACP from the terminal and prints its events.
//!
//!   cargo run -p yaat-agent --example opencode -- <project-dir> [--model <id>] [--mode <mode>] [--load <session>] [--deny] <prompt>...
//!
//! Prompts are sent one per turn; the session ends after the last.
//! Permission requests are allowed, or denied with --deny.

use yaat_agent::{
    AgentEvent, AgentSession, PermissionDecision,
    acp::{AcpConfig, AcpSession},
};

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let model = args.iter().position(|a| a == "--model").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let mode = args.iter().position(|a| a == "--mode").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let load = args.iter().position(|a| a == "--load").map(|i| {
        args.remove(i);
        args.remove(i)
    });
    let deny = args.iter().position(|a| a == "--deny").map(|i| args.remove(i)).is_some();
    if args.len() < 2 {
        anyhow::bail!("usage: opencode <project-dir> [--model <id>] [--mode <mode>] [--load <session>] [--deny] <prompt>...");
    }
    let mut config = AcpConfig::opencode(std::fs::canonicalize(args.remove(0))?);
    config.model = model;
    config.mode = mode;
    config.load = load;
    let (session, events) = AcpSession::spawn(config)?;
    let turns = args.len();
    for p in &args {
        session.prompt(p, &[])?;
    }
    let mut finished = 0;
    while let Ok(e) = pollster::block_on(events.recv()) {
        match e {
            AgentEvent::SessionInfo(i) => println!(
                "· session {} · {} · {}",
                i.session_id, i.model, i.permission_mode
            ),
            AgentEvent::TextDelta { .. } | AgentEvent::Log(_) | AgentEvent::Commands(_) => {}
            AgentEvent::Text { text, .. } => println!("{text}"),
            AgentEvent::UserPrompt { text, .. } => println!("> {text}"),
            AgentEvent::Thinking { .. } => println!("· thinking"),
            AgentEvent::ToolCall { name, input, .. } => {
                let mut s = input.to_string();
                s.truncate(140);
                println!("→ {name} {s}");
            }
            AgentEvent::ToolResult {
                output, is_error, ..
            } => {
                println!(
                    "  {}{}",
                    if is_error { "ERROR " } else { "" },
                    output.lines().next().unwrap_or("")
                );
            }
            AgentEvent::PermissionRequest(p) => {
                println!("? {} {} → {}", p.tool_name, p.input, if deny { "denied" } else { "allowed" });
                let d = if deny {
                    PermissionDecision::Deny { message: String::new() }
                } else {
                    PermissionDecision::Allow { updated_input: None, always: false }
                };
                session.respond_permission(&p.request_id, d)?;
            }
            AgentEvent::FileEdited(f) => match &f.before {
                Some(before) => println!("✎ {} was {before:?}", f.path.display()),
                None => println!("✎ {} created", f.path.display()),
            },
            AgentEvent::TurnFinished(r) => {
                println!("· turn {}", r.subtype);
                finished += 1;
                if finished == turns {
                    session.shutdown();
                }
            }
            AgentEvent::Exited { code } => println!("· exited {code:?}"),
            other => println!("· {other:?}"),
        }
    }
    Ok(())
}
