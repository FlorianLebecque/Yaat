//! What the session reports (`AgentEvent`) turned into entries, tasks,
//! usage and state.

use std::time::{Duration, Instant};

use gpui::{Context, SharedString};
use serde_json::Value;
use yaat_agent::{AgentEvent, claude::ask, tasks};
use yaat_core::rendered::markdown as md;
use yaat_ui::motion::Reveal;

use super::{images, AccountLimits, AgentView, AgentViewEvent, Backend, CACHE_TTL_DEFAULT, EntryKind, PermState, SlashCommands, THINKING, ToolState, truncate};
use crate::agent::sounds::Tune;


/// A reply entry for `text`, parsed, starting hidden.
fn reply(text: String) -> EntryKind {
    EntryKind::Assistant { doc: md::parse(&text), text, reveal: Reveal::default() }
}

impl AgentView {
    pub(super) fn on_event(&mut self, event: AgentEvent, cx: &mut Context<Self>) {
        // What the main thread is up to; a subagent's work shows in its own entries.
        let doing: Option<SharedString> = match &event {
            AgentEvent::TextDelta { parent: None, .. } => Some("Writing".into()),
            AgentEvent::ToolCall { name, parent: None, .. } if name != "ToolSearch" => {
                Some(format!("Running {}", tool_label(name)).into())
            }
            AgentEvent::Text { parent: None, .. }
            | AgentEvent::Thinking { parent: None }
            | AgentEvent::ToolResult { parent: None, .. }
            | AgentEvent::Status(None) => Some(THINKING.into()),
            AgentEvent::Status(Some(s)) => Some(capitalize(s).into()),
            _ => None,
        };
        let tune = match &event {
            AgentEvent::TurnFinished(_) => Some(Tune::Finished),
            AgentEvent::PermissionRequest(_) => Some(Tune::NeedsYou),
            _ => None,
        };
        if let Some(tune) = tune {
            self.alert(tune, cx);
        }
        if let Some(doing) = doing {
            self.activity = doing;
            // Background work can start a turn on its own; a status can come between turns.
            if !self.busy && !matches!(event, AgentEvent::Status(_)) {
                self.set_busy(cx);
            }
        }
        match event {
            AgentEvent::SessionInfo(info) => {
                let first = self.session_id.is_none();
                if first {
                    cx.emit(AgentViewEvent::Session(self.backend.key(&info.session_id)));
                }
                self.session_id = Some(info.session_id);
                self.model = Some(info.model.into());
                if self.replaying {
                    self.finish_replay(cx);
                }
                self.sync_efforts(cx);
                if !info.permission_mode.is_empty() {
                    self.mode = Some(info.permission_mode);
                }
                if first && let Some(s) = &self.session {
                    let _ = s.request_usage();
                }
            }
            AgentEvent::Text { text, parent } => {
                let full = text.trim().to_string();
                match self.streaming.remove(&parent) {
                    // The whole block, as streamed: keep the reveal going.
                    Some(ix) => {
                        if let EntryKind::Assistant { text, doc, .. } = &mut self.entries[ix].kind {
                            *doc = md::parse(&full);
                            *text = full;
                        }
                    }
                    None => {
                        self.push(parent, reply(full));
                    }
                }
            }
            AgentEvent::TextDelta { text, parent } => match self.streaming.get(&parent) {
                Some(&ix) => {
                    if let EntryKind::Assistant { text: shown, doc, .. } = &mut self.entries[ix].kind {
                        shown.push_str(&text);
                        *doc = md::parse(shown);
                    }
                }
                None => {
                    let text = text.trim_start().to_string();
                    if !text.is_empty() {
                        let ix = self.push(parent.clone(), reply(text));
                        self.streaming.insert(parent, ix);
                    }
                }
            },
            AgentEvent::Thinking { .. } => {}
            // Claude loading Yaat's tools: plumbing, not work.
            AgentEvent::ToolCall { name, .. } if name == "ToolSearch" => {}
            AgentEvent::ToolCall { id, name, input, parent } => {
                let summary = tool_summary(&name, &input, &self.root);
                let label = if remembers(&name, &input) { REMEMBER.into() } else { tool_label(&name) };
                let ix = self.push(
                    parent,
                    EntryKind::Tool { name: label.into(), summary: summary.into(), state: ToolState::Running, output: None, images: Vec::new() },
                );
                self.tools.insert(id, ix);
            }
            AgentEvent::ToolResult { tool_use_id, output, images: returned, is_error, .. } => {
                if let Some(&ix) = self.tools.get(&tool_use_id)
                    && let EntryKind::Tool { state, output: out, images: shown, .. } = &mut self.entries[ix].kind
                {
                    *shown = returned.iter().filter_map(images::image).collect();
                    *state = if is_error { ToolState::Failed } else { ToolState::Done };
                    let root = format!("{}/", self.root.display());
                    let first = output.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().replace(&root, "");
                    *out = (!first.is_empty()).then(|| truncate(&first, 160).into());
                }
            }
            AgentEvent::PermissionRequest(p) if p.tool_name == "AskUserQuestion" => {
                let questions = ask::parse(&p.input);
                let others = questions.iter().map(|_| None).collect();
                let focus = cx.focus_handle();
                self.ask_focus = Some(focus.clone());
                let ix = self.push(
                    p.agent_id.clone(),
                    EntryKind::Questions {
                        request_id: p.request_id.clone(),
                        input: p.input,
                        questions,
                        others,
                        cursor: ask::Cursor::default(),
                        focus,
                        state: PermState::Pending,
                    },
                );
                self.permissions.insert(p.request_id, ix);
            }
            AgentEvent::PermissionRequest(p) => {
                let summary = tool_summary(&p.tool_name, &p.input, &self.root);
                let ix = self.push(
                    p.agent_id.clone(),
                    EntryKind::Permission {
                        request_id: p.request_id.clone(),
                        tool: tool_label(&p.tool_name).into(),
                        summary: summary.into(),
                        always: p.always.join(", ").into(),
                        state: PermState::Pending,
                    },
                );
                self.permissions.insert(p.request_id, ix);
            }
            AgentEvent::PermissionCancelled { request_id } => {
                if let Some(&ix) = self.permissions.get(&request_id)
                    && let EntryKind::Permission { state, .. } | EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
                    && *state == PermState::Pending
                {
                    *state = PermState::Withdrawn;
                }
            }
            AgentEvent::FileEdited(edit) => {
                let (added, removed) = line_delta(edit.before.as_deref().unwrap_or(""), &edit.after);
                let path = edit.path.strip_prefix(&self.root).unwrap_or(&edit.path).display().to_string();
                self.push(None, EntryKind::Edit { path: path.into(), added, removed });
                if let Some(id) = &self.session_id {
                    cx.emit(AgentViewEvent::FileEdited { session: self.backend.key(id), edit });
                }
            }
            AgentEvent::TurnFinished(r) => {
                self.busy = false;
                self.streaming.clear();
                self.cost_usd = r.total_cost_usd;
                if r.is_error {
                    self.push(None, EntryKind::Notice(format!("The turn ended with {}", r.subtype).into()));
                }
                if let Some(s) = &self.session {
                    let _ = s.request_context_usage();
                }
            }
            // A finished subagent resumed (SendMessage) starts again under its task id.
            AgentEvent::TaskStarted(s) => {
                tasks::started(&mut self.tasks, s, self.turn);
            }
            AgentEvent::TaskProgress(p) => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.info.task_id == p.task_id) {
                    t.progress(p);
                }
            }
            AgentEvent::TaskFinished(f) => {
                if f.status != "completed" {
                    self.push(None, EntryKind::Notice(format!("A background task {}", f.status).into()));
                }
                if let Some(t) = self.tasks.iter_mut().find(|t| t.info.task_id == f.task_id) {
                    t.finish(&f);
                    // A subagent's output file is its transcript, already shown from its messages.
                    if t.is_command() {
                        t.output = f.output_file.map(|path| match std::fs::read_to_string(&path) {
                            // The last lines: a long build log stays cheap to draw.
                            Ok(s) => {
                                let lines: Vec<&str> = s.lines().collect();
                                lines[lines.len().saturating_sub(400)..].join("\n")
                            }
                            Err(e) => format!("Cannot read {}: {e}", path.display()),
                        });
                    }
                }
            }
            AgentEvent::BackgroundTasks(tasks) => self.background = tasks,
            AgentEvent::RateLimits(l) => cx.set_global(AccountLimits(l)),
            AgentEvent::PlanUsage(u) => {
                // Fill the gauges before the first push arrives.
                let mut limits = cx.try_global::<AccountLimits>().map(|l| l.0.clone()).unwrap_or_default();
                for l in u.limits {
                    let w = Some(yaat_agent::LimitWindow { utilization: l.percent / 100., resets_at: None, status: l.severity });
                    match l.kind.as_str() {
                        "session" if limits.five_hour.is_none() => limits.five_hour = w,
                        "weekly_all" if limits.seven_day.is_none() => limits.seven_day = w,
                        _ => {}
                    }
                }
                cx.set_global(AccountLimits(limits));
            }
            AgentEvent::Usage { usage, parent: None } => {
                if let Some(ttl_1h) = usage.ttl_1h {
                    self.cache_ttl = if ttl_1h { Duration::from_secs(3600) } else { CACHE_TTL_DEFAULT };
                }
                self.last_usage = Some(usage);
                self.last_request = Some(Instant::now());
                self.watch_cache(cx);
            }
            AgentEvent::Usage { .. } => {}
            AgentEvent::Compacted { trigger, pre_tokens } => {
                self.compactions += 1;
                let how = if trigger == "manual" { "Compacted" } else { "Auto-compacted" };
                self.push(None, EntryKind::Notice(format!("{how} the conversation ({}k tokens before)", pre_tokens / 1000).into()));
            }
            AgentEvent::Commands(c) => cx.set_global(SlashCommands(c)),
            AgentEvent::ContextUsage { percent, .. } => self.context_percent = Some(percent),
            AgentEvent::PermissionMode(m) => self.mode = Some(m),
            AgentEvent::Effort(e) => self.effort = Some(e),
            AgentEvent::UserPrompt { text, images } => self.replayed_prompt(text, &images, cx),
            AgentEvent::Model(m) => {
                self.model = Some(m.into());
                self.sync_efforts(cx);
            }
            AgentEvent::Status(_) | AgentEvent::Log(_) | AgentEvent::Other(_) => {}
            AgentEvent::Exited { code } => {
                self.busy = false;
                self.streaming.clear();
                self.background.clear();
                self.session = None;
                self.session_id = None;
                let msg = match code {
                    Some(0) | None => "The session ended. A new prompt starts a new one.".to_string(),
                    Some(c) => format!(
                        "{} exited with code {c}. A new prompt starts a new session.",
                        if self.backend == Backend::Claude { "Claude Code" } else { self.backend.name() }
                    ),
                };
                self.push(None, EntryKind::Notice(msg.into()));
            }
        }
        self.measure = true;
        cx.notify();
    }
}

