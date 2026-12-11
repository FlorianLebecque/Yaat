//! Claude Code backend: one `claude -p` child per session, stream-json in and
//! out, with the Agent SDK's control protocol on the same pipe (permission
//! prompts, Yaat's MCP tools, usage queries, interrupt, stop task).
//!
//! Protocol notes from the spike: Stele
//! `project/yaat/architecture/claude-backend-spike-results`.

pub mod ask;
pub mod history;
pub mod memory;
mod protocol;
mod tools;

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context as _, anyhow};
use async_channel::{Receiver, Sender};
use serde_json::{Value, json};

use crate::{AgentEvent, AgentSession, Attachment, ModelChoice, PermissionDecision, PermissionRequest};

/// How to start a Claude Code session.
#[derive(Debug, Clone)]
pub struct ClaudeConfig {
    /// Project root; the agent's working directory.
    pub cwd: PathBuf,
    /// The `claude` executable.
    pub program: PathBuf,
    pub model: Option<String>,
    /// `default`, `acceptEdits`, `plan`, `auto`, ...
    pub permission_mode: Option<String>,
    /// `low`, `medium`, `high`, `xhigh` or `max`. Unset: Claude Code's
    /// settings (`effortLevel`) decide.
    pub effort: Option<String>,
    /// Session id to resume.
    pub resume: Option<String>,
    /// Appended to the command line as given.
    pub extra_args: Vec<String>,
    /// Yaat's shared agent tools, served under the session's own
    /// (`edit_file`, `write_file`).
    pub tools: Arc<yaat_mcp::Tools>,
    /// Names the session to Yaat's tools (`yaat_mcp::Session::token`).
    pub token: String,
}

impl ClaudeConfig {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            program: "claude".into(),
            model: None,
            permission_mode: None,
            effort: None,
            resume: None,
            extra_args: Vec::new(),
            tools: Arc::default(),
            token: String::new(),
        }
    }

    /// Whether this `claude` routes aliased tool calls; asked once per session
    /// (`--version` takes milliseconds). Unknown counts as no.
    fn has_tool_aliases(&self) -> bool {
        Command::new(&self.program)
            .arg("--version")
            .output()
            .ok()
            .and_then(|o| tools::parse_version(&String::from_utf8_lossy(&o.stdout)))
            .is_some_and(|v| v >= tools::ALIASES_SINCE)
    }

    fn args(&self, aliases: bool) -> Vec<String> {
        let mcp = json!({ "mcpServers": { (yaat_mcp::SERVER): { "type": "sdk", "name": yaat_mcp::SERVER } } });
        let mut a: Vec<String> = [
            "-p",
            "--input-format", "stream-json",
            "--output-format", "stream-json",
            "--verbose",
            // Text as it streams, so replies grow instead of popping in.
            "--include-partial-messages",
            "--permission-prompt-tool", "stdio",
        ]
        .map(String::from)
        .into();
        a.extend(["--mcp-config".into(), mcp.to_string()]);
        let disallowed = if aliases { tools::DISALLOWED } else { tools::DISALLOWED_WITHOUT_ALIASES };
        a.extend(["--disallowedTools".into(), disallowed.into()]);
        a.extend(["--allowedTools".into(), tools::ALLOWED.into()]);
        if let Some(m) = &self.model {
            a.extend(["--model".into(), m.clone()]);
        }
        if let Some(m) = &self.permission_mode {
            a.extend(["--permission-mode".into(), m.clone()]);
        }
        if let Some(e) = &self.effort {
            a.extend(["--effort".into(), e.clone()]);
        }
        if let Some(r) = &self.resume {
            a.push(format!("--resume={r}"));
        }
        a.extend(self.extra_args.iter().cloned());
        a
    }
}

