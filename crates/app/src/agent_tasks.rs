//! An agent session's tasks (subagents, background commands) as the agent
//! tab tracks them from Claude Code's `task_*` events, and which of them the
//! agent graph stacks into one "N done" card. No GPUI.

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
mod tests {
    use super::*;

    fn start(id: &str, tool_use_id: &str) -> TaskStarted {
        start_as(id, tool_use_id, "local_agent")
    }

    fn start_as(id: &str, tool_use_id: &str, task_type: &str) -> TaskStarted {
        TaskStarted {
            task: TaskInfo {
                task_id: id.into(),
                task_type: task_type.into(),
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
        ended(id, "completed", summary)
    }

    fn ended(id: &str, status: &str, summary: &str) -> TaskFinished {
        TaskFinished { task_id: id.into(), status: status.into(), summary: Some(summary.into()), output_file: None }
    }

    /// As Claude Code does it: `SendMessage` resumes a finished subagent
    /// under the same task id and the message's tool-use id, while the
    /// subagent's messages keep the first `parent_tool_use_id`.
    #[test]
    fn a_resumed_subagent_runs_again_in_place() {
        let mut tasks = Vec::new();
        assert_eq!(started(&mut tasks, start("a5", "toolu_agent"), 1), 0);
        tasks[0].progress(progress("a5", 3, 20_000));
        tasks[0].finish(&finished("a5", "one"));
        started(&mut tasks, start("b7", "toolu_other"), 1);

        assert_eq!(started(&mut tasks, start("a5", "toolu_send"), 2), 0, "the same task, where it was");
        let t = &tasks[0];
        assert_eq!((t.status, t.activity.as_deref(), t.summary.as_deref()), (TaskStatus::Running, None, Some("one")));
        assert_eq!((t.turn, t.runs), (2, 2), "in the turn that resumed it");
        assert_eq!(t.started_by().map(String::as_str), Some("toolu_agent"));
        assert!(t.owns("toolu_agent") && t.owns("toolu_send") && !t.owns("toolu_other"));
        assert_eq!((t.tool_uses, t.tokens), (Some(3), Some(20_000)), "counters kept until it reports");

        // A run counts its tool uses from 0; its tokens go on from its context.
        tasks[0].progress(progress("a5", 1, 22_900));
        assert_eq!((tasks[0].tool_uses, tasks[0].tokens), (Some(4), Some(22_900)));
        tasks[0].finish(&finished("a5", "hello"));
        assert_eq!((tasks[0].status, tasks[0].summary.as_deref()), (TaskStatus::Completed, Some("hello")));

        // Resumed twice through the same call: one id each.
        started(&mut tasks, start("a5", "toolu_send"), 3);
        assert_eq!(tasks[0].tool_use_ids.len(), 2);
        assert_eq!(tasks.len(), 2);
    }

    #[test]
    fn subagents_done_in_earlier_turns_stack_newest_first() {
        let mut tasks = Vec::new();
        for (id, turn) in [("a", 1), ("b", 1), ("c", 2), ("d", 3), ("e", 3)] {
            started(&mut tasks, start(id, &format!("toolu_{id}")), turn);
        }
        started(&mut tasks, start_as("cmd", "toolu_cmd", "local_bash"), 1);
        for id in ["a", "c", "d", "cmd"] {
            tasks.iter_mut().find(|t| t.info.task_id == id).unwrap().finish(&finished(id, "ok"));
        }
        tasks[1].finish(&ended("b", "failed", "boom"));
        // Turn 3: "e" runs, "d" ended in this turn, commands are not in the graph.
        assert_eq!(stacked(&tasks, 3), [2, 1, 0]);
        assert_eq!(failed(&tasks, &stacked(&tasks, 3)), 1);
        // A new turn stacks "d"; "e" still runs.
        assert_eq!(stacked(&tasks, 4), [3, 2, 1, 0]);

        // "a" resumed in turn 4 leaves the stack, and comes back on top once over.
        started(&mut tasks, start("a", "toolu_send"), 4);
        assert_eq!(stacked(&tasks, 4), [3, 2, 1]);
        tasks[0].finish(&finished("a", "again"));
        assert_eq!(stacked(&tasks, 4), [3, 2, 1]);
        assert_eq!(stacked(&tasks, 5), [0, 3, 2, 1]);
    }
}
