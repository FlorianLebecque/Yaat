//! ACP backend: any agent speaking the Agent Client Protocol (JSON-RPC over
//! stdio), one child per session. OpenCode is `opencode acp`.
//!
//! Hand-rolled on threads like the Claude backend, carrying only the messages
//! Yaat uses. Decision: Stele `project/scroll/architecture/agents-over-acp`.

mod history;
mod protocol;

pub use history::opencode_sessions;

use protocol::Config;

use std::{
    collections::{HashMap, VecDeque},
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

use crate::{AgentEvent, AgentSession, Attachment, FileEdit, ModelChoice, PermissionDecision, SessionInfo};

/// How to start an ACP agent session.
#[derive(Debug, Clone)]
pub struct AcpConfig {
    /// Project root; the agent's working directory.
    pub cwd: PathBuf,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// A model id from the agent's model option (`opencode/big-pickle`).
    pub model: Option<String>,
    /// OpenCode's `build` or `plan`.
    pub mode: Option<String>,
    pub effort: Option<String>,
    /// A stored session to reopen: its history replays (`session/load`)
    /// before any prompt.
    pub load: Option<String>,
    /// MCP servers the agent starts for the session (Yaat's, `yaat mcp`).
    pub mcp_servers: Vec<McpServer>,
}

/// An MCP server an ACP agent starts as a process, talking over its stdio.
#[derive(Debug, Clone, PartialEq)]
pub struct McpServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
}

impl McpServer {
    /// As `session/new` takes it.
    fn to_json(&self) -> Value {
        json!({ "name": self.name, "command": self.command, "args": self.args, "env": [] })
    }
}

impl AcpConfig {
    pub fn opencode(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            program: "opencode".into(),
            args: vec!["acp".into()],
            model: None,
            mode: None,
            effort: None,
            load: None,
            mcp_servers: Vec::new(),
        }
    }
}

/// The models OpenCode offers (every provider set up for the user), without
/// opening a session, and outside any project (a project's config can
/// declare plugins). Takes about a second.
pub fn opencode_models() -> anyhow::Result<Vec<ModelChoice>> {
    let out = history::opencode(&["models", "--verbose"]).ok_or_else(|| anyhow!("opencode models failed"))?;
    Ok(protocol::opencode_models(&out))
}

/// Files past this are not snapshot, so their edits are not reviewed.
const SNAPSHOT_LIMIT: u64 = 8 << 20;

/// A file's text: `Some(None)` when there is no file, `None` when it cannot
/// be told (not a regular file, too large, not UTF-8, unreadable). Telling
/// the two apart matters: a review reverts an edit to a file that was not
/// there by deleting it.
fn text_file(path: &std::path::Path) -> Option<Option<String>> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
        Ok(m) if m.is_file() && m.len() <= SNAPSHOT_LIMIT => std::fs::read_to_string(path).ok().map(Some),
        _ => None,
    }
}

/// What a request we sent is waiting for.
enum Pending {
    Init,
    NewSession,
    LoadSession,
    Prompt,
    /// `session/set_config_option`, answered with every option's new value.
    /// `start`: an option asked for at the session's start, which prompts wait for.
    Config { id: String, start: bool },
}

#[derive(Default)]
struct State {
    session_id: Option<String>,
    /// Prompts not sent yet: ACP runs one turn at a time.
    queue: VecDeque<Value>,
    /// A `session/prompt` is waiting for its result.
    busy: bool,
    shutdown_requested: bool,
    /// Start options not yet acknowledged: prompts wait for them, so none
    /// runs in a mode other than the one chosen.
    starting: usize,
    /// A stored session's history is replaying: no prompt goes out, and its
    /// edits are history, not changes to review.
    loading: bool,
    mapper: protocol::Mapper,
    /// The last `ContextUsage`, re-sent on `request_context_usage`.
    context: Option<AgentEvent>,
    config: Config,
    /// Permission requests waiting for the user: the agent's request id and
    /// the options to answer with.
    permissions: HashMap<String, (Value, protocol::PermissionOptions)>,
    /// Reads and writes under way, by tool call: the agent writes files
    /// itself, so Yaat works out what each write changed.
    files: HashMap<String, FileCall>,
    /// Each file as the agent last read or wrote it.
    seen: HashMap<PathBuf, String>,
}

