//! Maps Claude Code stream-json messages (everything except the control
//! protocol) to `AgentEvent`s. Pure functions, tested on recorded output.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Value, json};

use crate::{
    AgentEvent, Attachment, AttachmentContent, Image, LimitWindow, ModelChoice, PlanLimit, PlanUsage, RateLimits,
    SessionInfo, SlashCommand, TaskFinished, TaskInfo, TaskProgress, TaskStarted, TokenUsage, TurnResult,
};

/// A user message's content: the text alone, or the files as content blocks
/// (images, PDF and text documents) followed by the text.
pub fn user_content(text: &str, attachments: &[Attachment]) -> Value {
    if attachments.is_empty() {
        return json!(text);
    }
    let mut blocks: Vec<Value> = attachments
        .iter()
        .map(|a| match &a.content {
            AttachmentContent::Image(i) => json!({
                "type": "image",
                "source": { "type": "base64", "media_type": i.media_type, "data": BASE64.encode(&i.data) },
            }),
            AttachmentContent::Pdf(data) => json!({
                "type": "document",
                "title": a.name,
                "source": { "type": "base64", "media_type": "application/pdf", "data": BASE64.encode(data) },
            }),
            AttachmentContent::Text(t) => json!({
                "type": "document",
                "title": a.name,
                "source": { "type": "text", "media_type": "text/plain", "data": t },
            }),
        })
        .collect();
    if !text.is_empty() {
        blocks.push(json!({ "type": "text", "text": text }));
    }
    Value::Array(blocks)
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn opt_s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// Events for one stream message. Control messages are handled by the session.
pub(crate) fn to_events(m: &Value) -> Vec<AgentEvent> {
    let parent = opt_s(&m["parent_tool_use_id"]);
    match (m["type"].as_str().unwrap_or(""), m["subtype"].as_str().unwrap_or("")) {
        ("system", "init") => vec![AgentEvent::SessionInfo(SessionInfo {
            session_id: s(&m["session_id"]),
            model: s(&m["model"]),
            permission_mode: s(&m["permissionMode"]),
            tools: strings(&m["tools"]),
            slash_commands: strings(&m["slash_commands"]),
        })],
        ("system", "task_started") => vec![AgentEvent::TaskStarted(TaskStarted {
            task: task_info(m),
            tool_use_id: opt_s(&m["tool_use_id"]),
            backgrounded: m["is_backgrounded"].as_bool().unwrap_or(false),
        })],
        ("system", "task_progress") => vec![AgentEvent::TaskProgress(TaskProgress {
            task_id: s(&m["task_id"]),
            description: s(&m["description"]),
            last_tool: opt_s(&m["last_tool_name"]),
            total_tokens: m["usage"]["total_tokens"].as_u64(),
            tool_uses: m["usage"]["tool_uses"].as_u64(),
        })],
        ("system", "task_notification") => vec![AgentEvent::TaskFinished(TaskFinished {
            task_id: s(&m["task_id"]),
            status: s(&m["status"]),
            summary: opt_s(&m["summary"]),
            output_file: m["output_file"].as_str().map(Into::into),
        })],
        ("system", "background_tasks_changed") => vec![AgentEvent::BackgroundTasks(
            m["tasks"].as_array().into_iter().flatten().map(task_info).collect(),
        )],
        ("system", "status") => {
            let mut v = vec![AgentEvent::Status(opt_s(&m["status"]))];
            v.extend(opt_s(&m["permissionMode"]).map(AgentEvent::PermissionMode));
            v
        }
        // Lifecycle detail already covered by task_notification; token estimates while thinking.
        ("system", "task_updated") | ("system", "thinking_tokens") => vec![],
        // Stream-json says compact_metadata, stored sessions compactMetadata.
        ("system", "compact_boundary") => {
            let meta = if m["compact_metadata"].is_object() { &m["compact_metadata"] } else { &m["compactMetadata"] };
            vec![AgentEvent::Compacted {
                trigger: s(&meta["trigger"]),
                pre_tokens: meta["pre_tokens"].as_u64().or(meta["preTokens"].as_u64()).unwrap_or(0),
            }]
        }
        ("assistant", _) => usage(&m["message"]["usage"])
            .map(|usage| AgentEvent::Usage { usage, parent: parent.clone() })
            .into_iter()
            .chain(m["message"]["content"].as_array().into_iter().flatten().filter_map(|c| match c["type"].as_str()? {
                "text" => Some(AgentEvent::Text { text: s(&c["text"]), parent: parent.clone() }),
                "thinking" | "redacted_thinking" => Some(AgentEvent::Thinking { parent: parent.clone() }),
                "tool_use" => Some(AgentEvent::ToolCall {
                    id: s(&c["id"]),
                    name: s(&c["name"]),
                    input: c["input"].clone(),
                    parent: parent.clone(),
                }),
                _ => None,
            }))
            .collect(),
        ("user", _) => m["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["type"] == "tool_result")
            .map(|c| AgentEvent::ToolResult {
                tool_use_id: s(&c["tool_use_id"]),
                output: tool_output(&c["content"]),
                images: images(&c["content"]),
                is_error: c["is_error"].as_bool().unwrap_or(false),
                parent: parent.clone(),
            })
            .collect(),
        ("result", sub) => vec![AgentEvent::TurnFinished(TurnResult {
            subtype: sub.to_string(),
            is_error: m["is_error"].as_bool().unwrap_or(false),
            text: opt_s(&m["result"]),
            total_cost_usd: m["total_cost_usd"].as_f64().unwrap_or(0.),
            duration_ms: m["duration_ms"].as_u64().unwrap_or(0),
            num_turns: m["num_turns"].as_u64().unwrap_or(0),
        })],
        ("rate_limit_event", _) => {
            let w = &m["rate_limit_info"]["unifiedWindows"];
            vec![AgentEvent::RateLimits(RateLimits {
                five_hour: window(&w["five_hour"]),
                seven_day: window(&w["seven_day"]),
            })]
        }
        // Partial messages: only text is shown as it streams; tool calls and
        // thinking wait for their full block.
        ("stream_event", _) => {
            let e = &m["event"];
            match (e["type"].as_str(), e["delta"]["type"].as_str()) {
                (Some("content_block_delta"), Some("text_delta")) => {
                    vec![AgentEvent::TextDelta { text: s(&e["delta"]["text"]), parent }]
                }
                _ => vec![],
            }
        }
        _ => vec![AgentEvent::Other(m.clone())],
    }
}

/// The `initialize` response's slash commands.
pub(crate) fn commands(r: &Value) -> Vec<SlashCommand> {
    r["commands"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| SlashCommand { name: s(&c["name"]), description: s(&c["description"]), argument_hint: s(&c["argumentHint"]) })
        .filter(|c| !c.name.is_empty())
        .collect()
}

/// The `initialize` response's models: aliases with what they stand for.
pub(crate) fn models(r: &Value) -> Vec<ModelChoice> {
    r["models"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| ModelChoice {
            id: s(&m["value"]),
            resolved: opt_s(&m["resolvedModel"]),
            name: s(&m["displayName"]),
            description: s(&m["description"]),
            efforts: strings(&m["supportedEffortLevels"]),
        })
        .filter(|m| !m.id.is_empty())
        .collect()
}

/// An assistant message's `usage`, if it has one.
fn usage(u: &Value) -> Option<TokenUsage> {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let cache_write = n(&u["cache_creation_input_tokens"]);
    let ttl_1h = (cache_write > 0).then(|| n(&u["cache_creation"]["ephemeral_1h_input_tokens"]) > 0);
    u.is_object().then(|| TokenUsage { input: n(&u["input_tokens"]), cache_read: n(&u["cache_read_input_tokens"]), cache_write, ttl_1h })
}

fn task_info(m: &Value) -> TaskInfo {
    TaskInfo {
        task_id: s(&m["task_id"]),
        task_type: s(&m["task_type"]),
        description: s(&m["description"]),
        subagent_type: opt_s(&m["subagent_type"]),
    }
}

fn window(w: &Value) -> Option<LimitWindow> {
    Some(LimitWindow {
        utilization: w["utilization"].as_f64()?,
        resets_at: w["resetsAt"].as_i64(),
        status: s(&w["status"]),
    })
}

/// Tool results come as a string or as content blocks.
fn tool_output(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The images among content blocks (base64 ones; Claude Code sends no others).
pub(crate) fn images(v: &Value) -> Vec<Image> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "image" && b["source"]["type"] == "base64")
        .filter_map(|b| Image::from_base64(b["source"]["media_type"].as_str()?, b["source"]["data"].as_str()?))
        .collect()
}

/// What `can_use_tool`'s `permission_suggestions` would change, readable:
/// `Bash(cargo build:*)` for a rule, `mode acceptEdits`, `folder /x`.
pub(crate) fn suggestion_labels(suggestions: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for g in suggestions.as_array().into_iter().flatten() {
        match g["type"].as_str().unwrap_or("") {
            "addRules" | "replaceRules" if g["behavior"] == "allow" => {
                out.extend(g["rules"].as_array().into_iter().flatten().map(|r| match r["ruleContent"].as_str() {
                    Some(c) => format!("{}({c})", s(&r["toolName"])),
                    None => s(&r["toolName"]),
                }))
            }
            "setMode" => out.push(format!("mode {}", s(&g["mode"]))),
            "addDirectories" => out.extend(strings(&g["directories"]).into_iter().map(|d| format!("folder {d}"))),
            _ => {}
        }
    }
    out
}

/// `get_usage` response. Only the documented-looking keys are read; the
/// response also holds internal code-named keys that change without notice.
pub(crate) fn plan_usage(r: &Value) -> PlanUsage {
    PlanUsage {
        subscription: opt_s(&r["subscription_type"]),
        session_cost_usd: r["session"]["total_cost_usd"].as_f64().unwrap_or(0.),
        limits: r["rate_limits"]["limits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| PlanLimit {
                kind: s(&l["kind"]),
                scope: opt_s(&l["scope"]["model"]["display_name"]),
                percent: l["percent_precise"].as_f64().or_else(|| l["percent"].as_f64()).unwrap_or(0.),
                resets_at: opt_s(&l["resets_at"]),
                severity: s(&l["severity"]),
            })
            .collect(),
    }
}

