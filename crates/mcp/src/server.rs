//! MCP JSON-RPC over a stack of `Tools`: `initialize`, `ping`,
//! `tools/list`, `tools/call`. Transport-free: a message comes in as JSON,
//! its response goes to a callback, now or later.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::{Call, Reply, SERVER, Session, Tool, Tools};

/// Serves layers of tools; a tool in an earlier layer hides one of the same
/// name in a later one (a Claude session's own `edit_file` over the shared
/// tools).
#[derive(Clone)]
pub struct Server {
    layers: Vec<Arc<Tools>>,
}

impl Server {
    pub fn new(layers: Vec<Arc<Tools>>) -> Self {
        Self { layers }
    }

    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.layers.iter().find_map(|l| l.get(name))
    }

    /// Every tool served, each name once, layer by layer.
    pub fn tools(&self) -> impl Iterator<Item = &Tool> {
        self.layers
            .iter()
            .enumerate()
            .flat_map(move |(i, l)| l.iter().filter(move |t| !self.layers[..i].iter().any(|e| e.get(&t.name).is_some())))
    }

    /// Every layer's paragraphs, in order.
    pub fn instructions(&self) -> String {
        self.layers.iter().flat_map(|l| l.instructions()).cloned().collect::<Vec<_>>().join("\n\n")
    }

    /// Calls tool `name` and waits for its answer: its text, or its error.
    /// For tests and terminal examples; agents go through `handle`.
    pub fn call(&self, session: &Session, name: &str, args: Value) -> Result<String, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
        self.handle(&msg, session, move |r| {
            let _ = tx.send(r);
        });
        let r = rx.recv().map_err(|_| "no answer".to_string())?;
        let text = r["result"]["content"][0]["text"].as_str().unwrap_or_default().to_string();
        if r["result"]["isError"] == true { Err(text) } else { Ok(text) }
    }

    /// Answers one JSON-RPC message from `session`'s agent. `respond` gets
    /// the response, at once or later from another thread. A notification
    /// has none: `respond` is dropped and this returns false.
    pub fn handle(&self, msg: &Value, session: &Session, respond: impl FnOnce(Value) + Send + 'static) -> bool {
        let Some(id) = msg.get("id").filter(|_| msg.get("method").is_some()).cloned() else {
            return false;
        };
        let p = &msg["params"];
        let result = match msg["method"].as_str().unwrap_or("") {
            "initialize" => {
                let mut r = json!({
                    "protocolVersion": p["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": SERVER, "version": env!("CARGO_PKG_VERSION") }
                });
                let instructions = self.instructions();
                if !instructions.is_empty() {
                    r["instructions"] = instructions.into();
                }
                r
            }
            "ping" => json!({}),
            "tools/list" => {
                let tools: Vec<Value> = self
                    .tools()
                    .map(|t| json!({ "name": t.name, "description": t.description, "inputSchema": t.schema }))
                    .collect();
                json!({ "tools": tools })
            }
            "tools/call" => {
                let name = p["name"].as_str().unwrap_or("");
                let reply = Reply::new(move |r: Result<String, String>| {
                    let result = match r {
                        Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                        Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
                    };
                    respond(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
                });
                match self.tool(name) {
                    Some(tool) => {
                        let call = Call { args: p["arguments"].clone(), session: session.clone(), meta: p["_meta"].clone() };
                        (tool.handler)(call, reply);
                    }
                    None => reply.error(format!("Yaat has no tool {name}")),
                }
                return true;
            }
            m => {
                respond(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("unknown method {m}") } }));
                return true;
            }
        };
        respond(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn session() -> Session {
        Session { token: "s1".into(), root: "/project".into() }
    }

    fn ask(server: &Server, method: &str, params: Value) -> Value {
        let (tx, rx) = mpsc::channel();
        let msg = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
        assert!(server.handle(&msg, &session(), move |r| tx.send(r).unwrap()));
        rx.recv().unwrap()
    }

    fn call(server: &Server, name: &str, args: Value) -> Value {
        ask(server, "tools/call", json!({ "name": name, "arguments": args }))["result"].clone()
    }

    fn shared() -> Tools {
        let mut t = Tools::new();
        t.add_sync("where", "The project root.", json!({ "type": "object" }), |c| Ok(c.session.root.display().to_string()));
        t.add_sync("edit_file", "Shared edit.", json!({ "type": "object" }), |_| Ok("shared".into()));
        t.instruct("Shared tools.");
        t
    }

    fn own() -> Tools {
        let mut t = Tools::new();
        t.add_sync("edit_file", "Session edit.", json!({ "type": "object" }), |c| c.path("file_path").map(|p| p.display().to_string()));
        t.instruct("Session tools.");
        t
    }

    #[test]
    fn initialize_joins_every_layers_instructions() {
        let server = Server::new(vec![Arc::new(own()), Arc::new(shared())]);
        let r = ask(&server, "initialize", json!({ "protocolVersion": "2025-06-18" }));
        assert_eq!(r["id"], 7);
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["result"]["serverInfo"]["name"], "yaat");
        assert_eq!(r["result"]["instructions"], "Session tools.\n\nShared tools.");
        let bare = ask(&Server::new(vec![]), "initialize", json!({}));
        assert!(bare["result"].get("instructions").is_none());
    }

    #[test]
    fn an_earlier_layer_hides_a_tool_of_the_same_name() {
        let server = Server::new(vec![Arc::new(own()), Arc::new(shared())]);
        let list = ask(&server, "tools/list", json!({}));
        let names: Vec<_> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["edit_file", "where"]);
        assert_eq!(list["result"]["tools"][0]["description"], "Session edit.");
        assert_eq!(call(&server, "edit_file", json!({ "file_path": "a.rs" }))["content"][0]["text"], "/project/a.rs");
        assert_eq!(call(&server, "where", json!({}))["content"][0]["text"], "/project");
    }

    #[test]
    fn errors_reach_the_agent_as_tool_errors() {
        let server = Server::new(vec![Arc::new(own())]);
        let r = call(&server, "edit_file", json!({}));
        assert_eq!((r["isError"].clone(), r["content"][0]["text"].clone()), (json!(true), json!("file_path is required")));
        let r = call(&server, "nope", json!({}));
        assert_eq!(r["content"][0]["text"], "Yaat has no tool nope");
        assert_eq!(ask(&server, "resources/list", json!({}))["error"]["code"], -32601);
    }

    #[test]
    fn a_reply_may_come_later_from_another_thread() {
        let mut t = Tools::new();
        t.add("later", "", json!({}), |_, reply| {
            std::thread::spawn(move || reply.text("done"));
        });
        t.add("lost", "", json!({}), |_, _reply| {});
        let server = Server::new(vec![Arc::new(t)]);
        assert_eq!(call(&server, "later", json!({}))["content"][0]["text"], "done");
        let lost = call(&server, "lost", json!({}));
        assert_eq!((lost["isError"].clone(), lost["content"][0]["text"].clone()), (json!(true), json!("the tool gave no answer")));
    }

    #[test]
    fn notifications_get_no_response() {
        let server = Server::new(vec![]);
        let msg = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(!server.handle(&msg, &session(), |_| panic!("a notification has no response")));
    }
}
