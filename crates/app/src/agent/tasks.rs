//! An agent session's tasks (subagents, background commands) as the agent
//! tab tracks them from Claude Code's `task_*` events, and which of them the
//! agent graph stacks into one "N done" card. No GPUI.

use yaat_agent::{TaskFinished, TaskInfo, TaskProgress, TaskStarted};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TaskStatus {
    Running,
    Completed,
    Failed,
    Stopped,
}

/// A subagent or background command, from its `task_*` events.
pub struct Task {
    pub info: TaskInfo,
    /// The tool calls that started it, first the one that created it: for a
    /// subagent, the `parent` of its messages. A finished subagent resumed by
    /// `SendMessage` starts again under that call's id, while its messages
    /// keep the first one; it keeps both.
    pub tool_use_ids: Vec<String>,
    pub status: TaskStatus,
    /// What it is doing now ("Running cargo test").
    pub activity: Option<String>,
    pub tool_uses: Option<u64>,
    pub tokens: Option<u64>,
    pub summary: Option<String>,
    /// A background command's output (its last lines), read once when it ends.
    pub output: Option<String>,
    /// The turn (the user's prompts so far) it started or was last resumed in.
    pub turn: u64,
    /// How many times it started: more than once when resumed.
    pub runs: u32,
    /// Tool uses of its runs before the last resume: each run counts from 0.
    earlier_tool_uses: u64,
}

impl Task {
    pub fn new(s: TaskStarted, turn: u64) -> Self {
        Task {
            info: s.task,
            tool_use_ids: s.tool_use_id.into_iter().collect(),
            status: TaskStatus::Running,
            activity: None,
            tool_uses: None,
            tokens: None,
            summary: None,
            output: None,
            turn,
            runs: 1,
            earlier_tool_uses: 0,
        }
    }

    /// The tool call that created it.
    pub fn started_by(&self) -> Option<&String> {
        self.tool_use_ids.first()
    }

    /// Its messages are those whose `parent` is one of its tool calls.
    pub fn owns(&self, parent: &str) -> bool {
        self.tool_use_ids.iter().any(|id| id == parent)
    }

    /// A background command, not a subagent.
    pub fn is_command(&self) -> bool {
        self.info.task_type != "local_agent"
    }

    /// Ended in a turn before `turn`.
    pub fn done_before(&self, turn: u64) -> bool {
        self.status != TaskStatus::Running && self.turn < turn
    }

    /// Started again: running in place, with its counters and transcript,
    /// and in `turn` now.
    fn resume(&mut self, s: TaskStarted, turn: u64) {
        if let Some(id) = s.tool_use_id.filter(|id| !self.owns(id)) {
            self.tool_use_ids.push(id);
        }
        self.status = TaskStatus::Running;
        self.turn = turn;
        self.runs += 1;
        self.activity = None;
        self.earlier_tool_uses = self.tool_uses.unwrap_or(0);
        self.info = TaskInfo { subagent_type: s.task.subagent_type.or(self.info.subagent_type.take()), ..s.task };
    }

    pub fn progress(&mut self, p: TaskProgress) {
        self.activity = Some(p.description);
        self.tool_uses = p.tool_uses.map(|n| self.earlier_tool_uses + n).or(self.tool_uses);
        // Its context, which a resumed run carries on from: the latest is the total.
        self.tokens = p.total_tokens.or(self.tokens);
    }

    /// Its end: status and summary (the last run's). The output is the caller's to read.
    pub fn finish(&mut self, f: &TaskFinished) {
        self.status = match f.status.as_str() {
            "completed" => TaskStatus::Completed,
            "stopped" | "killed" => TaskStatus::Stopped,
            _ => TaskStatus::Failed,
        };
        self.summary = f.summary.clone();
    }
}

/// Records `task_started` in `turn`: a new task, or a known one resumed in
/// place. Returns its index.
pub fn started(tasks: &mut Vec<Task>, s: TaskStarted, turn: u64) -> usize {
    match tasks.iter().position(|t| t.info.task_id == s.task.task_id) {
        Some(i) => {
            tasks[i].resume(s, turn);
            i
        }
        None => {
            tasks.push(Task::new(s, turn));
            tasks.len() - 1
        }
    }
}

/// The subagents the graph stacks in turn `turn`: those that ended in an
/// earlier turn, newest first. Running ones and the turn's own stay out.
pub fn stacked(tasks: &[Task], turn: u64) -> Vec<usize> {
    let mut out: Vec<usize> = (0..tasks.len()).filter(|&i| !tasks[i].is_command() && tasks[i].done_before(turn)).collect();
    out.sort_by_key(|&i| std::cmp::Reverse((tasks[i].turn, i)));
    out
}

/// How many of the tasks `of` failed.
pub fn failed(tasks: &[Task], of: &[usize]) -> usize {
    of.iter().filter(|&&i| tasks[i].status == TaskStatus::Failed).count()
}

#[cfg(test)]
mod tests;
