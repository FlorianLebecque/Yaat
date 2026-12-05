//! OpenCode's stored sessions, to list and reopen (`session/load` replays
//! one). The list comes from `opencode session list`; their titles, which
//! OpenCode leaves as "New session - <date>" for ACP sessions, from each
//! session's first prompt in OpenCode's database (`opencode db`). That is
//! OpenCode's own schema: when the query fails, its titles stay.

use std::{
    collections::HashMap,
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

use serde_json::Value;

use crate::StoredSession;

/// The project's OpenCode sessions, newest first. Takes about a second.
pub fn opencode_sessions(root: &Path) -> Vec<StoredSession> {
    // OpenCode lists the sessions of the project it runs in.
    let Some(list) = run(root, &["session", "list", "--format", "json"]) else { return Vec::new() };
    let dir = root.to_string_lossy();
    let firsts = first_prompts(root, &dir);
    sessions(&list, &dir, &firsts)
}

fn run(root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("opencode").args(args).current_dir(root).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Each of the project's sessions' first prompt, by session id.
fn first_prompts(root: &Path, dir: &str) -> HashMap<String, String> {
    let dir = dir.replace('\'', "''");
    let query = format!(
        "select json_group_object(session_id, text) from (select p.session_id as session_id, \
         json_extract(p.data, '$.text') as text, min(p.time_created) from part p join message m on m.id = p.message_id \
         where json_extract(m.data, '$.role') = 'user' and json_extract(p.data, '$.type') = 'text' \
         and p.session_id in (select id from session where directory = '{dir}') group by p.session_id)"
    );
    // A header line, then the object.
    run(root, &["db", &query])
        .and_then(|out| out.lines().nth(1).and_then(|l| serde_json::from_str(l).ok()))
        .unwrap_or_default()
}

fn sessions(list: &str, dir: &str, firsts: &HashMap<String, String>) -> Vec<StoredSession> {
    let list: Value = serde_json::from_str(list).unwrap_or_default();
    let mut out: Vec<StoredSession> = list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["directory"] == dir)
        .filter_map(|s| {
            let id = s["id"].as_str()?.to_string();
            let title = firsts.get(&id).cloned().unwrap_or_else(|| s["title"].as_str().unwrap_or_default().to_string());
            let modified = SystemTime::UNIX_EPOCH + Duration::from_millis(s["updated"].as_u64().unwrap_or(0));
            Some(StoredSession { id, title, modified })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.modified));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_s_sessions_by_their_first_prompt() {
        let list = r#"[
            {"id":"ses_a","title":"New session - 1","updated":1000,"directory":"/p"},
            {"id":"ses_b","title":"Named","updated":2000,"directory":"/p"},
            {"id":"ses_c","title":"Elsewhere","updated":3000,"directory":"/q"}
        ]"#;
        let firsts = HashMap::from([("ses_a".to_string(), "Say hi.".to_string())]);
        let s = sessions(list, "/p", &firsts);
        assert_eq!(s.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect::<Vec<_>>(), [("ses_b", "Named"), ("ses_a", "Say hi.")]);
    }
}
