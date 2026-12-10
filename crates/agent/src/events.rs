//! What an agent session reports to Yaat. Every backend produces these.

use std::path::PathBuf;

use serde_json::Value;

/// One event from an agent session, in arrival order.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentEvent {
    /// Session metadata. Claude re-sends it at the start of every turn.
    SessionInfo(SessionInfo),
    /// A prompt of a reopened session's history, as it replays.
    UserPrompt { text: String, images: Vec<Image> },
    /// Assistant text. `parent` is the tool-use id of the subagent that wrote
    /// it, `None` on the main thread.
    Text { text: String, parent: Option<String> },
    /// A piece of assistant text as it streams. The pieces of one block come
    /// in order, then a `Text` with the whole block.
    TextDelta { text: String, parent: Option<String> },
    /// The model is thinking (content is not shown).
    Thinking { parent: Option<String> },
    ToolCall { id: String, name: String, input: Value, parent: Option<String> },
    /// `images`: those the tool returned (a screenshot, `Read` on an image).
    ToolResult { tool_use_id: String, output: String, images: Vec<Image>, is_error: bool, parent: Option<String> },
    /// A tool call waits for the user. Answer with `AgentSession::respond_permission`.
    PermissionRequest(PermissionRequest),
    /// The agent withdrew a permission request (e.g. its turn was interrupted).
    PermissionCancelled { request_id: String },
    /// The permission mode changed (`default`, `auto`, `plan`, ...): by
    /// `AgentSession::set_permission_mode`, or by the agent itself.
    PermissionMode(String),
    /// The effort level in use (`low` … `max`): reported once the session
    /// starts, and again after `AgentSession::set_effort`.
    Effort(String),
    /// The model in use changed, after `AgentSession::set_model`.
    Model(String),
    /// The agent wrote a file through Yaat's tools; it is already on disk.
    FileEdited(FileEdit),
    /// A turn ended. Background work can start further turns on its own.
    TurnFinished(TurnResult),
    TaskStarted(TaskStarted),
    TaskProgress(TaskProgress),
    TaskFinished(TaskFinished),
    /// The full set of live background tasks; replaces the previous set.
    BackgroundTasks(Vec<TaskInfo>),
    /// Plan limit windows, pushed before API calls.
    RateLimits(RateLimits),
    /// Answer to `AgentSession::request_usage`.
    PlanUsage(PlanUsage),
    /// Answer to `AgentSession::request_context_usage`.
    ContextUsage { total_tokens: u64, max_tokens: u64, percent: f64 },
    /// The slash commands the session takes as prompts (`/name args`),
    /// known as soon as it starts, before any prompt.
    Commands(Vec<SlashCommand>),
    /// The tokens of one model request, from its assistant message.
    Usage { usage: TokenUsage, parent: Option<String> },
    /// The conversation was summarised to free context: `trigger` is `auto`
    /// or `manual`, `pre_tokens` the context before.
    Compacted { trigger: String, pre_tokens: u64 },
    /// A transient state such as "compacting"; `None` when it ends.
    Status(Option<String>),
    /// A line the agent process wrote to stderr.
    Log(String),
    /// A message this crate does not map yet, kept whole.
    Other(Value),
    /// The agent process ended.
    Exited { code: Option<i32> },
}

/// A file sent with a prompt (pasted or dropped on it).
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    /// What the user sees: the file name, or "Pasted image".
    pub name: String,
    pub content: AttachmentContent,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AttachmentContent {
    Image(Image),
    Pdf(Vec<u8>),
    Text(String),
}

/// An image in a message: encoded bytes, `media_type` such as `image/png`.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub media_type: String,
    pub data: Vec<u8>,
}

impl Image {
    /// From base64 data, as messages carry it; `None` when it is not base64.
    pub fn from_base64(media_type: &str, data: &str) -> Option<Self> {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        Some(Self { media_type: media_type.to_string(), data: STANDARD.decode(data).ok()? })
    }
}

