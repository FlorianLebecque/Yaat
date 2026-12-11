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

pub use crate::StoredSession;

/// Where Claude Code keeps every project's sessions and memory.
pub(crate) fn projects_dir() -> Option<PathBuf> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
    Some(config.join("projects"))
}

pub(crate) fn dir(cwd: &Path) -> Option<PathBuf> {
    let name: String = cwd.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    Some(projects_dir()?.join(name))
}

fn lines(path: &Path) -> impl Iterator<Item = Value> {
    File::open(path)
        .into_iter()
        .flat_map(|f| BufReader::new(f).lines().map_while(Result::ok))
        .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
        // Subagents' own turns: their results show in the main thread.
        .filter(|m| m["isSidechain"] != true)
}

/// A prompt the user typed, as `AgentEvent::UserPrompt`, with the images
/// sent with it: not tool results, hook output or a slash command's wrapper.
fn prompt(m: &Value) -> Option<AgentEvent> {
    if m["type"] != "user" || m["isMeta"] == true || m["isCompactSummary"] == true {
        return None;
    }
    let content = &m["message"]["content"];
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            if blocks.iter().any(|b| b["type"] == "tool_result") {
                return None;
            }
            blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    let text = text.trim();
    let images = protocol::images(content);
    if text.starts_with('<') || (text.is_empty() && images.is_empty()) {
        return None;
    }
    Some(AgentEvent::UserPrompt { text: text.to_string(), images })
}

/// A prompt's text, to title its session by.
fn prompt_title(m: &Value) -> Option<String> {
    match prompt(m)? {
        AgentEvent::UserPrompt { text, .. } if !text.is_empty() => Some(text),
        AgentEvent::UserPrompt { .. } => Some("Image".into()),
        _ => None,
    }
}

/// The folder a session file says it last worked in: every line records
/// the session's `cwd`, which follows it into a worktree and back. Read
/// from the file's end; a window of only one long line tries a wider one.
fn last_cwd(path: &Path) -> Option<PathBuf> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    for window in [64 * 1024, 1024 * 1024] {
        let from = len.saturating_sub(window);
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail).ok()?;
        let tail = String::from_utf8_lossy(&tail);
        // The window's first line may be cut, unless it starts the file.
        let whole = tail.lines().skip(usize::from(from > 0));
        let cwd = whole.collect::<Vec<_>>().into_iter().rev().find_map(|l| {
            let m: Value = serde_json::from_str(l).ok()?;
            (m["isSidechain"] != true).then(|| m["cwd"].as_str().map(PathBuf::from)).flatten()
        });
        if cwd.is_some() || from == 0 {
            return cwd;
        }
    }
    None
}

/// Where session `id` of the project at `cwd` last worked.
pub fn session_cwd(cwd: &Path, id: &str) -> Option<PathBuf> {
    last_cwd(&dir(cwd)?.join(format!("{id}.jsonl")))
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
            let title = lines(&path).find_map(|m| prompt_title(&m))?;
            Some(StoredSession {
                id: path.file_stem()?.to_string_lossy().into_owned(),
                title,
                modified: e.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH),
                cwd: last_cwd(&path),
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// Session `id`'s transcript, as it would have streamed, and when it was
/// last written to (its last request, for how warm its cache still is).
pub fn replay(cwd: &Path, id: &str) -> (Vec<AgentEvent>, SystemTime) {
    let Some(path) = dir(cwd).map(|d| d.join(format!("{id}.jsonl"))) else {
        return (Vec::new(), SystemTime::UNIX_EPOCH);
    };
    let modified = std::fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let events = lines(&path)
        .flat_map(|m| match prompt(&m) {
            Some(p) => vec![p],
            None if matches!(m["type"].as_str(), Some("user" | "assistant"))
                || m["subtype"] == "compact_boundary" =>
            {
                protocol::to_events(&m)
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
        assert_eq!(prompt_title(&json!({"type":"user","message":{"content":"  hi "}})).as_deref(), Some("hi"));
        assert_eq!(prompt_title(&json!({"type":"user","message":{"content":[{"type":"text","text":"a"}]}})).as_deref(), Some("a"));
        assert!(prompt(&json!({"type":"user","isMeta":true,"message":{"content":"x"}})).is_none());
        assert!(prompt(&json!({"type":"user","message":{"content":"<command-name>/clear</command-name>"}})).is_none());
        assert!(prompt(&json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t"}]}})).is_none());
        assert!(prompt(&json!({"type":"assistant","message":{"content":"x"}})).is_none());
    }

    #[test]
    fn prompts_keep_their_images() {
        let image = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"cG5n"}});
        let m = json!({"type":"user","message":{"content":[image, {"type":"text","text":"look"}]}});
        let Some(AgentEvent::UserPrompt { text, images }) = prompt(&m) else { panic!() };
        assert_eq!((text.as_str(), images.len(), images[0].data.as_slice()), ("look", 1, b"png".as_slice()));
        // An image alone is a prompt too.
        let m = json!({"type":"user","message":{"content":[image]}});
        assert_eq!(prompt_title(&m).as_deref(), Some("Image"));
    }

    #[test]
    fn last_cwd_follows_the_session_past_a_long_line() {
        let path = std::env::temp_dir().join(format!("yaat-cwd-{}.jsonl", std::process::id()));
        let line = |cwd: &str, side: bool| json!({"type":"user","cwd":cwd,"isSidechain":side}).to_string();
        // The worktree it moved to, then a line longer than the first window, then a subagent's.
        let long = json!({"type":"user","cwd":"/p/.claude/worktrees/x","pad":"z".repeat(100_000)}).to_string();
        let text = [line("/p", false), line("/p/.claude/worktrees/x", false), long, line("/elsewhere", true)].join("\n");
        std::fs::write(&path, text).unwrap();
        assert_eq!(last_cwd(&path), Some(PathBuf::from("/p/.claude/worktrees/x")));
        std::fs::write(&path, line("/p", false)).unwrap();
        assert_eq!(last_cwd(&path), Some(PathBuf::from("/p")));
        std::fs::remove_file(&path).ok();
    }
}
