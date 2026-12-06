//! OpenCode's stored sessions, to list and reopen (`session/load` replays
//! one), read from OpenCode's database with one query (`opencode db`):
//! each session of the project, titled by its first prompt (OpenCode leaves
//! ACP sessions as "New session - <date>").
//!
//! Listing must run nothing of the project's: `opencode` runs outside it, in
//! a private empty directory (where it reads no project config), and
//! `--pure` (no plugins). That rules
//! out `opencode session list`, which lists only the project of its working
//! directory; the query reads OpenCode's own schema (`session`, `message`,
//! `part`), and lists nothing should that change.

use std::{
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

use serde_json::Value;

use crate::StoredSession;

/// Runs `opencode` outside any project (in a directory only this user can
/// write), without plugins.
pub(crate) fn opencode(args: &[&str]) -> Option<String> {
    let out = Command::new("opencode").arg("--pure").args(args).current_dir(crate::private_dir()?).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The project's OpenCode sessions, newest first. Takes under a second.
pub fn opencode_sessions(root: &Path) -> Vec<StoredSession> {
    let dir = root.to_string_lossy().replace('\'', "''");
    let query = format!(
        "select json_group_array(json_object('id', s.id, 'title', s.title, 'updated', s.time_updated, 'first', \
         (select json_extract(p.data, '$.text') from part p join message m on m.id = p.message_id \
         where p.session_id = s.id and json_extract(m.data, '$.role') = 'user' and json_extract(p.data, '$.type') = 'text' \
         order by p.time_created limit 1))) from session s where s.directory = '{dir}' and s.parent_id is null"
    );
    // A header line, then the array.
    opencode(&["db", &query]).and_then(|out| out.lines().nth(1).map(sessions)).unwrap_or_default()
}

fn sessions(rows: &str) -> Vec<StoredSession> {
    let rows: Value = serde_json::from_str(rows).unwrap_or_default();
    let mut out: Vec<StoredSession> = rows
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let id = s["id"].as_str()?.to_string();
            let title = s["first"].as_str().or(s["title"].as_str()).unwrap_or_default().to_string();
            let modified = SystemTime::UNIX_EPOCH + Duration::from_millis(s["updated"].as_u64().unwrap_or(0));
            Some(StoredSession { id, title, modified, cwd: None })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.modified));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_by_their_first_prompt_newest_first() {
        let rows = r#"[
            {"id":"ses_a","title":"New session - 1","updated":1000,"first":"Say hi."},
            {"id":"ses_b","title":"Named","updated":2000,"first":null}
        ]"#;
        let s = sessions(rows);
        assert_eq!(s.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect::<Vec<_>>(), [("ses_b", "Named"), ("ses_a", "Say hi.")]);
    }
}
