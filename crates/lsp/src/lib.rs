//! Language servers over LSP: JSON-RPC on a server's stdin and stdout, read
//! on a thread of its own, without GPUI. A [`Client`] starts one server for
//! one project, keeps its open documents in sync, and answers what it asks;
//! what it reports unasked (diagnostics) arrives as [`ServerEvent`]s.

pub mod servers;

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
};

use anyhow::{Context as _, anyhow};
use async_channel::{Receiver, Sender};
use serde_json::{Value, json};

/// What a server sends unasked.
#[derive(Debug)]
pub enum ServerEvent {
    /// The problems in one file, replacing the ones it had.
    Diagnostics { path: PathBuf, diagnostics: Vec<Diagnostic> },
    /// Edits the server asks the editor to make (`workspace/applyEdit`,
    /// mostly from a code action's command).
    ApplyEdits(Vec<FileEdits>),
    /// The server stopped (it crashed, or was never found).
    Exited,
}

/// How a position's `character` counts: LSP's default is UTF-16 code units;
/// servers that can count bytes say so when asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16,
}

/// A place in a document: 0-based line, and `character` in the server's
/// encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range,
    pub severity: Severity,
    pub message: String,
    /// Who found it (`rustc`, `intelephense`), when the server says.
    pub source: Option<String>,
    /// Its code (`E0433`, `2322`), and the page explaining it.
    pub code: Option<String>,
    pub href: Option<String>,
    /// As sent: a code action request gives it back to the server.
    pub raw: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range,
}

/// A change a server asks for: `range` becomes `new_text`.
#[derive(Clone, Debug, PartialEq)]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

/// A server's edits to one file, against its text as the server knows it.
#[derive(Clone, Debug, PartialEq)]
pub struct FileEdits {
    pub path: PathBuf,
    pub edits: Vec<TextEdit>,
}

/// What can be renamed at a place: the range of the name, and the text to
/// offer (None: the text in the range).
#[derive(Clone, Debug, PartialEq)]
pub enum Renamable {
    Range { range: Range, placeholder: Option<String> },
    /// The server leaves it to the editor: the word there.
    Word,
    No,
}

/// One thing the server offers to type at a place.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionItem {
    pub label: String,
    /// LSP's `CompletionItemKind` (3 function, 6 variable, 14 keyword…).
    pub kind: Option<u8>,
    /// A signature or a type, shown beside the label.
    pub detail: Option<String>,
    /// What the typed word is matched against, and the server's order.
    pub filter_text: String,
    pub sort_text: String,
    /// The text put in, over `range` (None: the word before the caret).
    pub insert_text: String,
    pub range: Option<Range>,
    /// Elsewhere in the file, an import it needs; a server may only give
    /// them when the item is resolved.
    pub additional_edits: Vec<TextEdit>,
    /// The item as sent, to resolve it.
    pub raw: Value,
}

/// A fix or a refactoring a server offers at a place: edits to make, a
/// command for the server to run after, or both.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeAction {
    pub title: String,
    /// `quickfix`, `refactor.extract`, `source.organizeImports`…
    pub kind: Option<String>,
    /// The fix the server thinks best.
    pub preferred: bool,
    /// Why it cannot be applied here, when the server lists it anyway.
    pub disabled: Option<String>,
    pub edits: Vec<FileEdits>,
    /// Run by the server once the edits are made (`workspace/executeCommand`).
    pub command: Option<Value>,
    /// As sent, to resolve it.
    pub raw: Value,
}

/// A label a server shows inside the code (a type, a parameter's name),
/// before the character at `position`.
#[derive(Clone, Debug, PartialEq)]
pub struct InlayHint {
    pub position: Position,
    /// Its text, with the spaces the server asks for around it.
    pub label: String,
    /// LSP's `InlayHintKind`: 1 a type, 2 a parameter.
    pub kind: Option<u8>,
}

/// A completion answer; `incomplete`: ask again as the word grows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completions {
    pub items: Vec<CompletionItem>,
    pub incomplete: bool,
}

type Pending = Arc<Mutex<HashMap<i64, Sender<Result<Value, String>>>>>;

/// One running language server.
pub struct Client {
    stdin: Mutex<ChildStdin>,
    child: Mutex<Child>,
    next_id: AtomicI64,
    pending: Pending,
    utf8: AtomicBool,
    /// Set when the server completes: the characters that ask it at once.
    completion: OnceLock<Vec<char>>,
}