/// `get_context_usage` response.
pub(crate) fn context_usage(r: &Value) -> AgentEvent {
    AgentEvent::ContextUsage {
        total_tokens: r["totalTokens"].as_u64().unwrap_or(0),
        max_tokens: r["maxTokens"].as_u64().unwrap_or(0),
        percent: r["percentage"].as_f64().unwrap_or(0.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_and_compaction() {
        let m = json!({"type":"assistant","parent_tool_use_id":null,"message":{"content":[],"usage":{
            "input_tokens":2,"cache_read_input_tokens":90,"cache_creation_input_tokens":8,
            "cache_creation":{"ephemeral_1h_input_tokens":8,"ephemeral_5m_input_tokens":0}}}});
        let AgentEvent::Usage { usage, parent: None } = &to_events(&m)[0] else { panic!() };
        assert_eq!(*usage, TokenUsage { input: 2, cache_read: 90, cache_write: 8, ttl_1h: Some(true) });
        assert_eq!(usage.hit_rate(), 0.9);
        for m in [
            json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":500}}),
            json!({"type":"system","subtype":"compact_boundary","compactMetadata":{"trigger":"auto","preTokens":500}}),
        ] {
            assert_eq!(to_events(&m), [AgentEvent::Compacted { trigger: "auto".into(), pre_tokens: 500 }]);
        }
    }

    #[test]
    fn models_from_initialize() {
        let r = json!({ "models": [{ "value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5",
            "description": "For complex work", "supportedEffortLevels": ["low", "max"] }] });
        let m = &models(&r)[0];
        assert_eq!((m.id.as_str(), m.resolved.as_deref(), m.name.as_str()), ("opus", Some("claude-opus-5-5"), "Opus 5.5"));
        assert_eq!(m.efforts, ["low", "max"]);
    }

    #[test]
    fn attachments_go_before_the_text() {
        assert_eq!(user_content("hi", &[]), json!("hi"));
        let image = Attachment {
            name: "Pasted image".into(),
            content: AttachmentContent::Image(Image { media_type: "image/png".into(), data: b"png".to_vec() }),
        };
        let notes = Attachment { name: "notes.txt".into(), content: AttachmentContent::Text("a".into()) };
        let c = user_content("look", &[image, notes]);
        assert_eq!(c[0]["source"], json!({ "type": "base64", "media_type": "image/png", "data": "cG5n" }));
        assert_eq!(c[1]["title"], "notes.txt");
        assert_eq!(c[1]["source"]["data"], "a");
        assert_eq!(c[2], json!({ "type": "text", "text": "look" }));
    }

    fn fixture() -> Vec<Value> {
        include_str!("../../tests/fixtures/stream.jsonl")
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn recorded_session_maps_without_unknowns() {
        let events: Vec<_> = fixture().iter().flat_map(to_events).collect();
        let unknown: Vec<_> = events.iter().filter(|e| matches!(e, AgentEvent::Other(_))).collect();
        assert!(unknown.is_empty(), "unmapped: {unknown:?}");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::SessionInfo(i) if i.model == "claude-opus-5-5")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::RateLimits(r) if r.five_hour.as_ref().is_some_and(|w| w.utilization > 0.))));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TaskStarted(t) if t.task.task_type == "local_bash" && t.backgrounded)));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TaskFinished(t) if t.status == "completed")));
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TurnFinished(r) if r.subtype == "success")));
        // Subagent output is attributed to its Agent tool call.
        assert!(events.iter().any(|e| matches!(e, AgentEvent::ToolCall { parent: Some(_), .. })));
    }

    #[test]
    fn partial_text_streams_as_deltas() {
        let lines = [
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"one"}}}),
            json!({"type":"stream_event","parent_tool_use_id":"t9","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" two"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"x"}}}),
            json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_stop"}}),
        ];
        let events: Vec<_> = lines.iter().flat_map(to_events).collect();
        assert_eq!(
            events,
            vec![
                AgentEvent::TextDelta { text: "one".into(), parent: None },
                AgentEvent::TextDelta { text: " two".into(), parent: Some("t9".into()) },
            ]
        );
    }

    #[test]
    fn tool_result_blocks_join() {
        let m = json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}]}});
        assert_eq!(
            to_events(&m),
            vec![AgentEvent::ToolResult { tool_use_id: "t1".into(), output: "a\nb".into(), images: vec![], is_error: false, parent: None }]
        );
    }

    #[test]
    fn tool_results_keep_their_images() {
        let m = json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":[
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":"cG5n"}}]}]}});
        let [AgentEvent::ToolResult { output, images, .. }] = &to_events(&m)[..] else { panic!() };
        assert_eq!(output, "");
        assert_eq!(images, &[Image { media_type: "image/png".into(), data: b"png".to_vec() }]);
    }

    #[test]
    fn suggestions_read_as_rules() {
        // As claude 2.1.327 sends them.
        let s = json!([
            {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"cargo --version"},{"toolName":"WebSearch"}],"behavior":"allow","destination":"localSettings"},
            {"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"rm:*"}],"behavior":"deny","destination":"localSettings"},
            {"type":"setMode","mode":"acceptEdits","destination":"session"},
            {"type":"addDirectories","directories":["/tmp/x"],"destination":"session"}]);
        assert_eq!(suggestion_labels(&s), ["Bash(cargo --version)", "WebSearch", "mode acceptEdits", "folder /tmp/x"]);
        assert!(suggestion_labels(&Value::Null).is_empty());
    }

    #[test]
    fn plan_usage_reads_limits() {
        let r = json!({"subscription_type":"max","session":{"total_cost_usd":0.5},
            "rate_limits":{"limits":[
                {"kind":"session","percent":7,"percent_precise":6.5,"resets_at":"2026-12-03T13:40:00Z","severity":"normal","scope":null},
                {"kind":"weekly_scoped","percent":0,"resets_at":null,"severity":"normal","scope":{"model":{"display_name":"Fable"}}}]}});
        let u = plan_usage(&r);
        assert_eq!(u.subscription.as_deref(), Some("max"));
        assert_eq!(u.limits[0].percent, 6.5);
        assert_eq!(u.limits[1].scope.as_deref(), Some("Fable"));
    }
}
