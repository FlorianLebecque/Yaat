//! Calls one of Yaat's C4 agent tools from the terminal, as an agent would:
//! `cargo run -p yaat-c4 --example tools -- <project root> <tool> [<arguments as JSON>]`,
//! e.g. `tools . c4_view '{"view": "index"}'`. Prints its answer.

use std::sync::{Arc, mpsc};

use serde_json::{Value, json};
use yaat_mcp::{Server, Session, Tools};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (root, tool, arguments) = match args.as_slice() {
        [root, tool] => (root, tool, json!({})),
        [root, tool, a] => (root, tool, serde_json::from_str::<Value>(a).expect("arguments are JSON")),
        _ => panic!("usage: tools <project root> <tool> [<arguments as JSON>]"),
    };
    let mut tools = Tools::new();
    yaat_c4::tools::register(&mut tools);
    let server = Server::new(vec![Arc::new(tools)]);
    let session = Session { token: "terminal".into(), root: std::fs::canonicalize(root).expect("no such folder") };
    let (tx, rx) = mpsc::channel();
    let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } });
    server.handle(&msg, &session, move |r| tx.send(r).unwrap());
    let result = &rx.recv().unwrap()["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    if result["isError"] == true {
        eprintln!("error: {text}");
        std::process::exit(1);
    }
    println!("{text}");
}
