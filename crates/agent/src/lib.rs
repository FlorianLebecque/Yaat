//! Yaat's agent interface and its backends. Nothing here depends on GPUI:
//! a session runs its process on threads and hands events over an
//! `async_channel`, which any executor can await.
//!
//! Decisions: Stele `project/scroll/architecture/agents-over-acp` and
//! `project/scroll/architecture/agent-edits-are-reviewed-proposals`.

pub mod acp;
pub mod claude;
mod events;

pub use events::*;

/// A past session, to list and reopen.
#[derive(Debug, Clone)]
pub struct StoredSession {
    pub id: String,
    /// The first prompt.
    pub title: String,
    pub modified: std::time::SystemTime,
}

/// One running agent session, whatever the backend.
pub trait AgentSession: Send + Sync {
    /// Send a user message, with files. Allowed while a turn runs; it is queued.
    fn prompt(&self, text: &str, attachments: &[Attachment]) -> anyhow::Result<()>;
    fn respond_permission(&self, request_id: &str, decision: PermissionDecision) -> anyhow::Result<()>;
    /// Switch the permission mode; confirmed by `AgentEvent::PermissionMode`.
    fn set_permission_mode(&self, mode: &str) -> anyhow::Result<()>;
    /// Switch the thinking effort (`low`, `medium`, `high`, `xhigh`, `max`)
    /// for the rest of the session; confirmed by `AgentEvent::Effort`.
    fn set_effort(&self, level: &str) -> anyhow::Result<()>;
    /// Switch the model (a `ModelChoice::id` of this backend); confirmed by
    /// `AgentEvent::Model`.
    fn set_model(&self, model: &str) -> anyhow::Result<()>;
    /// Stop the current turn.
    fn interrupt(&self) -> anyhow::Result<()>;
    /// Stop one background task (subagent, background command).
    fn stop_task(&self, task_id: &str) -> anyhow::Result<()>;
    /// Ask for plan limits and session cost; answered by `AgentEvent::PlanUsage`.
    fn request_usage(&self) -> anyhow::Result<()>;
    /// Answered by `AgentEvent::ContextUsage`.
    fn request_context_usage(&self) -> anyhow::Result<()>;
    /// End the session once no background task is left.
    fn shutdown(&self);
    /// End the session now.
    fn kill(&self);
}