struct FileCall {
    name: String,
    input: Value,
    path: PathBuf,
    /// The file when the call started; `None` when it was not there.
    snapshot: Option<String>,
}

struct Inner {
    stdin: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    state: Mutex<State>,
    pending: Mutex<HashMap<u64, Pending>>,
    next_id: AtomicU64,
    events: Sender<AgentEvent>,
    cwd: PathBuf,
    /// Config options to set once the session opens, by option id.
    start: Vec<(&'static str, String)>,
    load: Option<String>,
    /// `session/new`'s and `session/load`'s `mcpServers`.
    mcp_servers: Value,
}

/// A running ACP session. Cheap to clone; all clones drive the same process.
#[derive(Clone)]
pub struct AcpSession {
    inner: Arc<Inner>,
}

impl AcpSession {
    /// Starts the agent and opens a session; prompts sent before it is open
    /// wait for it. The stream ends after `AgentEvent::Exited`.
    pub fn spawn(config: AcpConfig) -> anyhow::Result<(Self, Receiver<AgentEvent>)> {
        let mut child = Command::new(&config.program)
            .args(&config.args)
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
                next_id: AtomicU64::new(1),
                events: tx,
                cwd: config.cwd.clone(),
                start: [("model", &config.model), ("mode", &config.mode), ("effort", &config.effort)]
                    .into_iter()
                    .filter_map(|(id, v)| Some((id, v.clone()?)))
                    .collect(),
                load: config.load.clone(),
                mcp_servers: config.mcp_servers.iter().map(McpServer::to_json).collect(),
            }),
        };

        // The agent writes files itself: no client file system or terminal.
        session.request(Pending::Init, "initialize", json!({
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
            "clientInfo": { "name": "yaat", "version": env!("CARGO_PKG_VERSION") },
        }))?;

        let reader = session.clone();
        std::thread::Builder::new()
            .name("acp-stdout".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    if line.trim().is_empty() {
                        continue;
                    }
                    match serde_json::from_str::<Value>(&line) {
                        Ok(msg) => reader.on_message(&msg),
                        Err(_) => reader.emit(AgentEvent::Log(line)),
                    }
                }
                reader.inner.stdin.lock().unwrap().take();
                let code = reader
                    .inner
                    .child
                    .lock()
                    .unwrap()
                    .wait()
                    .ok()
                    .and_then(|s| s.code());
                reader.emit(AgentEvent::Exited { code });
                reader.inner.events.close();
            })?;

        let logger = session.clone();
        std::thread::Builder::new()
            .name("acp-stderr".into())
            .spawn(move || {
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
        let stdin = guard
            .as_mut()
            .ok_or_else(|| anyhow!("the agent session has ended"))?;
        writeln!(stdin, "{v}")?;
        stdin.flush()?;
        Ok(())
    }

    fn request(&self, kind: Pending, method: &str, params: Value) -> anyhow::Result<()> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner.pending.lock().unwrap().insert(id, kind);
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
    }

    fn session_id(&self) -> anyhow::Result<String> {
        self.inner
            .state
            .lock()
            .unwrap()
            .session_id
            .clone()
            .ok_or_else(|| anyhow!("the agent session is not open yet"))
    }

    fn set_option(&self, id: &str, value: &str, start: bool) -> anyhow::Result<()> {
        let session_id = self.session_id()?;
        self.request(
            Pending::Config { id: id.to_string(), start },
            "session/set_config_option",
            json!({ "sessionId": session_id, "configId": id, "value": value }),
        )
    }

    fn on_message(&self, m: &Value) {
        match (m.get("id"), m["method"].as_str()) {
            (Some(id), Some(method)) => self.on_request(id, method, &m["params"]),
            (None, Some("session/update")) => {
                let events = self
                    .inner
                    .state
                    .lock()
                    .unwrap()
                    .mapper
                    .update(&m["params"]["update"]);
                for e in events {
                    match &e {
                        AgentEvent::ContextUsage { .. } => self.inner.state.lock().unwrap().context = Some(e.clone()),
                        AgentEvent::ToolCall { id, name, input, .. }
                            if matches!(name.as_str(), "Read" | "Edit" | "Write") && !self.inner.state.lock().unwrap().loading =>
                        {
                            if let Some(path) = input["file_path"].as_str()
                                && let Some(snapshot) = text_file(&self.inner.cwd.join(path))
                            {
                                let path = self.inner.cwd.join(path);
                                let call = FileCall { name: name.clone(), input: input.clone(), path, snapshot };
                                self.inner.state.lock().unwrap().files.insert(id.clone(), call);
                            }
                        }
                        AgentEvent::ToolResult { tool_use_id, is_error: false, .. } => {
                            let call = self.inner.state.lock().unwrap().files.remove(tool_use_id);
                            if let Some(c) = call
                                && let Some(Some(after)) = text_file(&c.path)
                            {
                                let mut s = self.inner.state.lock().unwrap();
                                let seen = s.seen.insert(c.path.clone(), after.clone());
                                drop(s);
                                if c.name != "Read"
                                    && let Some(before) =
                                        protocol::baseline(&c.name, &c.input, &after, c.snapshot.as_deref(), seen.as_deref())
                                    && before.as_deref() != Some(after.as_str())
                                {
                                    self.emit(e.clone());
                                    let edit = FileEdit { path: c.path, before, after, tool_use_id: Some(tool_use_id.clone()) };
                                    self.emit(AgentEvent::FileEdited(edit));
                                    continue;
                                }
                            }
                        }
                        _ => {}
                    }
                    self.emit(e);
                }
            }
            (Some(id), None) => self.on_response(id.as_u64().unwrap_or(0), m),
            _ => self.emit(AgentEvent::Other(m.clone())),
        }
    }

    /// A request from the agent.
    fn on_request(&self, id: &Value, method: &str, params: &Value) {
        if method == "session/request_permission" {
            let request_id = id.to_string();
            let (request, options) = protocol::permission(request_id.clone(), params);
            self.inner.state.lock().unwrap().permissions.insert(request_id, (id.clone(), options));
            self.emit(AgentEvent::PermissionRequest(request));
        } else {
            let _ = self.write(&json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("Yaat does not handle {method}") } }));
        }
    }

    /// Withdraws the permission requests still open, as ACP asks when a turn
    /// is cancelled or ends.
    fn cancel_permissions(&self) {
        let open: Vec<_> = self.inner.state.lock().unwrap().permissions.drain().collect();
        for (request_id, (id, _)) in open {
            let _ = self.write(&json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": { "outcome": "cancelled" } } }));
            self.emit(AgentEvent::PermissionCancelled { request_id });
        }
    }

    fn on_response(&self, id: u64, m: &Value) {
        let Some(kind) = self.inner.pending.lock().unwrap().remove(&id) else {
            return;
        };
        let error = m.get("error");
        match kind {
            Pending::Prompt => {
                self.cancel_permissions();
                self.inner.state.lock().unwrap().files.clear();
                let events = self
                    .inner
                    .state
                    .lock()
                    .unwrap()
                    .mapper
                    .finish(error.map_or(Ok(&m["result"]), Err));
                for e in events {
                    self.emit(e);
                }
                self.inner.state.lock().unwrap().busy = false;
                self.pump();
            }
            _ if error.is_some() => {
                let what = match kind {
                    Pending::Init => "initialize",
                    Pending::NewSession => "session/new",
                    Pending::LoadSession => "session/load",
                    Pending::Config { .. } => "session/set_config_option",
                    Pending::Prompt => unreachable!(),
                };
                if let Pending::Config { id, start } = &kind {
                    self.option_failed(id, *start);
                }
                // The stored session is gone: a new one instead.
                if let Pending::LoadSession = kind {
                    {
                        let mut s = self.inner.state.lock().unwrap();
                        s.loading = false;
                        s.session_id = None;
                    }
                    self.new_session();
                }
                self.emit(AgentEvent::Log(format!(
                    "{what} failed: {}",
                    error.unwrap()
                )));
            }
            Pending::Init => match &self.inner.load {
                Some(id) => {
                    {
                        let mut s = self.inner.state.lock().unwrap();
                        s.loading = true;
                        s.session_id = Some(id.clone());
                    }
                    let cwd = self.inner.cwd.display().to_string();
                    let params = json!({ "sessionId": id, "cwd": cwd, "mcpServers": self.inner.mcp_servers });
                    if let Err(e) = self.request(Pending::LoadSession, "session/load", params) {
                        self.emit(AgentEvent::Log(format!("session/load failed: {e}")));
                    }
                }
                None => self.new_session(),
            },
            Pending::NewSession => {
                let r = &m["result"];
                self.inner.state.lock().unwrap().session_id = r["sessionId"].as_str().map(str::to_string);
                self.opened(r);
            }
            Pending::LoadSession => {
                let events = {
                    let mut s = self.inner.state.lock().unwrap();
                    s.loading = false;
                    s.mapper.flush_all()
                };
                for e in events {
                    self.emit(e);
                }
                self.opened(&m["result"]);
            }
            Pending::Config { start, .. } => {
                if start {
                    self.inner.state.lock().unwrap().starting -= 1;
                }
                self.configured(&m["result"]["configOptions"]);
                self.pump();
            }
        }
    }

    fn new_session(&self) {
        let cwd = self.inner.cwd.display().to_string();
        if let Err(e) = self.request(Pending::NewSession, "session/new", json!({ "cwd": cwd, "mcpServers": self.inner.mcp_servers })) {
            self.emit(AgentEvent::Log(format!("session/new failed: {e}")));
        }
    }

    /// The session is open (new, or reopened and replayed): sets the
    /// starting options, then lets prompts go.
    fn opened(&self, r: &Value) {
        {
            self.inner.state.lock().unwrap().starting = self.inner.start.len();
        }
        // Reported once the options are set; sent before any prompt.
        if self.inner.start.is_empty() {
            self.configured(&r["configOptions"]);
        }
        for (id, value) in &self.inner.start {
            if self.set_option(id, value, true).is_err() {
                self.option_failed(id, true);
            }
        }
        self.pump();
    }

    /// An option was not set. The mode decides what the agent may do: when
    /// the starting one fails, the prompts waiting for it are dropped rather
    /// than run in another; later, the mode in force is reported back.
    fn option_failed(&self, id: &str, start: bool) {
        let mode = {
            let mut s = self.inner.state.lock().unwrap();
            if start {
                s.starting = s.starting.saturating_sub(1);
            }
            s.config.mode.clone()
        };
        if id != "mode" {
            self.pump();
            return;
        }
        if start {
            let dropped = std::mem::take(&mut self.inner.state.lock().unwrap().queue);
            if !dropped.is_empty() {
                self.emit(AgentEvent::TurnFinished(crate::TurnResult {
                    subtype: "error_mode".into(),
                    is_error: true,
                    text: Some("The agent could not switch to the chosen mode; the prompt was not sent.".into()),
                    ..Default::default()
                }));
            }
        }
        if let Some(mode) = mode {
            self.emit(AgentEvent::PermissionMode(mode));
        }
        self.pump();
    }

    /// Takes the agent's config options and reports the session with them.
    fn configured(&self, options: &Value) {
        let config = Config::read(options);
        let (session_id, before) = {
            let mut s = self.inner.state.lock().unwrap();
            (s.session_id.clone().unwrap_or_default(), std::mem::replace(&mut s.config, config.clone()))
        };
        if before == Config::default() {
            self.emit(AgentEvent::SessionInfo(SessionInfo {
                session_id,
                model: config.model.clone().unwrap_or_default(),
                permission_mode: config.mode.clone().unwrap_or_default(),
                ..Default::default()
            }));
        } else if let Some(model) = config.model.clone().filter(|m| before.model.as_ref() != Some(m)) {
            self.emit(AgentEvent::Model(model));
        }
        for e in config.events() {
            self.emit(e);
        }
    }

    /// Sends the next queued prompt once the session is open and idle, or
    /// ends the process when shutting down with nothing left.
    fn pump(&self) {
        let mut s = self.inner.state.lock().unwrap();
        if s.busy || s.starting > 0 || s.loading {
            return;
        }
        let Some(session_id) = s.session_id.clone() else {
            return;
        };
        match s.queue.pop_front() {
            Some(prompt) => {
                s.busy = true;
                drop(s);
                if let Err(e) = self.request(
                    Pending::Prompt,
                    "session/prompt",
                    json!({ "sessionId": session_id, "prompt": prompt }),
                ) {
                    self.inner.state.lock().unwrap().busy = false;
                    self.emit(AgentEvent::Log(format!("session/prompt failed: {e}")));
                }
            }
            None if s.shutdown_requested => {
                drop(s);
                self.inner.stdin.lock().unwrap().take();
            }
            None => {}
        }
    }
}