/// A model an agent backend offers.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelChoice {
    /// What `set_model` takes: an alias (`opus`) or an id (`opencode/big-pickle`).
    pub id: String,
    /// The model an alias stands for (`claude-opus-5-5`), as sessions report it.
    pub resolved: Option<String>,
    pub name: String,
    pub description: String,
    /// The effort levels it takes; empty when it takes none.
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SlashCommand {
    /// Without the slash.
    pub name: String,
    pub description: String,
    /// What it takes after its name, e.g. `[target]`; may be empty.
    pub argument_hint: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SessionInfo {
    pub session_id: String,
    pub model: String,
    pub permission_mode: String,
    pub tools: Vec<String>,
    pub slash_commands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// Pass back to `respond_permission`.
    pub request_id: String,
    pub tool_name: String,
    pub input: Value,
    pub tool_use_id: Option<String>,
    /// Set when a subagent asks.
    pub agent_id: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    /// Why the agent escalated to the user; may hold ANSI escapes.
    pub reason: Option<String>,
    /// The rules an "always allow" would save, readable (`Bash(cargo build:*)`);
    /// empty when the agent offers none.
    pub always: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PermissionDecision {
    /// Allow, optionally with edited input. `always` also saves the request's
    /// `always` rules, so the same call stops asking.
    Allow { updated_input: Option<Value>, always: bool },
    Deny { message: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileEdit {
    pub path: PathBuf,
    /// Content just before this write; `None` when the file was created.
    pub before: Option<String>,
    pub after: String,
    pub tool_use_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnResult {
    /// `success`, `error_max_turns`, `error_during_execution`, ...
    pub subtype: String,
    pub is_error: bool,
    pub text: Option<String>,
    /// Session total so far, in USD at list price.
    pub total_cost_usd: f64,
    pub duration_ms: u64,
    pub num_turns: u64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaskInfo {
    pub task_id: String,
    /// `local_agent`, `local_bash`, `mcp_task`, `remote_agent`.
    pub task_type: String,
    pub description: String,
    /// A subagent's kind (`general-purpose`, `Explore`, ...).
    pub subagent_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaskStarted {
    pub task: TaskInfo,
    pub tool_use_id: Option<String>,
    pub backgrounded: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaskProgress {
    pub task_id: String,
    pub description: String,
    pub last_tool: Option<String>,
    pub total_tokens: Option<u64>,
    pub tool_uses: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TaskFinished {
    pub task_id: String,
    /// `completed`, `failed`, `stopped`.
    pub status: String,
    pub summary: Option<String>,
    pub output_file: Option<PathBuf>,
}

/// One request's input, by how the prompt cache served it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TokenUsage {
    /// Not cached at all.
    pub input: u64,
    /// Read from the cache (warm).
    pub cache_read: u64,
    /// Written to the cache (cold, or new since the last request).
    pub cache_write: u64,
    /// The cache entry written lives an hour (`Some(false)`: five minutes;
    /// `None`: nothing written, the lifetime is unchanged).
    pub ttl_1h: Option<bool>,
}

impl TokenUsage {
    /// The share of the prompt read from the cache, 0 to 1.
    pub fn hit_rate(&self) -> f64 {
        let total = self.input + self.cache_read + self.cache_write;
        if total == 0 { 0. } else { self.cache_read as f64 / total as f64 }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RateLimits {
    pub five_hour: Option<LimitWindow>,
    pub seven_day: Option<LimitWindow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LimitWindow {
    /// 0.0 to 1.0.
    pub utilization: f64,
    /// Unix seconds.
    pub resets_at: Option<i64>,
    /// `allowed`, `allowed_warning`, `rejected`.
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlanUsage {
    /// `pro`, `max`, `team`, `enterprise`; `None` for API-key sessions.
    pub subscription: Option<String>,
    pub limits: Vec<PlanLimit>,
    pub session_cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanLimit {
    /// `session` (5-hour), `weekly_all`, `weekly_scoped`.
    pub kind: String,
    /// Model name for a scoped limit.
    pub scope: Option<String>,
    /// 0 to 100.
    pub percent: f64,
    /// ISO 8601.
    pub resets_at: Option<String>,
    pub severity: String,
}
