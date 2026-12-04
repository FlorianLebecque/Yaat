//! An agent session's tasks (subagents, background commands) as the agent
//! tab tracks them from Claude Code's `task_*` events. No GPUI.

use scroll_agent::{TaskFinished, TaskInfo, TaskProgress, TaskStarted};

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
    /// Tool uses of its runs before the last resume: each run counts from 0.
    earlier_tool_uses: u64,
}

impl Task {
    pub fn new(s: TaskStarted) -> Self {
        Task {
            info: s.task,
            tool_use_ids: s.tool_use_id.into_iter().collect(),
            status: TaskStatus::Running,
            activity: None,
            tool_uses: None,
            tokens: None,
            summary: None,
            output: None,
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

    /// Started again: running in place, with its counters and transcript.
    fn resume(&mut self, s: TaskStarted) {
        if let Some(id) = s.tool_use_id.filter(|id| !self.owns(id)) {
            self.tool_use_ids.push(id);
        }
        self.status = TaskStatus::Running;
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

/// Records `task_started`: a new task, or a known one resumed in place.
/// Returns its index.
pub fn started(tasks: &mut Vec<Task>, s: TaskStarted) -> usize {
    match tasks.iter().position(|t| t.info.task_id == s.task.task_id) {
        Some(i) => {
            tasks[i].resume(s);
            i
        }
        None => {
            tasks.push(Task::new(s));
            tasks.len() - 1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start(id: &str, tool_use_id: &str) -> TaskStarted {
        TaskStarted {
            task: TaskInfo {
                task_id: id.into(),
                task_type: "local_agent".into(),
                description: "Read a.txt".into(),
                subagent_type: Some("Explore".into()),
            },
            tool_use_id: Some(tool_use_id.into()),
            backgrounded: false,
        }
    }

    fn progress(id: &str, tool_uses: u64, tokens: u64) -> TaskProgress {
        TaskProgress {
            task_id: id.into(),
            description: "Reading".into(),
            last_tool: None,
            total_tokens: Some(tokens),
            tool_uses: Some(tool_uses),
        }
    }

    fn finished(id: &str, summary: &str) -> TaskFinished {
        TaskFinished { task_id: id.into(), status: "completed".into(), summary: Some(summary.into()), output_file: None }
    }

    /// As Claude Code does it: `SendMessage` resumes a finished subagent
    /// under the same task id and the message's tool-use id, while the
    /// subagent's messages keep the first `parent_tool_use_id`.
    #[test]
    fn a_resumed_subagent_runs_again_in_place() {
        let mut tasks = Vec::new();
        assert_eq!(started(&mut tasks, start("a5", "toolu_agent")), 0);
        tasks[0].progress(progress("a5", 3, 20_000));
        tasks[0].finish(&finished("a5", "one"));
        started(&mut tasks, start("b7", "toolu_other"));

        assert_eq!(started(&mut tasks, start("a5", "toolu_send")), 0, "the same task, where it was");
        let t = &tasks[0];
        assert_eq!((t.status, t.activity.as_deref(), t.summary.as_deref()), (TaskStatus::Running, None, Some("one")));
        assert_eq!(t.started_by().map(String::as_str), Some("toolu_agent"));
        assert!(t.owns("toolu_agent") && t.owns("toolu_send") && !t.owns("toolu_other"));
        assert_eq!((t.tool_uses, t.tokens), (Some(3), Some(20_000)), "counters kept until it reports");

        // A run counts its tool uses from 0; its tokens go on from its context.
        tasks[0].progress(progress("a5", 1, 22_900));
        assert_eq!((tasks[0].tool_uses, tasks[0].tokens), (Some(4), Some(22_900)));
        tasks[0].finish(&finished("a5", "hello"));
        assert_eq!((tasks[0].status, tasks[0].summary.as_deref()), (TaskStatus::Completed, Some("hello")));

        // Resumed twice through the same call: one id each.
        started(&mut tasks, start("a5", "toolu_send"));
        assert_eq!(tasks[0].tool_use_ids.len(), 2);
        assert_eq!(tasks.len(), 2);
    }
}