impl AgentSession for AcpSession {
    fn prompt(&self, text: &str, attachments: &[Attachment]) -> anyhow::Result<()> {
        self.inner
            .state
            .lock()
            .unwrap()
            .queue
            .push_back(protocol::prompt_blocks(text, attachments));
        self.pump();
        Ok(())
    }

    /// ACP answers with one of the request's options; edited input has no
    /// place in it, so it is dropped.
    fn respond_permission(&self, request_id: &str, decision: PermissionDecision) -> anyhow::Result<()> {
        let (id, o) = self
            .inner
            .state
            .lock()
            .unwrap()
            .permissions
            .remove(request_id)
            .ok_or_else(|| anyhow!("no open permission request {request_id}"))?;
        let option = match decision {
            PermissionDecision::Allow { always: true, .. } => o.allow_always.or(o.allow_once),
            PermissionDecision::Allow { .. } => o.allow_once.or(o.allow_always),
            PermissionDecision::Deny { .. } => o.reject,
        };
        let outcome = match option {
            Some(id) => json!({ "outcome": "selected", "optionId": id }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.write(&json!({ "jsonrpc": "2.0", "id": id, "result": { "outcome": outcome } }))
    }

    /// OpenCode's `build` and `plan`.
    fn set_permission_mode(&self, mode: &str) -> anyhow::Result<()> {
        self.set_option("mode", mode, false)
    }

    fn set_effort(&self, level: &str) -> anyhow::Result<()> {
        self.set_option("effort", level, false)
    }

    fn set_model(&self, model: &str) -> anyhow::Result<()> {
        self.set_option("model", model, false)
    }

    fn interrupt(&self) -> anyhow::Result<()> {
        let session_id = self.session_id()?;
        self.inner.state.lock().unwrap().queue.clear();
        self.cancel_permissions();
        self.write(&json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session_id } }))
    }

    /// ACP has no background tasks to stop.
    fn stop_task(&self, _task_id: &str) -> anyhow::Result<()> {
        Ok(())
    }

    /// ACP reports no plan limits.
    fn request_usage(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn request_context_usage(&self) -> anyhow::Result<()> {
        if let Some(e) = self.inner.state.lock().unwrap().context.clone() {
            self.emit(e);
        }
        Ok(())
    }

    fn shutdown(&self) {
        self.inner.state.lock().unwrap().shutdown_requested = true;
        self.pump();
    }

    fn kill(&self) {
        self.inner.stdin.lock().unwrap().take();
        let _ = self.inner.child.lock().unwrap().kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_files_differ_from_unreadable_ones() {
        let dir = std::env::temp_dir().join(format!("yaat-acp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "hi").unwrap();
        std::fs::write(dir.join("b.bin"), [0xff, 0xfe]).unwrap();
        assert_eq!(text_file(&dir.join("a.txt")), Some(Some("hi".into())));
        assert_eq!(text_file(&dir.join("none.txt")), Some(None));
        assert_eq!(text_file(&dir.join("b.bin")), None);
        assert_eq!(text_file(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
