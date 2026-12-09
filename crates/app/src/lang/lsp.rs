//! The open project's language servers (`yaat_lsp`): one per program, started
//! when a file it serves opens, fed every open file's text, and holding the
//! diagnostics they report. Editors read it; a project switch replaces it, and
//! the old servers stop with it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{App, AppContext, Context, Entity, Global, SharedString, div, prelude::*, px};
use serde::{Deserialize, Serialize};
use yaat_core::text::syntax::Language;
use yaat_lsp::{Client, Diagnostic, Encoding, ServerEvent, Severity, servers};
use yaat_ui::{
    components::tip,
    theme::{metrics, space},
};

use crate::{
    lang::problems::{ProblemsEvent, ProblemsView},
    lang::references::{ReferencesEvent, ReferencesView},
    shell::registry::{self, Module, Registry, StatusSide, TabKindDef},
    shell::tab::Item,
};

/// Where the last symbol searched for is used.
pub const REFERENCES: &str = "references";
/// The project's problems, as its language servers report them.
pub const PROBLEMS: &str = "problems";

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
        r.tab_kind(TabKindDef {
            id: REFERENCES,
            panel: true,
            shows_file: false,
            title: std::rc::Rc::new(|_, _, _| "References".into()),
            build: std::rc::Rc::new(|w, tab, _, cx| {
                let theme = w.theme();
                let view = cx.new(|_| ReferencesView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    ReferencesEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
        r.tab_kind(TabKindDef {
            id: PROBLEMS,
            panel: true,
            shows_file: false,
            title: std::rc::Rc::new(|_, _, _| "Problems".into()),
            build: std::rc::Rc::new(|w, tab, _, cx| {
                let (root, theme) = (w.root().to_path_buf(), w.theme());
                let view = cx.new(|cx| ProblemsView::new(root, theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    ProblemsEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
        // Each project gets its own servers; the old ones stop with their store.
        r.on_project_open(|root, cx| {
            let lsp = Lsp::install(root.to_path_buf(), cx);
            cx.observe(&lsp, |_, _, cx| cx.notify()).detach();
            // Edits a server asks for (a code action's command) go through
            // the workspace, as a rename's do.
            cx.subscribe(&lsp, |w, _, event, cx| match event {
                LspEvent::ApplyEdits { files, encoding } => w.apply_server_edits(files, *encoding, cx),
            })
            .detach();
        });
        r.command("lsp.restart", "Restart Language Servers", |_, _, cx| {
            if let Some(lsp) = Lsp::global(cx) {
                lsp.update(cx, |lsp, cx| lsp.restart(cx));
            }
        });
        r.status_item("lsp.servers", StatusSide::Right, |s, cx| {
            let lsp = Lsp::global(cx)?;
            let states = lsp.read(cx).states();
            if states.is_empty() {
                return None;
            }
            let t = s.theme;
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S10))
                    .children(states.into_iter().map(|(name, state, why)| {
                        // Starting: faint; ready: like the text around; not running: red.
                        let color = match state {
                            ServerState::Starting => t.text_faint,
                            ServerState::Ready => t.text_muted,
                            ServerState::Failed => t.ansi[1],
                        };
                        let item = div()
                            .id(SharedString::from(name.clone()))
                            .flex()
                            .items_center()
                            .gap(px(space::S4))
                            .child(div().size(px(metrics::DOT)).rounded_full().bg(color))
                            .child(name);
                        match why {
                            Some(why) => item.tooltip(tip(why)),
                            None => item,
                        }
                    }))
                    .into_any_element(),
            )
        })
        .command("lsp.restart");
        r.command("lsp.problems", "Show Problems", |w, _, cx| w.show_problems(cx)).key("ctrl-shift-m");
        // The project's errors and warnings; a click lists them.
        r.status_item("lsp.problems", StatusSide::Left, |s, cx| {
            let lsp = Lsp::global(cx)?;
            let lsp = lsp.read(cx);
            if lsp.servers.is_empty() {
                return None;
            }
            let (errors, warnings) = lsp.counts();
            let t = s.theme;
            let count = |n: usize, color| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S4))
                    .child(div().size(px(metrics::DOT)).rounded_full().bg(if n > 0 { color } else { t.text_faint }))
                    .child(n.to_string())
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S10))
                    .child(count(errors, t.ansi[1]))
                    .child(count(warnings, t.warning))
                    .into_any_element(),
            )
        })
        .order(3)
        .command("lsp.problems");
    }
}

/// How a server is doing, for the status bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ServerState {
    Starting,
    Ready,
    Failed,
}

enum Server {
    /// Started, still in its handshake: files opened meanwhile wait.
    Starting(Vec<PathBuf>),
    Ready(Arc<Client>),
    /// Not found, or stopped (why): not tried again until the project reopens.
    Failed(String),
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
    /// Each file's problems, with how its server counts characters.
    diagnostics: HashMap<PathBuf, (Encoding, Vec<Diagnostic>)>,
}

