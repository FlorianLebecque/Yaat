//! Calls Yaat's Mermaid agent tool from the terminal, as an agent would:
//! `cargo run -p yaat-mermaid --example mermaid_tools -- <project root> <tool> [<arguments as JSON>]`,
//! e.g. `mermaid_tools . mermaid_check '{"path": "README.md"}'`. Prints its answer.

use std::sync::Arc;

use yaat_mcp::{Server, Session, Tools};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [root, tool, rest @ ..] = args.as_slice() else { panic!("usage: mermaid_tools <project root> <tool> [<arguments as JSON>]") };
    let arguments = rest.first().map(|a| serde_json::from_str(a).expect("arguments are JSON")).unwrap_or_default();
    let mut tools = Tools::new();
    yaat_mermaid::tools::register(&mut tools);
    let session = Session { token: "terminal".into(), root: std::fs::canonicalize(root).expect("no such folder") };
    match Server::new(vec![Arc::new(tools)]).call(&session, tool, arguments) {
        Ok(text) => println!("{text}"),
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
