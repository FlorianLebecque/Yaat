//! Maps ACP `session/update` notifications and `session/prompt` results to
//! `AgentEvent`s. Pure, apart from the state a stream needs (the message
//! being streamed, the tool calls under way); tested on recorded output.
//!
//! Tool calls are named and shaped as Claude Code's (`Read`, `file_path`), so
//! the agent tab draws every backend's steps the same way.

use std::collections::HashMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};

use crate::{
    AgentEvent, Attachment, AttachmentContent, Image, ModelChoice, PermissionRequest, SlashCommand, TokenUsage, TurnResult,
};

/// The session's config options as the agent reports them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Config {
    pub model: Option<String>,
    pub mode: Option<String>,
    pub effort: Option<String>,
}

impl Config {
    /// Reads `configOptions` (from `session/new`, `session/load` or a
    /// `config_option_update`), by each option's category.
    pub fn read(options: &Value) -> Self {
        let mut c = Self::default();
        for o in options.as_array().into_iter().flatten() {
            let current = o["currentValue"].as_str().map(str::to_string);
            match o["category"].as_str().or(o["id"].as_str()).unwrap_or("") {
                "model" => c.model = current,
                "mode" => c.mode = current,
                "thought_level" => c.effort = current,
                _ => {}
            }
        }
        c
    }

    pub fn events(&self) -> Vec<AgentEvent> {
        let mut e = Vec::new();
        if let Some(m) = &self.mode {
            e.push(AgentEvent::PermissionMode(m.clone()));
        }
        if let Some(l) = &self.effort {
            e.push(AgentEvent::Effort(l.clone()));
        }
        e
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

/// The models `opencode models --verbose` lists: each id on its own line,
/// then its details as JSON.
pub(crate) fn opencode_models(text: &str) -> Vec<ModelChoice> {
    let mut models: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let is_id = !line.is_empty() && !line.starts_with([' ', '{', '}', '"', ']']) && line.contains('/');
        match models.last_mut() {
            Some((_, json)) if !is_id => {
                json.push_str(line);
                json.push('\n');
            }
            _ if is_id => models.push((line.trim().to_string(), String::new())),
            _ => {}
        }
    }
    models
        .into_iter()
        .map(|(id, json)| {
            let d: Value = serde_json::from_str(&json).unwrap_or_default();
            // JSON objects come back sorted by name; levels go low to high.
            let mut efforts: Vec<String> = d["variants"].as_object().map(|v| v.keys().cloned().collect()).unwrap_or_default();
            let rank = |e: &String| ["none", "minimal", "low", "medium", "high", "xhigh", "max"].iter().position(|x| x == e).unwrap_or(9);
            efforts.sort_by_key(rank);
            ModelChoice {
                name: d["name"].as_str().map(str::to_string).unwrap_or_else(|| id.clone()),
                description: d["providerID"].as_str().unwrap_or_default().to_string(),
                efforts,
                resolved: None,
                id,
            }
        })
        .collect()
}

/// A prompt as ACP content blocks: the files, then the text.
pub fn prompt_blocks(text: &str, attachments: &[Attachment]) -> Value {
    let mut blocks: Vec<Value> = attachments
        .iter()
        .map(|a| match &a.content {
            AttachmentContent::Image(i) => {
                json!({ "type": "image", "mimeType": i.media_type, "data": BASE64.encode(&i.data) })
            }
            AttachmentContent::Pdf(data) => json!({ "type": "resource", "resource": {
                "uri": format!("file:///{}", a.name), "mimeType": "application/pdf", "blob": BASE64.encode(data) } }),
            AttachmentContent::Text(t) => json!({ "type": "resource", "resource": {
                "uri": format!("file:///{}", a.name), "mimeType": "text/plain", "text": t } }),
        })
        .collect();
    if !text.is_empty() || blocks.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    Value::Array(blocks)
}

/// Claude Code's name for an ACP agent's tool, else the name as it is.
fn tool_name(acp: &str) -> String {
    match acp {
        "read" => "Read",
        "edit" | "patch" => "Edit",
        "write" => "Write",
        "bash" => "Bash",
        "grep" => "Grep",
        "glob" => "Glob",
        "list" => "LS",
        "webfetch" => "WebFetch",
        "websearch" => "WebSearch",
        "task" => "Task",
        "todowrite" => "TodoWrite",
        "todoread" => "TodoRead",
        other => other,
    }
    .to_string()
}

/// Claude Code's name for a tool of an ACP kind, for requests that name the
/// call (`ls -la`) rather than its tool.
fn kind_name(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "read" => "Read",
        "edit" => "Edit",
        "delete" | "move" => "Bash",
        "execute" => "Bash",
        "search" => "Grep",
        "fetch" => "WebFetch",
        _ => return None,
    })
}

