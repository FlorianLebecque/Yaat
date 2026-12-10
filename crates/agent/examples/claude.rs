//! Runs a Claude Code session from the terminal and prints its events.
//!
//!   cargo run -p yaat-agent --example claude -- <project-dir> [--yes] <prompt>...
//!
//! Prompts are sent one per turn. Permission requests are asked on the
//! terminal, or all allowed with --yes. Plan usage and context use are
//! printed at the end.

use std::io::BufRead;

use yaat_agent::{AgentEvent, AgentSession, PermissionDecision, claude::{ClaudeConfig, ClaudeSession}};

fn main() -> anyhow::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let yes = args.iter().position(|a| a == "--yes").map(|i| args.remove(i)).is_some();
    let dir = args.first().cloned().unwrap_or_else(|| ".".into());
    let mut prompts: std::collections::VecDeque<String> = args.into_iter().skip(1).collect();
    if prompts.is_empty() {
        anyhow::bail!("usage: claude <project-dir> [--yes] <prompt>...");
    }

    let (session, events) = ClaudeSession::spawn(ClaudeConfig::new(std::fs::canonicalize(dir)?))?;
    let first = prompts.pop_front().unwrap();
    println!("> {first}");
    session.prompt(&first, &[])?;

    let mut closing = false;
    let sub = |p: &Option<String>| p.as_ref().map(|_| "  [subagent]").unwrap_or("");
    while let Ok(e) = pollster::block_on(events.recv()) {
        match e {
            AgentEvent::SessionInfo(i) => println!("· session {} · {} · {}", i.session_id, i.model, i.permission_mode),
            // Printed whole when the block completes.
            AgentEvent::TextDelta { .. } => {}
            AgentEvent::Text { text, parent } => println!("{}{}", text, sub(&parent)),
            AgentEvent::Thinking { .. } => {}
            AgentEvent::ToolCall { name, input, parent, .. } => {
                let mut s = input.to_string();
                s.truncate(140);
                println!("→ {name} {s}{}", sub(&parent));
            }
            AgentEvent::ToolResult { output, is_error, parent, .. } => {
                let first = output.lines().next().unwrap_or("");
                println!("  {}{first}{}", if is_error { "ERROR " } else { "" }, sub(&parent));
            }
            AgentEvent::PermissionRequest(p) => {
                let allow = yes || {
                    println!("? allow {} {} [y/N]", p.tool_name, p.input);
                    let mut l = String::new();
                    std::io::stdin().lock().read_line(&mut l)?;
                    l.trim().eq_ignore_ascii_case("y")
                };
                println!("? {} {}", if allow { "allowed" } else { "denied" }, p.tool_name);
                let d = if allow {
                    PermissionDecision::Allow { updated_input: None, always: false }
                } else {
                    PermissionDecision::Deny { message: "The user declined.".into() }
                };
                session.respond_permission(&p.request_id, d)?;
            }
            AgentEvent::FileEdited(f) => println!(
                "✎ {} ({} → {} bytes)",
                f.path.display(),
                f.before.as_ref().map_or("new".into(), |b| b.len().to_string()),
                f.after.len()
            ),
            AgentEvent::TaskStarted(t) => println!("⧗ task {} {} \"{}\"", t.task.task_id, t.task.task_type, t.task.description),
            AgentEvent::TaskProgress(_) => {}
            AgentEvent::TaskFinished(t) => println!("✓ task {} {}", t.task_id, t.status),
            AgentEvent::BackgroundTasks(t) => println!("· {} background task(s)", t.len()),
            AgentEvent::RateLimits(r) => println!(
                "· limits 5h {:.0}% · 7d {:.0}%",
                r.five_hour.map_or(0., |w| w.utilization * 100.),
                r.seven_day.map_or(0., |w| w.utilization * 100.)
            ),
            AgentEvent::TurnFinished(r) => {
                println!("· turn {} · ${:.3} total", r.subtype, r.total_cost_usd);
                if let Some(p) = prompts.pop_front() {
                    println!("> {p}");
                    session.prompt(&p, &[])?;
                } else if !closing {
                    session.request_usage()?;
                }
            }
            AgentEvent::PlanUsage(u) => {
                for l in &u.limits {
                    println!("· plan {} {} {:.1}% resets {}", l.kind, l.scope.as_deref().unwrap_or(""), l.percent, l.resets_at.as_deref().unwrap_or("?"));
                }
                session.request_context_usage()?;
            }
            AgentEvent::ContextUsage { total_tokens, max_tokens, percent } => {
                println!("· context {total_tokens} / {max_tokens} ({percent:.0}%)");
                // Ends once background work (and the turn it triggers) is done.
                closing = true;
                session.shutdown();
            }
            AgentEvent::Status(s) => println!("· status {}", s.as_deref().unwrap_or("idle")),
            AgentEvent::Usage { usage, parent: None } => println!("· cache {:.0}% hit", usage.hit_rate() * 100.),
            AgentEvent::Usage { .. } => {}
            AgentEvent::Commands(c) => println!("· {} slash commands", c.len()),
            AgentEvent::Compacted { trigger, pre_tokens } => println!("· compacted ({trigger}, {pre_tokens} tokens before)"),
            AgentEvent::PermissionMode(m) => println!("· mode {m}"),
            AgentEvent::Effort(e) => println!("· effort {e}"),
            AgentEvent::Model(m) => println!("· model {m}"),
            AgentEvent::UserPrompt { text, .. } => println!("> {text}"),
            AgentEvent::PermissionCancelled { request_id } => println!("? cancelled {request_id}"),
            AgentEvent::Log(l) => eprintln!("log: {l}"),
            AgentEvent::Other(v) => println!("· other {}", v["type"]),
            AgentEvent::Exited { code } => println!("· exited {code:?}"),
        }
    }
    Ok(())
}