impl Client {
    /// Starts `command` in `root`. Requests can be sent at once; documents
    /// once [`initialize`](Self::initialize) has returned.
    pub fn spawn(command: &[String], root: &Path) -> anyhow::Result<(Arc<Self>, Receiver<ServerEvent>)> {
        let (program, args) = command.split_first().ok_or_else(|| anyhow!("empty server command"))?;
        let mut child = Command::new(program)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("cannot start {program}"))?;
        let stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let (events, rx) = async_channel::unbounded();
        let client = Arc::new(Self {
            stdin: Mutex::new(stdin),
            child: Mutex::new(child),
            next_id: AtomicI64::new(1),
            pending: Arc::default(),
            utf8: AtomicBool::new(false),
            completion: OnceLock::new(),
        });
        let reader = Arc::downgrade(&client);
        let pending = client.pending.clone();
        std::thread::Builder::new().name(format!("lsp-{program}")).spawn(move || {
            let mut stdout = BufReader::new(stdout);
            while let Some(message) = read_message(&mut stdout) {
                let Some(client) = reader.upgrade() else { break };
                client.dispatch(message, &events);
            }
            // Whatever was still waiting gets no answer.
            for (_, waiting) in pending.lock().unwrap().drain() {
                let _ = waiting.try_send(Err("the server stopped".into()));
            }
            let _ = events.try_send(ServerEvent::Exited);
        })?;
        Ok((client, rx))
    }

    /// The handshake: says what Yaat understands, learns how the server
    /// counts characters, then tells it to start.
    pub async fn initialize(&self, root: &Path) -> anyhow::Result<()> {
        let uri = path_to_uri(root);
        let name = root.file_name().map_or_else(|| "root".into(), |n| n.to_string_lossy().into_owned());
        let result = self
            .request(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": { "name": "yaat" },
                    "rootUri": uri,
                    "workspaceFolders": [{ "uri": uri, "name": name }],
                    "capabilities": {
                        "general": { "positionEncodings": ["utf-8", "utf-16"] },
                        "workspace": {
                        "configuration": true,
                        "workspaceFolders": true,
                        "workspaceEdit": { "documentChanges": true },
                        "applyEdit": true,
                    },
                        "textDocument": {
                            "synchronization": { "didSave": true },
                            "publishDiagnostics": {},
                            "hover": { "contentFormat": ["markdown", "plaintext"] },
                            "definition": { "linkSupport": true },
                            "formatting": {},
                            "references": {},
                            "rename": { "prepareSupport": true },
                            "inlayHint": {},
                            // Edits may come with the action or once it is picked.
                            "codeAction": {
                                "codeActionLiteralSupport": { "codeActionKind": { "valueSet": [
                                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                                    "refactor.rewrite", "source", "source.organizeImports",
                                ] } },
                                "isPreferredSupport": true,
                                "disabledSupport": true,
                                "dataSupport": true,
                                "resolveSupport": { "properties": ["edit"] },
                            },
                            // No snippets: what is inserted is plain text.
                            // Imports are asked for once an item is picked (rust-analyzer
                            // completes from crates not imported only then).
                            "completion": { "completionItem": {
                                "snippetSupport": false,
                                "resolveSupport": { "properties": ["additionalTextEdits"] },
                            } },
                        },
                    },
                }),
            )
            .recv()
            .await?
            .map_err(|e| anyhow!("initialize: {e}"))?;
        let utf8 = result["capabilities"]["positionEncoding"] == "utf-8";
        self.utf8.store(utf8, Ordering::Relaxed);
        let provider = &result["capabilities"]["completionProvider"];
        if provider.is_object() {
            let triggers = provider["triggerCharacters"].as_array().into_iter().flatten();
            let _ = self.completion.set(triggers.filter_map(|c| c.as_str()?.chars().next()).collect());
        }
        self.notify("initialized", json!({}));
        Ok(())
    }

    /// How this server counts characters in a line.
    pub fn encoding(&self) -> Encoding {
        if self.utf8.load(Ordering::Relaxed) { Encoding::Utf8 } else { Encoding::Utf16 }
    }

    /// Sends a request; the receiver gets its result, or the error's message.
    pub fn request(&self, method: &str, params: Value) -> Receiver<Result<Value, String>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = async_channel::bounded(1);
        self.pending.lock().unwrap().insert(id, tx);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        rx
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn did_open(&self, path: &Path, language_id: &str, version: i64, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({ "textDocument": { "uri": path_to_uri(path), "languageId": language_id, "version": version, "text": text } }),
        );
    }

    /// The whole new text: a change without a range is always understood.
    pub fn did_change(&self, path: &Path, version: i64, text: &str) {
        self.notify(
            "textDocument/didChange",
            json!({ "textDocument": { "uri": path_to_uri(path), "version": version }, "contentChanges": [{ "text": text }] }),
        );
    }

    pub fn did_save(&self, path: &Path, text: &str) {
        self.notify("textDocument/didSave", json!({ "textDocument": { "uri": path_to_uri(path) }, "text": text }));
    }

    pub fn did_close(&self, path: &Path) {
        self.notify("textDocument/didClose", json!({ "textDocument": { "uri": path_to_uri(path) } }));
    }

    /// Files changed on disk behind the server's back (an edit written to a
    /// file no tab shows).
    pub fn did_change_files(&self, paths: &[PathBuf]) {
        let changes: Vec<Value> = paths.iter().map(|p| json!({ "uri": path_to_uri(p), "type": 2 })).collect();
        self.notify("workspace/didChangeWatchedFiles", json!({ "changes": changes }));
    }

    /// What the server says about the symbol at `at`, as Markdown.
    pub async fn hover(&self, path: &Path, at: Position) -> anyhow::Result<Option<String>> {
        let result = self.request("textDocument/hover", position_params(path, at)).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(hover_markdown(&result["contents"]).filter(|s| !s.trim().is_empty()))
    }

    /// The characters that ask for completion as they are typed; None when
    /// the server does not complete.
    pub fn completion_triggers(&self) -> Option<&[char]> {
        self.completion.get().map(Vec::as_slice)
    }

    /// What could be typed at `at`; `trigger`: the character just typed
    /// that asked (None: the user asked, or a word is being typed).
    pub async fn completion(&self, path: &Path, at: Position, trigger: Option<char>) -> anyhow::Result<Completions> {
        let mut params = position_params(path, at);
        params["context"] = match trigger {
            Some(c) => json!({ "triggerKind": 2, "triggerCharacter": c.to_string() }),
            None => json!({ "triggerKind": 1 }),
        };
        let result = self.request("textDocument/completion", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(completions(&result))
    }

    /// The imports `item` needs, when the server left them to be asked for.
    pub async fn completion_imports(&self, item: &CompletionItem) -> anyhow::Result<Vec<TextEdit>> {
        if !item.additional_edits.is_empty() || item.raw.get("data").is_none() {
            return Ok(item.additional_edits.clone());
        }
        let result = self.request("completionItem/resolve", item.raw.clone()).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(completions(&json!([result])).items.pop().map(|i| i.additional_edits).unwrap_or_default())
    }

    /// Where the symbol at `at` is defined.
    pub async fn definition(&self, path: &Path, at: Position) -> anyhow::Result<Vec<Location>> {
        let result =
            self.request("textDocument/definition", position_params(path, at)).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(locations(&result))
    }

    /// How the server would format the whole file, indenting by
    /// `tab_size` spaces (or tabs). Ranges are against the text it was last sent.
    pub async fn formatting(&self, path: &Path, tab_size: u32, insert_spaces: bool) -> anyhow::Result<Vec<TextEdit>> {
        let params = json!({
            "textDocument": { "uri": path_to_uri(path) },
            "options": { "tabSize": tab_size, "insertSpaces": insert_spaces },
        });
        let result = self.request("textDocument/formatting", params).recv().await?.map_err(|e| anyhow!(e))?;
        let edit = |v: &Value| Some(TextEdit { range: range(&v["range"])?, new_text: v["newText"].as_str()?.to_string() });
        Ok(result.as_array().map(|all| all.iter().filter_map(edit).collect()).unwrap_or_default())
    }

    /// Every place the symbol at `at` is used, its declaration included.
    pub async fn references(&self, path: &Path, at: Position) -> anyhow::Result<Vec<Location>> {
        let mut params = position_params(path, at);
        params["context"] = json!({ "includeDeclaration": true });
        let result = self.request("textDocument/references", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(locations(&result))
    }

    /// Whether the symbol at `at` can be renamed, and which text is its
    /// name. A server without `prepareRename` says Word.
    pub async fn prepare_rename(&self, path: &Path, at: Position) -> anyhow::Result<Renamable> {
        let result = self.request("textDocument/prepareRename", position_params(path, at)).recv().await?;
        Ok(match result {
            // No such method (an old server): try, and let rename answer.
            Err(_) => Renamable::Word,
            Ok(v) => renamable(&v),
        })
    }

    /// The edits that rename the symbol at `at` to `name`, in every file.
    pub async fn rename(&self, path: &Path, at: Position, name: &str) -> anyhow::Result<Vec<FileEdits>> {
        let mut params = position_params(path, at);
        params["newName"] = json!(name);
        let result = self.request("textDocument/rename", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(workspace_edit(&result))
    }

    /// The labels the server shows inside `range` (types, parameter names).
    pub async fn inlay_hints(&self, path: &Path, range: Range) -> anyhow::Result<Vec<InlayHint>> {
        let params = json!({ "textDocument": { "uri": path_to_uri(path) }, "range": range_json(range) });
        let result = self.request("textDocument/inlayHint", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(result.as_array().map(|all| all.iter().filter_map(inlay_hint).collect()).unwrap_or_default())
    }

    /// The fixes and refactorings for `range`, given the problems there.
    pub async fn code_actions(&self, path: &Path, range: Range, diagnostics: &[Diagnostic]) -> anyhow::Result<Vec<CodeAction>> {
        let params = json!({
            "textDocument": { "uri": path_to_uri(path) },
            "range": range_json(range),
            "context": { "diagnostics": diagnostics.iter().map(|d| d.raw.clone()).collect::<Vec<_>>(), "triggerKind": 1 },
        });
        let result = self.request("textDocument/codeAction", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(result.as_array().map(|all| all.iter().filter_map(code_action).collect()).unwrap_or_default())
    }

    /// `action` with its edits, when the server leaves them to be asked
    /// for once it is picked.
    pub async fn resolve_code_action(&self, action: CodeAction) -> anyhow::Result<CodeAction> {
        if !action.edits.is_empty() || action.command.is_some() || action.raw.get("data").is_none() {
            return Ok(action);
        }
        let result = self.request("codeAction/resolve", action.raw.clone()).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(code_action(&result).unwrap_or(action))
    }

    /// Runs a server's command; the edits it makes come as
    /// [`ServerEvent::ApplyEdits`].
    pub async fn execute_command(&self, command: &Value) -> anyhow::Result<()> {
        let params = json!({ "command": command["command"], "arguments": command.get("arguments").cloned().unwrap_or(json!([])) });
        self.request("workspace/executeCommand", params).recv().await?.map_err(|e| anyhow!(e))?;
        Ok(())
    }

    fn send(&self, message: &Value) {
        let body = message.to_string();
        let mut stdin = self.stdin.lock().unwrap();
        // A server that died is reported by the reader; nothing to do here.
        let _ = write!(stdin, "Content-Length: {}\r\n\r\n{body}", body.len()).and_then(|_| stdin.flush());
    }

    fn dispatch(&self, message: Value, events: &Sender<ServerEvent>) {
        let method = message["method"].as_str();
        match (method, message.get("id")) {
            // A response to one of ours.
            (None, Some(id)) => {
                let Some(waiting) = id.as_i64().and_then(|id| self.pending.lock().unwrap().remove(&id)) else { return };
                let result = match message.get("error") {
                    // Cancelled, or asked while the server was still busy
                    // (indexing): no answer yet, not a failure.
                    Some(e) if matches!(e["code"].as_i64(), Some(-32802..=-32800)) => Ok(Value::Null),
                    Some(e) => Err(e["message"].as_str().unwrap_or("error").to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = waiting.try_send(result);
            }
            // A request of the server's: settings are left to the server's
            // defaults (one null per item asked), anything else is accepted.
            (Some(method), Some(id)) => {
                let result = match method {
                    // Made by the editor; a server waits for no more than the word.
                    "workspace/applyEdit" => {
                        let _ = events.try_send(ServerEvent::ApplyEdits(workspace_edit(&message["params"]["edit"])));
                        json!({ "applied": true })
                    }
                    "workspace/configuration" => {
                        Value::Array(vec![Value::Null; message["params"]["items"].as_array().map_or(0, Vec::len)])
                    }
                    "workspace/workspaceFolders" => Value::Null,
                    _ => Value::Null,
                };
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": result }));
            }
            (Some("textDocument/publishDiagnostics"), None) => {
                let params = &message["params"];
                let Some(path) = params["uri"].as_str().and_then(uri_to_path) else { return };
                let diagnostics =
                    params["diagnostics"].as_array().map(|d| d.iter().filter_map(diagnostic).collect()).unwrap_or_default();
                let _ = events.try_send(ServerEvent::Diagnostics { path, diagnostics });
            }
            _ => {}
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.lock().unwrap().kill();
    }
}

/// Reads one `Content-Length` framed message; None at the end of the stream.
fn read_message(input: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut length = None;
        loop {
            let mut header = String::new();
            if input.read_line(&mut header).ok()? == 0 {
                return None;
            }
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            if let Some(n) = header.strip_prefix("Content-Length:") {
                length = n.trim().parse::<usize>().ok();
            }
        }
        let Some(length) = length else { continue };
        let mut body = vec![0; length];
        input.read_exact(&mut body).ok()?;
        // A message that does not parse is skipped, not fatal.
        if let Ok(value) = serde_json::from_slice(&body) {
            return Some(value);
        }
    }
}

fn position_params(path: &Path, at: Position) -> Value {
    json!({ "textDocument": { "uri": path_to_uri(path) }, "position": { "line": at.line, "character": at.character } })
}

fn position(v: &Value) -> Option<Position> {
    Some(Position { line: v["line"].as_u64()? as u32, character: v["character"].as_u64()? as u32 })
}

fn range(v: &Value) -> Option<Range> {
    Some(Range { start: position(&v["start"])?, end: position(&v["end"])? })
}

fn diagnostic(v: &Value) -> Option<Diagnostic> {
    Some(Diagnostic {
        range: range(&v["range"])?,
        severity: match v["severity"].as_u64() {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            // Unsaid counts as an error, as editors do.
            _ => Severity::Error,
        },
        message: v["message"].as_str()?.to_string(),
        source: v["source"].as_str().map(str::to_string),
        code: match &v["code"] {
            Value::String(c) => Some(c.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        },
        href: v["codeDescription"]["href"].as_str().map(str::to_string),
        raw: v.clone(),
    })
}

/// A quoted name or type at least this long goes on its own lines, as a
/// code block.
const LONG_CODE: usize = 48;

/// A problem's message as Markdown that reads well (after VS Code's Pretty
/// TypeScript Errors): each line of it kept, names and types the server
/// quotes (`'string'`, `"x"`, `` `Vec<u8>` ``) shown as code, long ones as
/// blocks, the rest escaped; then who found it and its code, linked to the
/// page explaining it when the server gives one.
pub fn readable(d: &Diagnostic) -> String {
    // A code span the server ends with blank lines (rust-analyzer's
    // `use x;\n\n`) closes on its own line.
    let message = if d.message.matches('`').count().is_multiple_of(2) {
        d.message.split('`').enumerate().map(|(i, part)| if i % 2 == 1 { part.trim_end() } else { part }).collect::<Vec<_>>().join("`")
    } else {
        d.message.clone()
    };
    let mut lines: Vec<String> = Vec::new();
    for line in message.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()) {
        lines.extend(readable_line(line));
    }
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let block = line.starts_with("```");
        let prev_block = i > 0 && lines[i - 1].starts_with("```");
        if i > 0 {
            // Lines of one message break, not new paragraphs; blocks stand apart.
            out.push_str(if block || prev_block { "\n\n" } else { "\\\n" });
        }
        out.push_str(line);
    }
    let code = d.code.as_deref().map(|c| match &d.href {
        Some(href) => format!("[{}]({href})", escape(c)),
        None => escape(c),
    });
    let by = match (d.source.as_deref(), code) {
        (Some(s), Some(c)) => Some(format!("{}({c})", escape(s))),
        (Some(s), None) => Some(escape(s)),
        (None, Some(c)) => Some(c),
        (None, None) => None,
    };
    if let Some(by) = by {
        out.push_str(&format!("\n\n*{by}*"));
    }
    out
}

/// One line of a message: its text escaped and its quoted parts as code; a
/// long quoted part splits it, as a code block between the text around it.
fn readable_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut text = String::new();
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        if let Some(end) = quoted_end(line, &chars, i) {
            let inner = &line[at + c.len_utf8()..chars[end].0];
            if inner.chars().count() >= LONG_CODE {
                if !text.trim().is_empty() {
                    out.push(text.trim_end().to_string());
                }
                text.clear();
                out.push(format!("```\n{inner}\n```"));
            } else {
                text.push_str(&code_span(inner));
            }
            i = end + 1;
            continue;
        }
        text.push_str(&escape(&c.to_string()));
        i += 1;
    }
    if !text.trim().is_empty() || out.is_empty() {
        out.push(text.trim().to_string());
    }
    out
}

/// Where a quote opening at `chars[i]` closes: a quote (`'`, `"`, or a
/// backtick) after the line's start, a space or an opening bracket, closed
/// by the same quote before its end, a space or punctuation. An apostrophe
/// inside a word (`can't`) opens nothing.
fn quoted_end(line: &str, chars: &[(usize, char)], i: usize) -> Option<usize> {
    let q = chars[i].1;
    if !matches!(q, '\'' | '"' | '`') {
        return None;
    }
    if i > 0 && !matches!(chars[i - 1].1, ' ' | '(' | '[' | '{' | ':' | ',') {
        return None;
    }
    let end = (i + 1..chars.len()).find(|&j| {
        chars[j].1 == q && chars.get(j + 1).is_none_or(|&(_, n)| n.is_whitespace() || ".,;:)]}!?".contains(n))
    })?;
    // Nothing inside, or a sentence rather than a name: leave it be.
    let inner = &line[chars[i].0 + 1..chars[end].0];
    (end > i + 1 && !inner.contains(". ")).then_some(end)
}

/// `text` as inline code, fenced with enough backticks to hold its own.
fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// `text` with Markdown's punctuation escaped, to read as written.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\`*_[]<>#|~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn range_json(r: Range) -> Value {
    json!({
        "start": { "line": r.start.line, "character": r.start.character },
        "end": { "line": r.end.line, "character": r.end.character },
    })
}

/// An `InlayHint`: its label a string or parts, padded as asked.
fn inlay_hint(v: &Value) -> Option<InlayHint> {
    let text = match &v["label"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["value"].as_str()).collect(),
        _ => return None,
    };
    if text.trim().is_empty() {
        return None;
    }
    let pad = |key: &str| if v[key].as_bool() == Some(true) { " " } else { "" };
    Some(InlayHint {
        position: position(&v["position"])?,
        label: format!("{}{text}{}", pad("paddingLeft"), pad("paddingRight")),
        kind: v["kind"].as_u64().map(|k| k as u8),
    })
}

/// A `CodeAction`, or a bare `Command` (a title and a command to run).
fn code_action(v: &Value) -> Option<CodeAction> {
    let title = v["title"].as_str()?.to_string();
    let command = match &v["command"] {
        // A bare `Command`: its `command` is the command's name.
        Value::String(_) => Some(v.clone()),
        c if c.is_object() => Some(c.clone()),
        _ => None,
    };
    Some(CodeAction {
        title,
        kind: v["kind"].as_str().map(str::to_string),
        preferred: v["isPreferred"].as_bool() == Some(true),
        disabled: v["disabled"]["reason"].as_str().map(str::to_string),
        edits: v.get("edit").map(workspace_edit).unwrap_or_default(),
        command,
        raw: v.clone(),
    })
}

/// A definition or references result: one `Location`, a list of them, or
/// `LocationLink`s.
fn locations(v: &Value) -> Vec<Location> {
    let one = |v: &Value| {
        let (uri, r) = match v.get("targetUri") {
            Some(uri) => (uri, v.get("targetSelectionRange").unwrap_or(&v["targetRange"])),
            None => (&v["uri"], &v["range"]),
        };
        Some(Location { path: uri_to_path(uri.as_str()?)?, range: range(r)? })
    };
    match v {
        Value::Array(all) => all.iter().filter_map(one).collect(),
        Value::Object(_) => one(v).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// A completion result: a list of items, or a `CompletionList`.
fn completions(v: &Value) -> Completions {
    let (items, incomplete) = match v {
        Value::Array(items) => (items.as_slice(), false),
        _ => (v["items"].as_array().map_or(&[][..], Vec::as_slice), v["isIncomplete"].as_bool() == Some(true)),
    };
    let item = |v: &Value| {
        let label = v["label"].as_str()?.to_string();
        let edit = &v["textEdit"];
        // A `TextEdit`, or an `InsertReplaceEdit`, of which the insert range.
        let over = range(&edit["range"]).or_else(|| range(&edit["insert"]));
        let text = |key: &str| v[key].as_str().map(str::to_string);
        Some(CompletionItem {
            kind: v["kind"].as_u64().map(|k| k as u8),
            detail: text("detail").filter(|d| !d.is_empty()),
            filter_text: text("filterText").unwrap_or_else(|| label.clone()),
            sort_text: text("sortText").unwrap_or_else(|| label.clone()),
            insert_text: edit["newText"].as_str().map(str::to_string).or_else(|| text("insertText")).unwrap_or_else(|| label.clone()),
            range: over,
            additional_edits: v["additionalTextEdits"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|e| Some(TextEdit { range: range(&e["range"])?, new_text: e["newText"].as_str()?.to_string() }))
                .collect(),
            label,
            raw: v.clone(),
        })
    };
    Completions { items: items.iter().filter_map(item).collect(), incomplete }
}

fn renamable(v: &Value) -> Renamable {
    if v.is_null() {
        return Renamable::No;
    }
    if v["defaultBehavior"].as_bool() == Some(true) {
        return Renamable::Word;
    }
    match (range(v), range(&v["range"])) {
        (Some(range), _) => Renamable::Range { range, placeholder: None },
        (None, Some(range)) => Renamable::Range { range, placeholder: v["placeholder"].as_str().map(str::to_string) },
        _ => Renamable::Word,
    }
}

/// A `WorkspaceEdit`'s text edits by file, from `changes` or
/// `documentChanges` (whose file creations, renames and deletions are left
/// out: Yaat does not offer them).
pub fn workspace_edit(v: &Value) -> Vec<FileEdits> {
    let edits = |list: &Value| -> Vec<TextEdit> {
        list.as_array()
            .map(|all| {
                all.iter()
                    .filter_map(|e| Some(TextEdit { range: range(&e["range"])?, new_text: e["newText"].as_str()?.to_string() }))
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out: Vec<FileEdits> = Vec::new();
    let mut add = |uri: &Value, list: Vec<TextEdit>| {
        let Some(path) = uri.as_str().and_then(uri_to_path) else { return };
        match out.iter_mut().find(|f| f.path == path) {
            Some(f) => f.edits.extend(list),
            None => out.push(FileEdits { path, edits: list }),
        }
    };
    if let Some(changes) = v["documentChanges"].as_array() {
        for change in changes.iter().filter(|c| c.get("kind").is_none()) {
            add(&change["textDocument"]["uri"], edits(&change["edits"]));
        }
    } else if let Some(changes) = v["changes"].as_object() {
        for (uri, list) in changes {
            add(&Value::String(uri.clone()), edits(list));
        }
    }
    out.retain(|f| !f.edits.is_empty());
    out
}

/// A file's edits as byte ranges of `text`, in order.
pub fn to_byte_edits(text: &str, edits: &[TextEdit], encoding: Encoding) -> Vec<(std::ops::Range<usize>, String)> {
    let mut out: Vec<_> = edits
        .iter()
        .map(|e| (to_offset(text, e.range.start, encoding)..to_offset(text, e.range.end, encoding), e.new_text.clone()))
        .collect();
    out.sort_by_key(|(r, _)| (r.start, r.end));
    out
}

/// Hover contents as Markdown: `MarkupContent`, a `MarkedString` (plain, or
/// code in a language) or a list of them.
fn hover_markdown(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(all) => {
            let parts: Vec<String> = all.iter().filter_map(hover_markdown).collect();
            (!parts.is_empty()).then(|| parts.join("\n\n"))
        }
        Value::Object(o) => match (o.get("kind"), o.get("language")) {
            (Some(_), _) => o.get("value")?.as_str().map(str::to_string),
            (None, Some(lang)) => Some(format!("```{}\n{}\n```", lang.as_str()?, o.get("value")?.as_str()?)),
            _ => None,
        },
        _ => None,
    }
}

/// `text` with `edits` made (they do not overlap, as LSP requires).
pub fn apply_edits(text: &str, edits: &[TextEdit], encoding: Encoding) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (range, new) in to_byte_edits(text, edits, encoding) {
        let start = range.start.max(at);
        out.push_str(&text[at..start]);
        out.push_str(&new);
        at = range.end.max(start);
    }
    out.push_str(&text[at..]);
    out
}

/// `file://` and the path, with what URIs cannot hold percent-encoded.
pub fn path_to_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The path of a `file://` URI, percent-decoded.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let s = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        match (s[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (b, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    Some(PathBuf::from(String::from_utf8(out).ok()?))
}

/// The position of byte `offset` in `text`, counted as the server counts.
pub fn to_position(text: &str, offset: usize, encoding: Encoding) -> Position {
    let offset = offset.min(text.len());
    let line_start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let line = text[..line_start].matches('\n').count() as u32;
    let before = &text[line_start..offset];
    let character = match encoding {
        Encoding::Utf8 => before.len(),
        Encoding::Utf16 => before.encode_utf16().count(),
    } as u32;
    Position { line, character }
}

/// The byte offset in `text` of a server's position; past a line's end, its
/// end; past the last line, the text's end.
pub fn to_offset(text: &str, at: Position, encoding: Encoding) -> usize {
    let line_start: usize = text.split_inclusive('\n').take(at.line as usize).map(str::len).sum();
    if line_start >= text.len() && at.line > 0 && !text.ends_with('\n') {
        return text.len();
    }
    let line = text[line_start..].split('\n').next().unwrap_or("");
    let mut units = 0;
    for (i, c) in line.char_indices() {
        if units >= at.character as usize {
            return line_start + i;
        }
        units += match encoding {
            Encoding::Utf8 => c.len_utf8(),
            Encoding::Utf16 => c.len_utf16(),
        };
    }
    line_start + line.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_apply_together() {
        let at = |line, character| Position { line, character };
        let edit = |s, e, t: &str| TextEdit { range: Range { start: s, end: e }, new_text: t.into() };
        let text = "fn a(){\nlet x=1;\n}\n";
        // Given out of order, against the original text.
        let edits = [edit(at(1, 0), at(1, 0), "    "), edit(at(0, 6), at(0, 6), " "), edit(at(1, 5), at(1, 6), " = ")];
        assert_eq!(apply_edits(text, &edits, Encoding::Utf16), "fn a() {\n    let x = 1;\n}\n");
    }

    #[test]
    fn frames_are_read_one_by_one() {
        let a = r#"{"jsonrpc":"2.0","id":1,"result":null}"#;
        let b = r#"{"jsonrpc":"2.0","method":"x"}"#;
        let input = format!("Content-Length: {}\r\nContent-Type: x\r\n\r\n{a}Content-Length: {}\r\n\r\n{b}", a.len(), b.len());
        let mut input = BufReader::new(input.as_bytes());
        assert_eq!(read_message(&mut input).unwrap()["id"], 1);
        assert_eq!(read_message(&mut input).unwrap()["method"], "x");
        assert!(read_message(&mut input).is_none());
    }

    #[test]
    fn positions_count_as_the_server_does() {
        let text = "fn é() {}\n  ab😀c\nlast";
        let c = text.find('c').unwrap();
        assert_eq!(to_position(text, c, Encoding::Utf16), Position { line: 1, character: 6 });
        assert_eq!(to_position(text, c, Encoding::Utf8), Position { line: 1, character: 8 });
        for enc in [Encoding::Utf8, Encoding::Utf16] {
            for offset in [0, 3, c, text.len()] {
                assert_eq!(to_offset(text, to_position(text, offset, enc), enc), offset, "{enc:?} {offset}");
            }
        }
        // Past a line's end, its end; past the last line, the text's end.
        assert_eq!(to_offset(text, Position { line: 0, character: 99 }, Encoding::Utf8), text.find('\n').unwrap());
        assert_eq!(to_offset(text, Position { line: 9, character: 0 }, Encoding::Utf8), text.len());
    }

    #[test]
    fn edits_become_byte_ranges_in_order() {
        let text = "let é = 1;\né + é";
        let at = |line, character| Position { line, character };
        let edit = |s: Position, e: Position| TextEdit { range: Range { start: s, end: e }, new_text: "x".into() };
        let edits = [edit(at(1, 4), at(1, 5)), edit(at(0, 4), at(0, 5)), edit(at(1, 0), at(1, 1))];
        let bytes = to_byte_edits(text, &edits, Encoding::Utf16);
        let ranges: Vec<_> = bytes.iter().map(|(r, _)| &text[r.clone()]).collect();
        assert_eq!(ranges, ["é", "é", "é"]);
        assert!(bytes.windows(2).all(|w| w[0].0.end <= w[1].0.start));
    }

    #[test]
    fn uris_round_trip() {
        let path = Path::new("/home/me/My Project/a#b.php");
        let uri = path_to_uri(path);
        assert_eq!(uri, "file:///home/me/My%20Project/a%23b.php");
        assert_eq!(uri_to_path(&uri).unwrap(), path);
    }

    #[test]
    fn results_are_read_in_their_shapes() {
        let at = json!({ "start": { "line": 1, "character": 2 }, "end": { "line": 1, "character": 5 } });
        let loc = json!({ "uri": "file:///a.rs", "range": at });
        let link = json!({ "targetUri": "file:///b.rs", "targetRange": at, "targetSelectionRange": at });
        assert_eq!(locations(&loc)[0].path, PathBuf::from("/a.rs"));
        assert_eq!(locations(&json!([link]))[0].path, PathBuf::from("/b.rs"));
        assert!(locations(&Value::Null).is_empty());
        assert_eq!(hover_markdown(&json!({ "kind": "markdown", "value": "**x**" })).unwrap(), "**x**");
        assert_eq!(hover_markdown(&json!([{ "language": "php", "value": "$a" }, "doc"])).unwrap(), "```php\n$a\n```\n\ndoc");
        let edit = |t: &str| json!({ "range": at, "newText": t });
        let changes = json!({ "changes": { "file:///a.rs": [edit("x")], "file:///b.rs": [] } });
        assert_eq!(workspace_edit(&changes), [FileEdits { path: "/a.rs".into(), edits: vec![TextEdit { range: range(&at).unwrap(), new_text: "x".into() }] }]);
        let docs = json!({ "documentChanges": [
            { "textDocument": { "uri": "file:///a.rs", "version": 1 }, "edits": [edit("x")] },
            { "kind": "create", "uri": "file:///c.rs" },
            { "textDocument": { "uri": "file:///a.rs", "version": 1 }, "edits": [edit("y")] },
        ] });
        let files = workspace_edit(&docs);
        assert_eq!((files.len(), files[0].edits.len()), (1, 2));
        assert_eq!(renamable(&Value::Null), Renamable::No);
        assert_eq!(renamable(&json!({ "defaultBehavior": true })), Renamable::Word);
        assert_eq!(renamable(&json!({ "range": at, "placeholder": "p" })), Renamable::Range { range: range(&at).unwrap(), placeholder: Some("p".into()) });
        assert!(matches!(renamable(&at), Renamable::Range { placeholder: None, .. }));
        let list = completions(&json!({ "isIncomplete": true, "items": [
            { "label": "push", "kind": 2, "textEdit": { "range": at, "newText": "push" }, "additionalTextEdits": [edit("use x;")] },
            { "label": "len", "insertText": "len()", "sortText": "0" },
            { "label": "map", "textEdit": { "insert": at, "replace": at, "newText": "map" } },
        ] }));
        assert!(list.incomplete);
        assert_eq!((list.items[0].kind, list.items[0].additional_edits.len()), (Some(2), 1));
        assert_eq!((list.items[1].insert_text.as_str(), list.items[1].range), ("len()", None));
        assert_eq!(list.items[2].range, range(&at));
        assert_eq!(completions(&json!([{ "label": "a" }])).items[0].filter_text, "a");
        let d = diagnostic(&json!({ "range": at, "message": "bad", "severity": 2 })).unwrap();
        assert_eq!((d.severity, d.message.as_str()), (Severity::Warning, "bad"));
        // Code actions: one with its edit, a bare command, one disabled.
        let fix = code_action(&json!({ "title": "Import", "kind": "quickfix", "isPreferred": true, "edit": changes })).unwrap();
        assert_eq!((fix.kind.as_deref(), fix.preferred, fix.edits.len(), fix.command), (Some("quickfix"), true, 1, None));
        let bare = code_action(&json!({ "title": "Run", "command": "x.run", "arguments": [1] })).unwrap();
        assert_eq!(bare.command.unwrap()["arguments"], json!([1]));
        let with = code_action(&json!({ "title": "Fix", "command": { "title": "Fix", "command": "x.fix" } })).unwrap();
        assert_eq!(with.command.unwrap()["command"], "x.fix");
        let off = code_action(&json!({ "title": "Extract", "disabled": { "reason": "No selection" } })).unwrap();
        assert_eq!(off.disabled.as_deref(), Some("No selection"));
        assert!(code_action(&json!({ "kind": "quickfix" })).is_none());
        // Inlay hints: a string label, or parts, padded as asked.
        let p = json!({ "line": 2, "character": 9 });
        let ty = inlay_hint(&json!({ "position": p, "label": ": i32", "kind": 1 })).unwrap();
        assert_eq!((ty.position, ty.label.as_str(), ty.kind), (Position { line: 2, character: 9 }, ": i32", Some(1)));
        let parts = json!({ "position": p, "label": [{ "value": "count" }, { "value": ":" }], "paddingRight": true });
        assert_eq!(inlay_hint(&parts).unwrap().label, "count: ");
        assert!(inlay_hint(&json!({ "position": p, "label": "" })).is_none());
    }

    fn problem(message: &str, source: Option<&str>, code: Value, href: Option<&str>) -> Diagnostic {
        let at = json!({ "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } });
        let mut v = json!({ "range": at, "message": message, "code": code });
        if let Some(s) = source {
            v["source"] = json!(s);
        }
        if let Some(h) = href {
            v["codeDescription"] = json!({ "href": h });
        }
        diagnostic(&v).unwrap()
    }

    #[test]
    fn messages_read_with_their_names_as_code() {
        // TypeScript quotes types in single quotes; an apostrophe stays one.
        let ts = problem("Type 'string' is not assignable to type 'number'. It can't be.", Some("ts"), json!(2322), None);
        assert_eq!(readable(&ts), "Type `string` is not assignable to type `number`. It can't be.\n\n*ts(2322)*");
        // rust-analyzer's backticks stay code; lines break; the code links.
        let rust = problem("cannot find type `HashMap<K, V>` in this scope\nuse of undeclared type", Some("rustc"), json!("E0433"), Some("https://doc.rust-lang.org/error_codes/E0433.html"));
        assert_eq!(
            readable(&rust),
            "cannot find type `HashMap<K, V>` in this scope\\\nuse of undeclared type\n\n*rustc([E0433](https://doc.rust-lang.org/error_codes/E0433.html))*"
        );
        // Markdown's punctuation outside code reads as written.
        assert_eq!(readable(&problem("__init__ is *not* <defined>", None, Value::Null, None)), "\\_\\_init\\_\\_ is \\*not\\* \\<defined\\>");
        let hint = problem("consider importing this struct: `use std::collections::HashMap;\n\n`", None, Value::Null, None);
        assert_eq!(readable(&hint), "consider importing this struct: `use std::collections::HashMap;`");
    }

    #[test]
    fn long_types_stand_as_blocks() {
        let long = "{ name: string; age: number; email: string; address: string }";
        let d = problem(&format!("Type '{long}' is missing 'id'."), None, Value::Null, None);
        assert_eq!(readable(&d), format!("Type\n\n```\n{long}\n```\n\nis missing `id`."));
        assert_eq!(code_span("a`b"), "``a`b``");
    }
}