/// The option ids of a permission request, by what they do.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct PermissionOptions {
    pub allow_once: Option<String>,
    pub allow_always: Option<String>,
    pub reject: Option<String>,
}

/// A `session/request_permission` as the tab shows it, and its options.
pub(crate) fn permission(request_id: String, p: &Value) -> (PermissionRequest, PermissionOptions) {
    let call = &p["toolCall"];
    let mut options = PermissionOptions::default();
    for o in p["options"].as_array().into_iter().flatten() {
        let id = Some(s(&o["optionId"]));
        match o["kind"].as_str().unwrap_or("") {
            "allow_once" => options.allow_once = id,
            "allow_always" => options.allow_always = id,
            "reject_once" => options.reject = id,
            "reject_always" if options.reject.is_none() => options.reject = id,
            _ => {}
        }
    }
    let tool_name = kind_name(call["kind"].as_str().unwrap_or(""))
        .map(str::to_string)
        .unwrap_or_else(|| tool_name(call["title"].as_str().unwrap_or("tool")));
    let mut input = snake_keys(&call["rawInput"]);
    // OpenCode's edit requests name the file `filepath`, beside the diff.
    if let Some(o) = input.as_object_mut()
        && let Some(path) = o.remove("filepath")
    {
        o.insert("file_path".into(), path);
    }
    let request = PermissionRequest {
        request_id,
        always: options.allow_always.iter().map(|_| tool_name.clone()).collect(),
        tool_name,
        input,
        tool_use_id: call["toolCallId"].as_str().map(str::to_string),
        agent_id: None,
        title: call["title"].as_str().map(str::to_string),
        description: None,
        reason: None,
    };
    (request, options)
}

/// A file's content before an `Edit` or `Write` the agent made itself, or
/// `None` when it cannot be known for sure (`Some(None)`: it was created).
/// `snapshot` is the file when the call started, which can already hold the
/// write; `seen` the file as the agent last read or wrote it.
pub(crate) fn baseline(
    name: &str,
    input: &Value,
    after: &str,
    snapshot: Option<&str>,
    seen: Option<&str>,
) -> Option<Option<String>> {
    if snapshot != Some(after) {
        return Some(snapshot.map(str::to_string));
    }
    if name == "Edit"
        && let (Some(old), Some(new)) = (input["old_string"].as_str(), input["new_string"].as_str())
        && !new.is_empty()
    {
        if input["replace_all"].as_bool() == Some(true) {
            return Some(Some(after.replace(new, old)));
        }
        if after.matches(new).count() == 1 {
            return Some(Some(after.replacen(new, old, 1)));
        }
    }
    if let Some(seen) = seen.filter(|s| *s != after) {
        return Some(Some(seen.to_string()));
    }
    // OpenCode overwrites only files it has read: an unread one is new.
    (name == "Write" && seen.is_none()).then_some(None)
}

/// `filePath` → `file_path`, on the input's own keys.
fn snake_keys(input: &Value) -> Value {
    let Some(o) = input.as_object() else {
        return input.clone();
    };
    let mut out = Map::new();
    for (k, v) in o {
        let mut key = String::with_capacity(k.len() + 2);
        for c in k.chars() {
            if c.is_ascii_uppercase() {
                key.push('_');
                key.push(c.to_ascii_lowercase());
            } else {
                key.push(c);
            }
        }
        out.insert(key, v.clone());
    }
    Value::Object(out)
}

/// An image content block as an image.
fn image(block: &Value) -> Option<Image> {
    (block["type"] == "image").then_some(())?;
    Image::from_base64(block["mimeType"].as_str()?, block["data"].as_str()?)
}