/// The models Claude Code offers, from an `initialize` with no session
/// behind it (nothing is saved). Takes about a second.
pub fn models(program: &std::path::Path) -> anyhow::Result<Vec<ModelChoice>> {
    // Outside any project, with the user's settings only: a project's
    // settings can declare hooks, and only starting an agent there should
    // run them.
    let dir = crate::private_dir().ok_or_else(|| anyhow!("no private directory to ask Claude Code from"))?;
    let mut child = Command::new(program)
        .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .args(["--setting-sources", "user"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot start {}", program.display()))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    writeln!(stdin, "{}", json!({ "type": "control_request", "request_id": "models", "request": { "subtype": "initialize" } }))?;
    let reply = BufReader::new(child.stdout.take().expect("piped stdout"))
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        .find(|m| m["type"] == "control_response");
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let reply = reply.ok_or_else(|| anyhow!("{} gave no models", program.display()))?;
    Ok(protocol::models(&reply["response"]["response"]))
}

/// What a control request we sent is waiting for.
enum Pending {
    Init,
    Usage,
    Context,
    Mode,
    /// `get_settings`, read for the effort in use.
    Settings,
    Model(String),
    Ack(&'static str),
}

/// What an open permission request needs for its answer.
struct OpenRequest {
    /// Echoed back on a plain allow.
    input: Value,
    /// `permission_suggestions`, sent back as `updatedPermissions` on "always".
    suggestions: Value,
}

#[derive(Default)]
struct State {
    /// A turn is running (prompt sent, `result` not yet seen).
    busy: bool,
    /// Live background tasks, from `background_tasks_changed`.
    background: usize,
    shutdown_requested: bool,
}

/// Yaat's MCP server as this session reaches it.
struct Mcp {
    server: yaat_mcp::Server,
    session: yaat_mcp::Session,
}

struct Inner {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    state: Mutex<State>,
    pending: Mutex<HashMap<String, Pending>>,
    permission_requests: Mutex<HashMap<String, OpenRequest>>,
    next_id: AtomicU64,
    events: Sender<AgentEvent>,
}

/// A running Claude Code session. Cheap to clone; all clones drive the same process.
#[derive(Clone)]
pub struct ClaudeSession {
    inner: Arc<Inner>,
}

impl ClaudeSession {
    /// Starts `claude` and returns the session and its event stream. The
    /// stream ends after `AgentEvent::Exited`.
    pub fn spawn(config: ClaudeConfig) -> anyhow::Result<(Self, Receiver<AgentEvent>)> {
        let aliases = config.has_tool_aliases();
        let mut child = Command::new(&config.program)
            .args(config.args(aliases))
            .current_dir(&config.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("cannot start {}", config.program.display()))?;
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (tx, rx) = async_channel::unbounded();
        let session = Self {
            inner: Arc::new(Inner {
                stdin: Mutex::new(child.stdin.take()),
                child: Mutex::new(child),
                state: Mutex::new(State::default()),
                pending: Mutex::new(HashMap::new()),
                permission_requests: Mutex::new(HashMap::new()),
                next_id: AtomicU64::new(1),
                events: tx,
            }),
        };

        let mut init = json!({ "subtype": "initialize", "sdkMcpServers": [yaat_mcp::SERVER] });
        if aliases {
            init["toolAliases"] = tools::ALIASES.iter().map(|(from, to)| (from.to_string(), json!(to))).collect();
        }
        session.request(Pending::Init, init)?;
        // The effort comes from flags and several settings files; ask which won.
        session.request(Pending::Settings, json!({ "subtype": "get_settings" }))?;

        let mut own = yaat_mcp::Tools::new();
        let editor = session.clone();
        tools::register(&mut own, move |edit| editor.emit(AgentEvent::FileEdited(edit)));
        let mcp = Mcp {
            server: yaat_mcp::Server::new(vec![Arc::new(own), config.tools.clone()]),
            session: yaat_mcp::Session { token: config.token.clone(), root: config.cwd.clone() },
        };
        let reader = session.clone();
        std::thread::Builder::new().name("claude-stdout".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(&line) {
                    Ok(msg) => reader.on_message(&msg, &mcp),
                    Err(_) => reader.emit(AgentEvent::Log(line)),
                }
            }
            reader.inner.stdin.lock().unwrap().take();
            let code = reader.inner.child.lock().unwrap().wait().ok().and_then(|s| s.code());
            reader.emit(AgentEvent::Exited { code });
            reader.inner.events.close();
        })?;

        let logger = session.clone();
        std::thread::Builder::new().name("claude-stderr".into()).spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                logger.emit(AgentEvent::Log(line));
            }
        })?;

        Ok((session, rx))
    }

    fn emit(&self, e: AgentEvent) {
        let _ = self.inner.events.try_send(e);
    }

    fn write(&self, v: &Value) -> anyhow::Result<()> {
        let mut guard = self.inner.stdin.lock().unwrap();
        let stdin = guard.as_mut().ok_or_else(|| anyhow!("the Claude session has ended"))?;
        writeln!(stdin, "{v}")?;
        stdin.flush()?;
        Ok(())
    }

    fn request(&self, kind: Pending, request: Value) -> anyhow::Result<()> {
        let id = format!("yaat-{}", self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        self.inner.pending.lock().unwrap().insert(id.clone(), kind);
        self.write(&json!({ "type": "control_request", "request_id": id, "request": request }))
    }

    fn reply(&self, request_id: &Value, response: Value) {
        let _ = self.write(&json!({ "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response } }));
    }

    fn reply_error(&self, request_id: &Value, error: String) {
        let _ = self.write(&json!({ "type": "control_response",
            "response": { "subtype": "error", "request_id": request_id, "error": error } }));
    }

    fn on_message(&self, m: &Value, mcp: &Mcp) {
        match m["type"].as_str().unwrap_or("") {
            "control_request" => self.on_control_request(m, mcp),
            "control_response" => self.on_control_response(&m["response"]),
            "control_cancel_request" => {
                let id = m["request_id"].as_str().unwrap_or("").to_string();
                self.inner.permission_requests.lock().unwrap().remove(&id);
                self.emit(AgentEvent::PermissionCancelled { request_id: id });
            }
            _ => {
                for e in protocol::to_events(m) {
                    match &e {
                        AgentEvent::TurnFinished(_) => self.inner.state.lock().unwrap().busy = false,
                        AgentEvent::BackgroundTasks(t) => self.inner.state.lock().unwrap().background = t.len(),
                        _ => {}
                    }
                    self.emit(e);
                }
                self.close_if_done();
            }
        }
    }

    fn on_control_request(&self, m: &Value, mcp: &Mcp) {
        let id = &m["request_id"];
        let r = &m["request"];
        match r["subtype"].as_str().unwrap_or("") {
            "can_use_tool" => {
                let request_id = id.as_str().unwrap_or("").to_string();
                let opt = |k: &str| r[k].as_str().map(str::to_string);
                let suggestions = r["permission_suggestions"].clone();
                let always = protocol::suggestion_labels(&suggestions);
                self.inner
                    .permission_requests
                    .lock()
                    .unwrap()
                    .insert(request_id.clone(), OpenRequest { input: r["input"].clone(), suggestions });
                self.emit(AgentEvent::PermissionRequest(PermissionRequest {
                    always,
                    request_id,
                    tool_name: opt("tool_name").unwrap_or_default(),
                    input: r["input"].clone(),
                    tool_use_id: opt("tool_use_id"),
                    agent_id: opt("agent_id"),
                    title: opt("title"),
                    description: opt("description"),
                    reason: opt("decision_reason"),
                }));
            }
            "mcp_message" if r["server_name"] == yaat_mcp::SERVER => {
                let (me, request_id) = (self.clone(), id.clone());
                let respond = move |reply| me.reply(&request_id, json!({ "mcp_response": reply }));
                if !mcp.server.handle(&r["message"], &mcp.session, respond) {
                    // Notifications get an empty acknowledgement, as the Agent SDK does.
                    self.reply(id, json!({ "mcp_response": { "jsonrpc": "2.0", "result": {}, "id": 0 } }));
                }
            }
            other => self.reply_error(id, format!("Yaat does not handle {other}")),
        }
    }

    fn on_control_response(&self, r: &Value) {
        let id = r["request_id"].as_str().unwrap_or("");
        let Some(kind) = self.inner.pending.lock().unwrap().remove(id) else { return };
        if r["subtype"] == "error" {
            let what = match kind {
                Pending::Init => "initialize",
                Pending::Usage => "get_usage",
                Pending::Context => "get_context_usage",
                Pending::Mode => "set_permission_mode",
                Pending::Settings => "get_settings",
                Pending::Model(_) => "set_model",
                Pending::Ack(name) => name,
            };
            self.emit(AgentEvent::Log(format!("{what} failed: {}", r["error"])));
            return;
        }
        match kind {
            Pending::Usage => self.emit(AgentEvent::PlanUsage(protocol::plan_usage(&r["response"]))),
            Pending::Context => self.emit(protocol::context_usage(&r["response"])),
            Pending::Mode => {
                if let Some(mode) = r["response"]["mode"].as_str() {
                    self.emit(AgentEvent::PermissionMode(mode.into()));
                }
            }
            Pending::Settings => {
                if let Some(effort) = r["response"]["applied"]["effort"].as_str() {
                    self.emit(AgentEvent::Effort(effort.into()));
                }
            }
            Pending::Init => self.emit(AgentEvent::Commands(protocol::commands(&r["response"]))),
            // Answered with the model the alias stands for, as sessions name it.
            Pending::Model(model) => {
                let model = r["response"]["model"].as_str().map(str::to_string).unwrap_or(model);
                self.emit(AgentEvent::Model(model));
            }
            Pending::Ack(_) => {}
        }
    }

    /// Closing stdin ends the process; doing it while background tasks run
    /// kills their pending permission requests, so wait for them.
    fn close_if_done(&self) {
        let s = self.inner.state.lock().unwrap();
        if s.shutdown_requested && !s.busy && s.background == 0 {
            drop(s);
            self.inner.stdin.lock().unwrap().take();
        }
    }
}

impl AgentSession for ClaudeSession {
    fn prompt(&self, text: &str, attachments: &[Attachment]) -> anyhow::Result<()> {
        self.inner.state.lock().unwrap().busy = true;
        self.write(&json!({
            "type": "user",
            "message": { "role": "user", "content": protocol::user_content(text, attachments) },
            "parent_tool_use_id": null,
            "session_id": ""
        }))
    }

    fn respond_permission(&self, request_id: &str, decision: PermissionDecision) -> anyhow::Result<()> {
        let open = self.inner.permission_requests.lock().unwrap().remove(request_id);
        let (input, suggestions) = open.map(|o| (o.input, o.suggestions)).unwrap_or((json!({}), Value::Null));
        let response = match decision {
            PermissionDecision::Allow { updated_input, always } => {
                let mut r = json!({ "behavior": "allow", "updatedInput": updated_input.unwrap_or(input) });
                // Claude Code saves these rules itself (e.g. to .claude/settings.local.json).
                if always && suggestions.is_array() {
                    r["updatedPermissions"] = suggestions;
                }
                r
            }
            PermissionDecision::Deny { message } => json!({ "behavior": "deny", "message": message }),
        };
        self.write(&json!({ "type": "control_response",
            "response": { "subtype": "success", "request_id": request_id, "response": response } }))
    }

    fn set_permission_mode(&self, mode: &str) -> anyhow::Result<()> {
        self.request(Pending::Mode, json!({ "subtype": "set_permission_mode", "mode": mode }))
    }

    /// Claude Code takes the level as a flag setting for the rest of the
    /// session; `get_settings` then reports the level actually applied.
    fn set_effort(&self, level: &str) -> anyhow::Result<()> {
        self.request(
            Pending::Ack("apply_flag_settings"),
            json!({ "subtype": "apply_flag_settings", "settings": { "effortLevel": level } }),
        )?;
        self.request(Pending::Settings, json!({ "subtype": "get_settings" }))
    }

    fn set_model(&self, model: &str) -> anyhow::Result<()> {
        self.request(Pending::Model(model.into()), json!({ "subtype": "set_model", "model": model }))
    }

    fn interrupt(&self) -> anyhow::Result<()> {
        self.request(Pending::Ack("interrupt"), json!({ "subtype": "interrupt" }))
    }

    fn stop_task(&self, task_id: &str) -> anyhow::Result<()> {
        self.request(Pending::Ack("stop_task"), json!({ "subtype": "stop_task", "task_id": task_id }))
    }

    fn request_usage(&self) -> anyhow::Result<()> {
        self.request(Pending::Usage, json!({ "subtype": "get_usage", "skip_behaviors": true }))
    }

    fn request_context_usage(&self) -> anyhow::Result<()> {
        self.request(Pending::Context, json!({ "subtype": "get_context_usage", "detail": "summary" }))
    }

    fn shutdown(&self) {
        self.inner.state.lock().unwrap().shutdown_requested = true;
        self.close_if_done();
    }

    fn kill(&self) {
        self.inner.stdin.lock().unwrap().take();
        let _ = self.inner.child.lock().unwrap().kill();
    }
}
