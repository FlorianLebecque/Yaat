//! Yaat's MCP server. Nothing here depends on GPUI. `Tools` is a registry
//! of the tools agents may call, into which any crate registers its own
//! (`c4::tools::register`, the app's modules), with a paragraph of
//! `instructions` telling agents how to use them. `Server` answers MCP
//! JSON-RPC from a stack of `Tools`; the transports (Claude's SDK channel,
//! the Unix socket in `socket`) hand it messages and send back what it
//! answers.
//!
//! A handler gets a `Call` and a `Reply` it answers once, from any thread:
//! a GPUI-free tool answers on the spot, an app tool after a trip to the
//! main thread.
//!
//! Decision: Stele `project/scroll/architecture/agent-tools-over-mcp`.

mod server;
pub mod socket;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde_json::Value;

pub use server::Server;

/// The server's name: agents see its tools as `mcp__yaat__<tool>`.
pub const SERVER: &str = "yaat";

pub type Handler = Arc<dyn Fn(Call, Reply) + Send + Sync>;
type Answer = Box<dyn FnOnce(Result<String, String>) + Send>;

pub struct Tool {
    pub name: String,
    /// What the agent reads to decide when to call it.
    pub description: String,
    /// JSON Schema of its arguments.
    pub schema: Value,
    pub handler: Handler,
}

/// Tools by name, and what agents are told about them.
#[derive(Default)]
pub struct Tools {
    tools: BTreeMap<String, Tool>,
    instructions: Vec<String>,
}

impl Tools {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a tool; a later one of the same name replaces it.
    pub fn add(
        &mut self,
        name: &str,
        description: &str,
        schema: Value,
        handler: impl Fn(Call, Reply) + Send + Sync + 'static,
    ) {
        let tool = Tool { name: name.into(), description: description.into(), schema, handler: Arc::new(handler) };
        self.tools.insert(name.into(), tool);
    }

    /// Registers a tool that answers on the spot: its text, or an error the
    /// agent reads.
    pub fn add_sync(
        &mut self,
        name: &str,
        description: &str,
        schema: Value,
        f: impl Fn(&Call) -> Result<String, String> + Send + Sync + 'static,
    ) {
        self.add(name, description, schema, move |call, reply| reply.done(f(&call)));
    }

    /// Adds a paragraph to the server's `instructions`, which the agent puts
    /// in its system prompt.
    pub fn instruct(&mut self, text: impl Into<String>) {
        self.instructions.push(text.into());
    }

    pub fn get(&self, name: &str) -> Option<&Tool> {
        self.tools.get(name)
    }

    /// By name.
    pub fn iter(&self) -> impl Iterator<Item = &Tool> {
        self.tools.values()
    }

    pub fn instructions(&self) -> &[String] {
        &self.instructions
    }
}

impl std::fmt::Debug for Tools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.tools.keys()).finish()
    }
}

/// The agent session a call comes from.
#[derive(Clone, Debug)]
pub struct Session {
    /// Names the session to the app, which finds its workspace by it.
    pub token: String,
    /// The project root; relative paths resolve against it.
    pub root: PathBuf,
}

pub struct Call {
    pub args: Value,
    pub session: Session,
    /// The request's `_meta` (Claude's `claudecode/toolUseId`), or null.
    pub meta: Value,
}

impl Call {
    /// A required string argument.
    pub fn str(&self, key: &str) -> Result<&str, String> {
        self.args[key].as_str().ok_or_else(|| format!("{key} is required"))
    }

    /// A required path argument, resolved against the project root.
    pub fn path(&self, key: &str) -> Result<PathBuf, String> {
        Ok(self.resolve(self.str(key)?))
    }

    /// An optional path argument, resolved against the project root.
    pub fn opt_path(&self, key: &str) -> Option<PathBuf> {
        self.args[key].as_str().map(|p| self.resolve(p))
    }

    fn resolve(&self, p: &str) -> PathBuf {
        let p = Path::new(p);
        if p.is_absolute() { p.to_path_buf() } else { self.session.root.join(p) }
    }
}

/// Answers a call once. Dropped unanswered, it answers with an error, so an
/// agent never waits on a handler that lost it.
pub struct Reply(Option<Answer>);

impl Reply {
    pub fn new(f: impl FnOnce(Result<String, String>) + Send + 'static) -> Self {
        Self(Some(Box::new(f)))
    }

    pub fn text(self, text: impl Into<String>) {
        self.done(Ok(text.into()));
    }

    pub fn error(self, error: impl Into<String>) {
        self.done(Err(error.into()));
    }

    pub fn done(mut self, result: Result<String, String>) {
        if let Some(f) = self.0.take() {
            f(result);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f(Err("the tool gave no answer".into()));
        }
    }
}
