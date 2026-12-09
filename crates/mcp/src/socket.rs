//! Yaat's MCP server on a Unix socket, for agents that start MCP servers as
//! processes (ACP agents): each starts `yaat mcp`, which connects here and
//! copies its stdio both ways (`bridge`).
//!
//! The wire is MCP's stdio framing, one JSON-RPC message per line, after
//! one line the bridge sends first: `{"session": <token>, "root": <path>}`.

use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::unix::{
        fs::DirBuilderExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde_json::{Value, json};

use crate::{Server, Session};

/// Where this process listens: `$XDG_RUNTIME_DIR/yaat/<pid>.sock`, in a
/// folder only this user may enter. `None` without a runtime folder. Sockets
/// left there by processes that have ended are removed.
pub fn path() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("yaat");
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir).ok()?;
    for entry in std::fs::read_dir(&dir).ok()?.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.strip_suffix(".sock"));
        if pid.is_some_and(|pid| !Path::new("/proc").join(pid).exists()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Some(dir.join(format!("{}.sock", std::process::id())))
}

/// Serves on a socket until dropped, which removes it.
pub struct Listener {
    path: PathBuf,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Listens at `path` (replacing a socket left there) and answers every
/// connection from `server`, each on its own thread.
pub fn listen(path: &Path, server: Server) -> io::Result<Listener> {
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    std::thread::Builder::new().name("yaat-mcp".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let server = server.clone();
            let _ = std::thread::Builder::new().name("yaat-mcp-client".into()).spawn(move || serve(stream, &server));
        }
    })?;
    Ok(Listener { path: path.to_path_buf() })
}

/// Connects to the socket at `socket` as session `token` in `root`, then
/// copies `input` to it and its replies to `output`, until either ends
/// (`yaat mcp`, with stdin and stdout).
pub fn bridge(socket: &Path, token: &str, root: &Path, mut input: impl Read + Send + 'static, mut output: impl Write) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket)?;
    writeln!(stream, "{}", json!({ "session": token, "root": root }))?;
    let mut to_yaat = stream.try_clone()?;
    std::thread::Builder::new().name("yaat-mcp-in".into()).spawn(move || {
        let _ = io::copy(&mut input, &mut to_yaat);
        // The agent is done: Yaat answers what it has, then hangs up.
        let _ = to_yaat.shutdown(Shutdown::Write);
    })?;
    let mut from_yaat = BufReader::new(stream);
    let mut line = String::new();
    while from_yaat.read_line(&mut line)? > 0 {
        output.write_all(line.as_bytes())?;
        output.flush()?;
        line.clear();
    }
    Ok(())
}

fn serve(stream: UnixStream, server: &Server) {
    let Ok(writer) = stream.try_clone() else { return };
    let writer = Arc::new(Mutex::new(writer));
    let mut lines = BufReader::new(stream).lines();
    let Some(Ok(hello)) = lines.next() else { return };
    let hello: Value = serde_json::from_str(&hello).unwrap_or_default();
    let (Some(token), Some(root)) = (hello["session"].as_str(), hello["root"].as_str()) else { return };
    let session = Session { token: token.into(), root: root.into() };
    for line in lines.map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let w = writer.clone();
        let respond = move |reply: Value| {
            let mut w = w.lock().unwrap();
            let _ = writeln!(w, "{reply}").and_then(|()| w.flush());
        };
        match serde_json::from_str::<Value>(&line) {
            Ok(msg) => {
                server.handle(&msg, &session, respond);
            }
            Err(e) => respond(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Tools;

    #[test]
    fn a_client_names_its_session_then_speaks_mcp() {
        let path = std::env::temp_dir().join(format!("yaat-mcp-test-{}.sock", std::process::id()));
        let mut tools = Tools::new();
        tools.add_sync("whoami", "", json!({ "type": "object" }), |c| Ok(format!("{} in {}", c.session.token, c.session.root.display())));
        tools.instruct("Hello.");
        let listener = listen(&path, Server::new(vec![Arc::new(tools)])).unwrap();

        let mut client = UnixStream::connect(&path).unwrap();
        let mut replies = BufReader::new(client.try_clone().unwrap()).lines();
        writeln!(client, "{}", json!({ "session": "agent-1", "root": "/project" })).unwrap();
        writeln!(client, "{}", json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }))
            .unwrap();
        writeln!(client, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap();
        writeln!(client, "not json").unwrap();
        writeln!(client, "{}", json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "whoami", "arguments": {} } }))
            .unwrap();
        let mut next = || serde_json::from_str::<Value>(&replies.next().unwrap().unwrap()).unwrap();
        assert_eq!(next()["result"]["instructions"], "Hello.");
        assert_eq!(next()["error"]["code"], -32700, "the notification has no reply; the bad line has");
        assert_eq!(next()["result"]["content"][0]["text"], "agent-1 in /project");

        drop(listener);
        assert!(!path.exists(), "the socket goes with its listener");
    }

    #[test]
    fn the_bridge_copies_both_ways_until_the_agent_is_done() {
        let path = std::env::temp_dir().join(format!("yaat-mcp-bridge-{}.sock", std::process::id()));
        let mut tools = Tools::new();
        tools.add_sync("whoami", "", json!({ "type": "object" }), |c| Ok(c.session.token.clone()));
        let _listener = listen(&path, Server::new(vec![Arc::new(tools)])).unwrap();
        let input = format!(
            "{}\n{}\n",
            json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "whoami", "arguments": {} } })
        );
        let mut output = Vec::new();
        bridge(&path, "agent-7", Path::new("/p"), io::Cursor::new(input), &mut output).unwrap();
        let replies: Vec<Value> = String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(replies.len(), 2);
        assert_eq!(replies[1]["result"]["content"][0]["text"], "agent-7");
    }
}