/// A step writing into Claude's own memory (its summary still the file's path).
pub(super) const REMEMBER: &str = "Remember";

/// Whether tool `name` writes a file of Claude's memory: shown as Remember,
/// since Claude keeps those without asking.
fn remembers(name: &str, input: &Value) -> bool {
    matches!(name, "Write" | "Edit" | "MultiEdit" | "mcp__yaat__write_file" | "mcp__yaat__edit_file")
        && input["file_path"].as_str().is_some_and(|p| yaat_agent::claude::memory::is_memory(std::path::Path::new(p)))
}

fn tool_label(name: &str) -> String {
    match name {
        "mcp__yaat__edit_file" => "Edit".into(),
        "mcp__yaat__write_file" => "Write".into(),
        n => n.strip_prefix("mcp__").map(|r| r.replace("__", " ")).unwrap_or_else(|| n.to_string()),
    }
}

/// The one line that says what a tool call does.
fn tool_summary(name: &str, input: &Value, root: &std::path::Path) -> String {
    let field = |k: &str| input[k].as_str().map(str::to_string);
    let rel = |p: String| p.strip_prefix(&format!("{}/", root.display())).map(str::to_string).unwrap_or(p);
    let s = match name {
        "Bash" => field("command"),
        "Agent" | "Task" => field("description"),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        _ => field("file_path").map(rel),
    }
    .or_else(|| input.as_object().and_then(|o| o.values().find_map(|v| v.as_str().map(str::to_string))))
    .unwrap_or_default();
    truncate(s.lines().next().unwrap_or(""), 200)
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn line_delta(before: &str, after: &str) -> (usize, usize) {
    let diff = similar::TextDiff::from_lines(before, after);
    let (mut added, mut removed) = (0, 0);
    for c in diff.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (added, removed)
}