/// The text a tool call's content holds (diffs left out).
fn content_text(u: &Value) -> Option<String> {
    let parts: Vec<&str> = u["content"]
        .as_array()?
        .iter()
        .filter_map(|c| c["content"]["text"].as_str())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

struct Call {
    name: String,
    /// `ToolCall` was emitted: its input is known.
    started: bool,
}

/// The state of one session's update stream.
#[derive(Default)]
pub(crate) struct Mapper {
    /// The assistant message streaming now.
    text: String,
    /// `Thinking` was emitted for the thought streaming now.
    thinking: bool,
    calls: HashMap<String, Call>,
    /// A prompt of a reopened session's history, as its chunks replay.
    user: String,
    user_images: Vec<Image>,
}

impl Mapper {
    /// Ends what is streaming now (a replayed prompt, an assistant message).
    pub fn flush_all(&mut self) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        self.flush(&mut out);
        out
    }

    /// Ends the replayed prompt, if any.
    fn flush_user(&mut self, out: &mut Vec<AgentEvent>) {
        if !self.user.is_empty() || !self.user_images.is_empty() {
            let (text, images) = (std::mem::take(&mut self.user), std::mem::take(&mut self.user_images));
            out.push(AgentEvent::UserPrompt { text, images });
        }
    }

    /// Ends the assistant message streaming now, if any.
    fn flush(&mut self, out: &mut Vec<AgentEvent>) {
        self.flush_user(out);
        self.thinking = false;
        if !self.text.is_empty() {
            out.push(AgentEvent::Text {
                text: std::mem::take(&mut self.text),
                parent: None,
            });
        }
    }

    /// Events for one `session/update`'s `update`.
    pub fn update(&mut self, u: &Value) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let kind = u["sessionUpdate"].as_str().unwrap_or("");
        if kind != "user_message_chunk" {
            self.flush_user(&mut out);
        }
        match kind {
            "user_message_chunk" => {
                if let Some(t) = u["content"]["text"].as_str() {
                    self.user.push_str(t);
                }
                self.user_images.extend(image(&u["content"]));
            }
            "agent_message_chunk" => {
                self.thinking = false;
                if let Some(t) = u["content"]["text"].as_str() {
                    self.text.push_str(t);
                    out.push(AgentEvent::TextDelta {
                        text: t.into(),
                        parent: None,
                    });
                }
            }
            "agent_thought_chunk" => {
                if !self.thinking {
                    self.flush(&mut out);
                    self.thinking = true;
                    out.push(AgentEvent::Thinking { parent: None });
                }
            }
            "tool_call" | "tool_call_update" => {
                self.flush(&mut out);
                self.tool_call(u, &mut out);
            }
            "usage_update" => {
                let (used, size) = (
                    u["used"].as_u64().unwrap_or(0),
                    u["size"].as_u64().unwrap_or(0),
                );
                out.push(AgentEvent::ContextUsage {
                    total_tokens: used,
                    max_tokens: size,
                    percent: if size == 0 {
                        0.
                    } else {
                        used as f64 * 100. / size as f64
                    },
                });
            }
            "available_commands_update" => out.push(AgentEvent::Commands(
                u["availableCommands"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|c| SlashCommand {
                        name: s(&c["name"]),
                        description: s(&c["description"]),
                        argument_hint: s(&c["input"]["hint"]),
                    })
                    .collect(),
            )),
            "current_mode_update" => out.push(AgentEvent::PermissionMode(s(&u["currentModeId"]))),
            "config_option_update" => out.extend(Config::read(&u["configOptions"]).events()),
            _ => out.push(AgentEvent::Other(u.clone())),
        }
        out
    }

    fn tool_call(&mut self, u: &Value, out: &mut Vec<AgentEvent>) {
        let id = s(&u["toolCallId"]);
        let call = self.calls.entry(id.clone()).or_insert_with(|| Call {
            name: tool_name(u["title"].as_str().unwrap_or("tool")),
            started: false,
        });
        let input = &u["rawInput"];
        let status = u["status"].as_str().unwrap_or("");
        let done = matches!(status, "completed" | "failed");
        // `pending` carries no input, or part of it; it is whole once `in_progress`.
        if !call.started && (status == "in_progress" || done) {
            call.started = true;
            out.push(AgentEvent::ToolCall {
                id: id.clone(),
                name: call.name.clone(),
                input: snake_keys(input),
                parent: None,
            });
        }
        if done {
            self.calls.remove(&id);
            let output = content_text(u)
                .or_else(|| u["rawOutput"]["output"].as_str().map(str::to_string))
                .unwrap_or_default();
            let images = u["content"].as_array().into_iter().flatten().filter_map(|c| image(&c["content"])).collect();
            out.push(AgentEvent::ToolResult {
                tool_use_id: id,
                output,
                images,
                is_error: status == "failed",
                parent: None,
            });
        }
    }

    /// Events for the end of a turn: the `session/prompt` result, or its error.
    pub fn finish(&mut self, result: Result<&Value, &Value>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        self.flush(&mut out);
        self.calls.clear();
        match result {
            Ok(r) => {
                let u = &r["usage"];
                if u.is_object() {
                    let n = |k: &str| u[k].as_u64().unwrap_or(0);
                    let usage = TokenUsage {
                        input: n("inputTokens"),
                        cache_read: n("cachedReadTokens"),
                        cache_write: n("cachedWriteTokens"),
                        ttl_1h: None,
                    };
                    out.push(AgentEvent::Usage {
                        usage,
                        parent: None,
                    });
                }
                let stop = r["stopReason"].as_str().unwrap_or("end_turn");
                out.push(AgentEvent::TurnFinished(TurnResult {
                    subtype: if stop == "end_turn" {
                        "success".into()
                    } else {
                        stop.into()
                    },
                    ..Default::default()
                }));
            }
            Err(e) => out.push(AgentEvent::TurnFinished(TurnResult {
                subtype: "error_during_execution".into(),
                is_error: true,
                text: e["message"].as_str().map(str::to_string),
                ..Default::default()
            })),
        }
        out
    }
}

#[cfg(test)]
mod tests;
