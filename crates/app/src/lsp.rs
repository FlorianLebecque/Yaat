//! The open project's language servers (`yaat_lsp`): one per program, started
//! when a file it serves opens, fed every open file's text, and holding the
//! diagnostics they report. Editors read it; a project switch replaces it, and
//! the old servers stop with it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AppContext, Context, Entity, Global};
use serde::{Deserialize, Serialize};
use yaat_core::syntax::Language;
use yaat_lsp::{Client, Diagnostic, ServerEvent, servers};

use crate::registry::{self, Module, Registry};

/// `"lsp"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspSettings {
    pub enabled: bool,
    /// `"php: phpactor language-server"`: another server than the usual one.
    pub servers: Vec<String>,
}

impl Default for LspSettings {
    fn default() -> Self {
        Self { enabled: true, servers: Vec::new() }
    }
}

impl yaat_core::settings::Settings for LspSettings {
    const NAMESPACE: &'static str = "lsp";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field {
                key: "enabled",
                title: "Language servers",
                help: "Errors, hover and go to definition from each language's server.",
                kind: Kind::Toggle,
            },
            Field {
                key: "servers",
                title: "Servers",
                help: "Another server for a language, as \"php: phpactor language-server\".",
                kind: Kind::List,
            },
        ]
    };
}

pub struct LspModule;

impl Module for LspModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<LspSettings>();
    }
}

enum Server {
    /// Started, still in its handshake: files opened meanwhile wait.
    Starting(Vec<PathBuf>),
    Ready(Arc<Client>),
    /// Not found, or stopped: not tried again until the project reopens.
    Failed,
}

/// A file a server was told about.
struct Doc {
    server: String,
    language_id: &'static str,
    /// The buffer version last sent, and the text, for a late handshake.
    version: u64,
    text: String,
}

pub struct Lsp {
    root: PathBuf,
    servers: HashMap<String, Server>,
    docs: HashMap<PathBuf, Doc>,
    diagnostics: HashMap<PathBuf, Vec<Diagnostic>>,
}

struct LspGlobal(Entity<Lsp>);

impl Global for LspGlobal {}

impl Lsp {
    /// Starts afresh for the project at `root`: the previous project's
    /// servers stop once nothing holds them.
    pub fn install(root: PathBuf, cx: &mut App) {
        let lsp = cx.new(|_| Self { root, servers: HashMap::new(), docs: HashMap::new(), diagnostics: HashMap::new() });
        cx.set_global(LspGlobal(lsp));
    }

    pub fn global(cx: &App) -> Option<Entity<Lsp>> {
        cx.try_global::<LspGlobal>().map(|g| g.0.clone())
    }

    /// The problems a server reported in `path`.
    pub fn diagnostics(&self, path: &Path) -> &[Diagnostic] {
        self.diagnostics.get(path).map_or(&[], Vec::as_slice)
    }

    /// The ready server holding `path`.
    pub fn client(&self, path: &Path) -> Option<Arc<Client>> {
        match self.servers.get(&self.docs.get(path)?.server)? {
            Server::Ready(client) => Some(client.clone()),
            _ => None,
        }
    }

    /// The buffer of `path` is at `version` with `text`: the first time, the
    /// file opens with its server (started if need be); after, a change.
    /// `saved`: it was just written to disk.
    pub fn sync(&mut self, path: &Path, version: u64, text: impl FnOnce(&App) -> String, saved: bool, cx: &mut Context<Self>) {
        if let Some(doc) = self.docs.get_mut(path) {
            let changed = doc.version != version;
            if !changed && !saved {
                return;
            }
            doc.version = version;
            doc.text = text(cx);
            if let Some(Server::Ready(client)) = self.servers.get(&doc.server) {
                if changed {
                    client.did_change(path, version as i64, &doc.text);
                }
                if saved {
                    client.did_save(path, &doc.text);
                }
            }
            return;
        }
        let settings = registry::settings::<LspSettings>(cx, None);
        let Some(language) = Language::for_path(path) else { return };
        if !settings.enabled {
            return;
        }
        let Some(server) = servers::for_language(language.id(), &settings.servers) else { return };
        let key = server.key().to_string();
        let doc = Doc { server: key.clone(), language_id: server.language_id, version, text: text(cx) };
        match self.servers.get_mut(&key) {
            Some(Server::Ready(client)) => client.did_open(path, doc.language_id, version as i64, &doc.text),
            Some(Server::Starting(waiting)) => waiting.push(path.to_path_buf()),
            Some(Server::Failed) => {}
            None => {
                self.servers.insert(key.clone(), Server::Starting(vec![path.to_path_buf()]));
                self.start(key, server.command, cx);
            }
        }
        self.docs.insert(path.to_path_buf(), doc);
    }

    /// No tab shows `path` any more: its server forgets it, and so do we,
    /// problems included. Opening it again opens it afresh.
    pub fn close(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(doc) = self.docs.remove(path) else { return };
        if let Some(Server::Ready(client)) = self.servers.get(&doc.server) {
            client.did_close(path);
        }
        if self.diagnostics.remove(path).is_some() {
            cx.notify();
        }
    }

    fn start(&mut self, key: String, command: Vec<String>, cx: &mut Context<Self>) {
        let (client, events) = match Client::spawn(&command, &self.root) {
            Ok(started) => started,
            Err(e) => {
                eprintln!("yaat: language server {}: {e:#}", command.join(" "));
                self.servers.insert(key, Server::Failed);
                return;
            }
        };
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let ready = client.initialize(&root).await;
            let k = key.clone();
            this.update(cx, |lsp, cx| {
                let waiting = match lsp.servers.remove(&k) {
                    Some(Server::Starting(waiting)) => waiting,
                    _ => Vec::new(),
                };
                if let Err(e) = ready {
                    eprintln!("yaat: language server {k}: {e:#}");
                    lsp.servers.insert(k, Server::Failed);
                    return;
                }
                for path in waiting {
                    if let Some(doc) = lsp.docs.get(&path) {
                        client.did_open(&path, doc.language_id, doc.version as i64, &doc.text);
                    }
                }
                lsp.servers.insert(k, Server::Ready(client));
                cx.notify();
            })
            .ok();
            // What it reports from now on, until it stops.
            while let Ok(event) = events.recv().await {
                let gone = this
                    .update(cx, |lsp, cx| match event {
                        ServerEvent::Diagnostics { path, diagnostics } => {
                            lsp.diagnostics.insert(path, diagnostics);
                            cx.notify();
                        }
                        ServerEvent::Exited => {
                            eprintln!("yaat: language server {key} stopped");
                            lsp.servers.insert(key.clone(), Server::Failed);
                            cx.notify();
                        }
                    })
                    .is_err();
                if gone {
                    break;
                }
            }
        })
        .detach();
    }
}
