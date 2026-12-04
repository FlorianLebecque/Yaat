//! Yaat's in-process MCP server `scroll`, reached over `mcp_message`
//! control requests. Its tools replace Claude's built-in Edit/Write so every
//! agent write passes through Yaat: it lands on disk at once and Yaat
//! learns the content before and after (the review baseline).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::FileEdit;

pub(crate) const SERVER: &str = "yaat";
/// Tool names as Claude sees them, pre-allowed so they never prompt.
pub(crate) const ALLOWED: &str = "mcp__yaat__edit_file,mcp__yaat__write_file";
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

pub(crate) struct Tools {
    pub cwd: PathBuf,
}

impl Tools {
    /// Answers one MCP JSON-RPC message. Returns the reply and, for a
    /// successful write, the edit to report.
    pub fn handle(&self, msg: &Value) -> (Value, Option<FileEdit>) {
        let Some(id) = msg.get("id").filter(|_| msg.get("method").is_some()).cloned() else {
            // Notifications get an empty acknowledgement, as the Agent SDK does.
            return (json!({ "jsonrpc": "2.0", "result": {}, "id": 0 }), None);
        };
        let ok = |result: Value| json!({ "jsonrpc": "2.0", "id": id, "result": result });
        match msg["method"].as_str().unwrap_or("") {
            "initialize" => (
                ok(json!({
                    "protocolVersion": msg["params"]["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") }
                })),
                None,
            ),
            "tools/list" => (ok(json!({ "tools": definitions() })), None),
            "tools/call" => {
                let p = &msg["params"];
                let tool_use_id = p["_meta"]["claudecode/toolUseId"].as_str().map(str::to_string);
                match self.call(p["name"].as_str().unwrap_or(""), &p["arguments"]) {
                    Ok((text, mut edit)) => {
                        edit.tool_use_id = tool_use_id;
                        (ok(json!({ "content": [{ "type": "text", "text": text }] })), Some(edit))
                    }
                    Err(e) => (ok(json!({ "content": [{ "type": "text", "text": e }], "isError": true })), None),
                }
            }
            m => (
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("unknown method {m}") } }),
                None,
            ),
        }
    }

    fn resolve(&self, p: &str) -> PathBuf {
        let p = Path::new(p);
        if p.is_absolute() { p.to_path_buf() } else { self.cwd.join(p) }
    }

    fn call(&self, name: &str, a: &Value) -> Result<(String, FileEdit), String> {
        let path = self.resolve(a["file_path"].as_str().ok_or("file_path is required")?);
        let before = match std::fs::read_to_string(&path) {
            Ok(t) => Some(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let after = match name {
            "edit_file" => {
                let old = a["old_string"].as_str().ok_or("old_string is required")?;
                let new = a["new_string"].as_str().ok_or("new_string is required")?;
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
            }
            "write_file" => a["content"].as_str().ok_or("content is required")?.to_string(),
            other => return Err(format!("unknown tool {other}")),
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        std::fs::write(&path, &after).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        let verb = if before.is_some() { "Updated" } else { "Created" };
        Ok((
            format!("{verb} {}. The user reviews this change in Yaat and may revert it.", path.display()),
            FileEdit { path, before, after, tool_use_id: None },
        ))
    }
}

fn definitions() -> Value {
    let path = json!({ "type": "string", "description": "Absolute path, or relative to the project root." });
    json!([
        {
            "name": "edit_file",
            "description": "Replace an exact string in an existing file. The change is written at once and shown to the user as a diff they can keep or revert. This is the only way to modify a file.",
            "inputSchema": {
                "type": "object",
                "required": ["file_path", "old_string", "new_string"],
                "properties": {
                    "file_path": path,
                    "old_string": { "type": "string", "description": "Exact text to replace; must be unique unless replace_all is set." },
                    "new_string": { "type": "string" },
                    "replace_all": { "type": "boolean", "description": "Replace every occurrence." }
                }
            }
        },
        {
            "name": "write_file",
            "description": "Create a file, or replace its whole content. Written at once and shown to the user as a diff they can keep or revert. This is the only way to create a file.",
            "inputSchema": {
                "type": "object",
                "required": ["file_path", "content"],
                "properties": { "file_path": path, "content": { "type": "string" } }
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_gate_the_aliases() {
        assert_eq!(parse_version("2.1.311 (Claude Code)\n"), Some((2, 1, 311)));
        assert!(parse_version("2.1.327 (Claude Code)").unwrap() >= ALIASES_SINCE);
        assert!(parse_version("2.1.99 (Claude Code)").unwrap() < ALIASES_SINCE);
        assert_eq!(parse_version("claude: command not found"), None);
        assert_eq!(parse_version(""), None);
    }

    fn call(tools: &Tools, name: &str, args: Value) -> (Value, Option<FileEdit>) {
        tools.handle(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
            "params": { "name": name, "arguments": args, "_meta": { "claudecode/toolUseId": "toolu_x" } } }))
    }

    #[test]
    fn edit_and_write_go_to_disk_with_before_and_after() {
        let dir = std::env::temp_dir().join(format!("yaat-agent-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tools = Tools { cwd: dir.clone() };

        let (reply, edit) = call(&tools, "write_file", json!({ "file_path": "a/new.txt", "content": "one two two\n" }));
        assert_eq!(reply["id"], 7);
        let edit = edit.unwrap();
        assert_eq!((edit.before, edit.tool_use_id.as_deref()), (None, Some("toolu_x")));

        let (reply, edit) = call(&tools, "edit_file", json!({ "file_path": "a/new.txt", "old_string": "two", "new_string": "2" }));
        assert_eq!(reply["result"]["isError"], true, "ambiguous match must fail");
        assert!(edit.is_none());

        let (_, edit) = call(&tools, "edit_file", json!({ "file_path": "a/new.txt", "old_string": "two", "new_string": "2", "replace_all": true }));
        let edit = edit.unwrap();
        assert_eq!(edit.before.as_deref(), Some("one two two\n"));
        assert_eq!(std::fs::read_to_string(dir.join("a/new.txt")).unwrap(), "one 2 2\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn notifications_are_acknowledged() {
        let tools = Tools { cwd: ".".into() };
        let (reply, edit) = tools.handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        assert_eq!(reply["result"], json!({}));
        assert!(edit.is_none());
    }
}
