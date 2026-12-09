//! Yaat's file tools for a Claude session, served over `mcp_message`
//! control requests as the session's own layer of Yaat's MCP server
//! (`yaat_mcp`). They replace Claude's built-in Edit/Write so every agent
//! write passes through Yaat: it lands on disk at once and Yaat learns the
//! content before and after (the review baseline).

use serde_json::json;
use yaat_mcp::{Call, Tools};

use crate::FileEdit;

/// Every tool of Yaat's server, pre-allowed so none prompts: Yaat decides
/// what an agent may do (a command's `agent_callable`, the review of edits).
pub(crate) const ALLOWED: &str = "mcp__yaat";

/// Built-ins whose calls go to the tools above, by `initialize`'s
/// `toolAliases`: the model (and every subagent) keeps the Edit and Write it
/// knows, with their full schemas, and Yaat still makes every write. They take
/// the same arguments. Without the aliases, the MCP tools sit deferred behind
/// ToolSearch and subagents call the disabled built-ins first.
pub(crate) const ALIASES: [(&str, &str); 2] = [("Edit", "mcp__yaat__edit_file"), ("Write", "mcp__yaat__write_file")];
/// Built-ins that write files with other arguments: always off.
pub(crate) const DISALLOWED: &str = "MultiEdit,NotebookEdit";
/// Off too when the CLI cannot alias them, so no write bypasses Yaat.
pub(crate) const DISALLOWED_WITHOUT_ALIASES: &str = "Edit,MultiEdit,Write,NotebookEdit";
/// The first Claude Code version checked to route aliased calls (2.1.311).
pub(crate) const ALIASES_SINCE: (u32, u32, u32) = (2, 1, 311);

/// `claude --version` prints `2.1.311 (Claude Code)`.
pub(crate) fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let mut n = s.split_whitespace().next()?.split('.').map(|p| p.parse::<u32>().ok());
    Some((n.next()??, n.next()??, n.next()??))
}

/// Registers `edit_file` and `write_file`; `edited` gets each write.
pub(crate) fn register(tools: &mut Tools, edited: impl Fn(FileEdit) + Send + Sync + Clone + 'static) {
    let path = json!({ "type": "string", "description": "Absolute path, or relative to the project root." });
    let on_edit = edited.clone();
    tools.add_sync(
        "edit_file",
        "Replace an exact string in an existing file. The change is written at once and shown to the user as a diff they can keep or revert. This is the only way to modify a file.",
        json!({
            "type": "object",
            "required": ["file_path", "old_string", "new_string"],
            "properties": {
                "file_path": path,
                "old_string": { "type": "string", "description": "Exact text to replace; must be unique unless replace_all is set." },
                "new_string": { "type": "string" },
                "replace_all": { "type": "boolean", "description": "Replace every occurrence." }
            }
        }),
        move |call| write(call, "edit_file").map(|(text, edit)| { on_edit(edit); text }),
    );
    tools.add_sync(
        "write_file",
        "Create a file, or replace its whole content. Written at once and shown to the user as a diff they can keep or revert. This is the only way to create a file.",
        json!({
            "type": "object",
            "required": ["file_path", "content"],
            "properties": { "file_path": path, "content": { "type": "string" } }
        }),
        move |call| write(call, "write_file").map(|(text, edit)| { edited(edit); text }),
    );
}

fn write(call: &Call, tool: &str) -> Result<(String, FileEdit), String> {
    let a = &call.args;
    let path = call.path("file_path")?;
    let before = match std::fs::read_to_string(&path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let after = if tool == "edit_file" {
        let old = call.str("old_string")?;
        let new = call.str("new_string")?;
        let all = a["replace_all"].as_bool().unwrap_or(false);
        let text = before.as_deref().ok_or_else(|| format!("{} does not exist; use write_file to create it", path.display()))?;
        if old == new {
            return Err("old_string and new_string are the same".into());
        }
        match text.matches(old).count() {
            0 => return Err("old_string was not found in the file".into()),
            n if n > 1 && !all => {
                return Err(format!("old_string occurs {n} times; include more context or set replace_all"));
            }
            _ => {}
        }
        if all { text.replace(old, new) } else { text.replacen(old, new, 1) }
    } else {
        call.str("content")?.to_string()
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&path, &after).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    let verb = if before.is_some() { "Updated" } else { "Created" };
    let tool_use_id = call.meta["claudecode/toolUseId"].as_str().map(str::to_string);
    Ok((
        format!("{verb} {}. The user reviews this change in Yaat and may revert it.", path.display()),
        FileEdit { path, before, after, tool_use_id },
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};

    use serde_json::Value;
    use yaat_mcp::{Server, Session};

    use super::*;

    #[test]
    fn versions_gate_the_aliases() {
        assert_eq!(parse_version("2.1.311 (Claude Code)\n"), Some((2, 1, 311)));
        assert!(parse_version("2.1.327 (Claude Code)").unwrap() >= ALIASES_SINCE);
        assert!(parse_version("2.1.99 (Claude Code)").unwrap() < ALIASES_SINCE);
        assert_eq!(parse_version("claude: command not found"), None);
        assert_eq!(parse_version(""), None);
    }

    fn call(server: &Server, root: &std::path::Path, name: &str, args: Value) -> Value {
        let (tx, rx) = mpsc::channel();
        let msg = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": name, "arguments": args, "_meta": { "claudecode/toolUseId": "toolu_x" } } });
        server.handle(&msg, &Session { token: "t".into(), root: root.into() }, move |r| tx.send(r).unwrap());
        rx.recv().unwrap()
    }

    #[test]
    fn edit_and_write_go_to_disk_with_before_and_after() {
        let dir = std::env::temp_dir().join(format!("yaat-agent-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let edits = Arc::new(Mutex::new(Vec::new()));
        let mut tools = Tools::new();
        let seen = edits.clone();
        register(&mut tools, move |e| seen.lock().unwrap().push(e));
        let server = Server::new(vec![Arc::new(tools)]);
        let last = || edits.lock().unwrap().pop();

        let reply = call(&server, &dir, "write_file", json!({ "file_path": "a/new.txt", "content": "one two two\n" }));
        assert_eq!(reply["id"], 7);
        let edit = last().unwrap();
        assert_eq!((edit.before, edit.tool_use_id.as_deref()), (None, Some("toolu_x")));

        let reply = call(&server, &dir, "edit_file", json!({ "file_path": "a/new.txt", "old_string": "two", "new_string": "2" }));
        assert_eq!(reply["result"]["isError"], true, "ambiguous match must fail");
        assert!(last().is_none());

        call(&server, &dir, "edit_file", json!({ "file_path": "a/new.txt", "old_string": "two", "new_string": "2", "replace_all": true }));
        let edit = last().unwrap();
        assert_eq!(edit.before.as_deref(), Some("one two two\n"));
        assert_eq!(std::fs::read_to_string(dir.join("a/new.txt")).unwrap(), "one 2 2\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
