//! Claude Code's stored sessions, to list and reopen: one JSONL file per
//! session in `~/.claude/projects/<cwd, each non-alphanumeric char as '-'>/`.
//! Their user and assistant lines are the stream-json messages, so they
//! replay through the same parser as a live session.

use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::SystemTime,
};

use serde_json::Value;

use super::protocol;
use crate::AgentEvent;

#[derive(Debug, Clone)]
pub struct StoredSession {
    pub id: String,
    /// The first prompt.
    pub title: String,
    pub modified: SystemTime,
}

/// What a stored session replays as.
#[derive(Debug, Clone)]
pub enum Replay {
    Prompt(String),
    Event(AgentEvent),
}

fn dir(cwd: &Path) -> Option<PathBuf> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
    let name: String = cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    Some(config.join("projects").join(name))
}

fn lines(path: &Path) -> impl Iterator<Item = Value> {
    File::open(path)
        .into_iter()
        .flat_map(|f| BufReader::new(f).lines().map_while(Result::ok))
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        // Subagents' own turns: their results show in the main thread.
        .filter(|m| m["isSidechain"] != true)
}

/// A prompt the user typed: not tool results, hook output or a slash
/// command's wrapper.
fn prompt(m: &Value) -> Option<String> {
    if m["type"] != "user" || m["isMeta"] == true || m["isCompactSummary"] == true {
        return None;
    }
    let text = match &m["message"]["content"] {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then(|| text.to_string())
}

/// The project's sessions with at least one prompt, newest first.
pub fn sessions(cwd: &Path) -> Vec<StoredSession> {
    let Some(entries) = dir(cwd).and_then(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
    let mut out: Vec<StoredSession> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != "jsonl" {
                return None;
            }
            let title = lines(&path).find_map(|m| prompt(&m))?;
            Some(StoredSession {
                id: path.file_stem()?.to_string_lossy().into_owned(),
                title,
                modified: e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// Session `id`'s transcript, as it would have streamed, and when it was
/// last written to (its last request, for how warm its cache still is).
pub fn replay(cwd: &Path, id: &str) -> (Vec<Replay>, SystemTime) {
    let Some(path) = dir(cwd).map(|d| d.join(format!("{id}.jsonl"))) else {
        return (Vec::new(), SystemTime::UNIX_EPOCH);
    };
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let events = lines(&path)
        .flat_map(|m| match prompt(&m) {
            Some(p) => vec![Replay::Prompt(p)],
            None if matches!(m["type"].as_str(), Some("user" | "assistant"))
                || m["subtype"] == "compact_boundary" =>
            {
                protocol::to_events(&m).into_iter().map(Replay::Event).collect()
            }
            None => vec![],
        })
        .collect();
    (events, modified)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_folder_name() {
        let d = dir(Path::new("/home/a/Repos/x.y/.claude/w")).unwrap();
        assert_eq!(d.file_name().unwrap(), "-home-a-Repos-x-y--claude-w");
    }

    #[test]
    fn prompts_skip_meta_tool_results_and_commands() {
        assert_eq!(prompt(&json!({"type":"user","message":{"content":"  hi "}})).as_deref(), Some("hi"));
        assert_eq!(prompt(&json!({"type":"user","message":{"content":[{"type":"text","text":"a"}]}})).as_deref(), Some("a"));
        assert!(prompt(&json!({"type":"user","isMeta":true,"message":{"content":"x"}})).is_none());
        assert!(prompt(&json!({"type":"user","message":{"content":"<command-name>/clear</command-name>"}})).is_none());
        assert!(prompt(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}})).is_none());
        assert!(prompt(&json!({"type":"assistant","message":{"content":"x"}})).is_none());
    }
}
