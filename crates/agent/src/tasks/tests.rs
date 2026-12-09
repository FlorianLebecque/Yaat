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