/// What the store tells the workspace.
pub enum LspEvent {
    /// A server asked for these edits (`workspace/applyEdit`).
    ApplyEdits { files: Vec<yaat_lsp::FileEdits>, encoding: Encoding },
}

impl gpui::EventEmitter<LspEvent> for Lsp {}

struct LspGlobal(Entity<Lsp>);

impl Global for LspGlobal {}

impl Lsp {
    /// Starts afresh for the project at `root`: the previous project's
    /// servers stop once nothing holds them.
    pub fn install(root: PathBuf, cx: &mut App) -> Entity<Lsp> {
        let lsp = cx.new(|_| Self { root, servers: HashMap::new(), docs: HashMap::new(), diagnostics: HashMap::new() });
        cx.set_global(LspGlobal(lsp.clone()));
        lsp
    }

    /// Each server started, by program name, how it is doing, and why it failed.
    pub fn states(&self) -> Vec<(String, ServerState, Option<String>)> {
        let mut out: Vec<(String, ServerState, Option<String>)> = self
            .servers
            .iter()
            .map(|(key, server)| {
                let (state, why) = match server {
                    Server::Starting(_) => (ServerState::Starting, None),
                    Server::Ready(_) => (ServerState::Ready, None),
                    Server::Failed(why) => (ServerState::Failed, Some(why.clone())),
                };
                (key.clone(), state, why)
            })
            .collect();
        out.sort();
        out
    }

    pub fn global(cx: &App) -> Option<Entity<Lsp>> {
        cx.try_global::<LspGlobal>().map(|g| g.0.clone())
    }

    /// The problems a server reported in `path`.
    pub fn diagnostics(&self, path: &Path) -> &[Diagnostic] {
        self.diagnostics.get(path).map_or(&[], |(_, d)| d.as_slice())
    }

    /// Every file's problems, by path, with its server's encoding.
    pub fn all_diagnostics(&self) -> Vec<(&Path, Encoding, &[Diagnostic])> {
        let mut out: Vec<_> =
            self.diagnostics.iter().filter(|(_, (_, d))| !d.is_empty()).map(|(p, (e, d))| (p.as_path(), *e, d.as_slice())).collect();
        out.sort_by_key(|(p, ..)| *p);
        out
    }

    /// How many errors and warnings the project has.
    pub fn counts(&self) -> (usize, usize) {
        let all = self.diagnostics.values().flat_map(|(_, d)| d);
        all.fold((0, 0), |(e, w), d| match d.severity {
            Severity::Error => (e + 1, w),
            Severity::Warning => (e, w + 1),
            _ => (e, w),
        })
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
            Some(Server::Failed(_)) => {}
            None => {
                self.servers.insert(key.clone(), Server::Starting(vec![path.to_path_buf()]));
                self.start(key, server.command, cx);
            }
        }
        self.docs.insert(path.to_path_buf(), doc);
    }

    /// Stops every server and starts them afresh (one installed since, or
    /// stuck), opening the files they held again.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        let docs: Vec<(PathBuf, u64, String)> = self.docs.drain().map(|(path, d)| (path, d.version, d.text)).collect();
        self.servers.clear();
        self.diagnostics.clear();
        for (path, version, text) in docs {
            self.sync(&path, version, move |_| text, false, cx);
        }
        cx.notify();
    }

    /// Files were written outside any buffer: every server rereads them.
    pub fn files_changed(&self, paths: &[PathBuf]) {
        for server in self.servers.values() {
            if let Server::Ready(client) = server {
                client.did_change_files(paths);
            }
        }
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
                let why = format!("{}: {e:#}. Install it, or set lsp.servers in settings.", command.join(" "));
                eprintln!("yaat: language server {why}");
                self.servers.insert(key, Server::Failed(why));
                return;
            }
        };
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let ready = client.initialize(&root).await;
            let encoding = client.encoding();
            let k = key.clone();
            this.update(cx, |lsp, cx| {
                let waiting = match lsp.servers.remove(&k) {
                    Some(Server::Starting(waiting)) => waiting,
                    _ => Vec::new(),
                };
                if let Err(e) = ready {
                    eprintln!("yaat: language server {k}: {e:#}");
                    let why = format!("{k}: {e:#}");
                    lsp.servers.insert(k, Server::Failed(why));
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
                            lsp.diagnostics.insert(path, (encoding, diagnostics));
                            cx.notify();
                        }
                        ServerEvent::ApplyEdits(files) => cx.emit(LspEvent::ApplyEdits { files, encoding }),
                        ServerEvent::Exited => {
                            eprintln!("yaat: language server {key} stopped");
                            lsp.servers.insert(key.clone(), Server::Failed(format!("{key} stopped. Click to restart.")));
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
