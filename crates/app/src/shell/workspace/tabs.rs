//! A tab's view, made the first time the tab shows (`ensure_item`) and
//! subscribed to its events, and the title the tab shows.

use std::{path::Path, rc::Rc};

use gpui::{AnyView, App, Context, Entity, SharedString, prelude::*};

use super::{Origin, Workspace, chrome::notification_tag, menus};
use crate::{
    agent::sounds::Tune,
    agent::view::{AgentSettings, AgentView, AgentViewEvent},
    agent::sessions::{SessionsEvent, SessionsView},
    editor::{Editor, EditorEvent},
    files::projects::{ProjectsEvent, ProjectsView},
    files::tree::{FileTreeEvent, FileTreeView},
    lang::references::{ReferencesEvent, ReferencesView},
    shell::layout::{TabId, TabKind},
    shell::registry::{self, Registry},
    terminal::list::{TerminalsEvent, TerminalsView},
    terminal::view::{TerminalView, TerminalViewEvent},
    viewers::{self, ViewerHost},
};

pub(super) enum Item {
    Tree(Entity<FileTreeView>),
    Editor(Entity<Editor>),
    Agent(Entity<AgentView>),
    Sessions(Entity<SessionsView>),
    Terminal(Entity<TerminalView>),
    Terminals(Entity<TerminalsView>),
    Projects(Entity<ProjectsView>),
    References(Entity<ReferencesView>),
    Viewer(AnyView),
}

impl Item {
    pub(super) fn view(&self) -> AnyView {
        match self {
            Item::Tree(e) => e.clone().into(),
            Item::Editor(e) => e.clone().into(),
            Item::Agent(e) => e.clone().into(),
            Item::Sessions(e) => e.clone().into(),
            Item::Terminal(e) => e.clone().into(),
            Item::Terminals(e) => e.clone().into(),
            Item::Projects(e) => e.clone().into(),
            Item::References(e) => e.clone().into(),
            Item::Viewer(v) => v.clone(),
        }
    }
}

impl Workspace {
    pub(super) fn ensure_item(&mut self, tab: TabId, kind: &TabKind, cx: &mut Context<Self>) {
        if self.items.contains_key(&tab) {
            return;
        }
        let theme = self.theme;
        let item = match kind {
            TabKind::FileTree => {
                let (root, expanded) = (self.root.clone(), self.layout.expanded.clone());
                let view = cx.new(|cx| FileTreeView::new(root, &expanded, theme, cx));
                let sub = cx.subscribe(&view, |this, view, event, cx| match event {
                    FileTreeEvent::Open(path) => {
                        this.origin = Origin::User;
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::ExpandedChanged => {
                        this.layout.expanded = view.read(cx).expanded();
                        this.changed(cx);
                    }
                    FileTreeEvent::ContextMenu { path, is_dir, position } => {
                        let target = menus::MenuTarget::Entry { path: path.clone(), is_dir: *is_dir };
                        this.open_context_menu(target, *position, cx);
                    }
                    FileTreeEvent::Created { path, is_dir: false } => {
                        this.origin = Origin::User;
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::Created { .. } => {}
                    FileTreeEvent::Renamed { from, to } => this.moved(from, to, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Tree(view)
            }
            TabKind::File(relative) => {
                let buffer = self.buffer_for(self.root.join(relative), cx);
                let editor = cx.new(|cx| Editor::new(buffer, theme, cx));
                if let Some(folds) = self.layout.folds.get(&tab) {
                    editor.update(cx, |e, _| e.restore_folds(folds));
                }
                let sub = cx.subscribe(&editor, move |this, _, event, cx| match event {
                    // Go to definition in another file opens it there.
                    EditorEvent::OpenAt { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                    EditorEvent::Folds(lines) => {
                        if lines.is_empty() {
                            this.layout.folds.remove(&tab);
                        } else {
                            this.layout.folds.insert(tab, lines.clone());
                        }
                        this.changed(cx);
                    }
                    EditorEvent::References { symbol, found, encoding } => {
                        this.show_references(symbol, found, *encoding, cx)
                    }
                    EditorEvent::ApplyEdits { files, encoding } => this.apply_server_edits(files, *encoding, cx),
                    _ => {}
                });
                self.subscriptions.insert(tab, sub);
                Item::Editor(editor)
            }
            TabKind::Agent => {
                let root = self.root.clone();
                let view = cx.new(|cx| AgentView::new(root, theme, cx));
                let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                    AgentViewEvent::FileEdited { session, edit } => this.on_agent_edit(session, edit, cx),
                    AgentViewEvent::Titled(title) => {
                        let line = title.lines().next().unwrap_or("");
                        let short: String = line.chars().take(24).collect();
                        let short = if short.len() < line.len() { format!("{short}…") } else { short };
                        this.tab_titles.insert(tab, short.into());
                        cx.notify();
                    }
                    AgentViewEvent::Alert(tune) => {
                        if !this.layout.shows(tab) {
                            this.marks.insert(tab, *tune);
                            cx.notify();
                        }
                        // Yaat in the background: the desktop says it.
                        if cx.active_window().is_none() && registry::settings::<AgentSettings>(cx, None).notifications {
                            let project = this.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            let what = match tune {
                                Tune::Finished => "finished",
                                Tune::NeedsYou => "needs you",
                            };
                            cx.show_system_notification(gpui::SystemNotification {
                                // A newer word from the same agent replaces the last;
                            // clicking it brings the tab (`on_notification_click`).
                                tag: notification_tag(cx.entity_id(), tab).into(),
                                title: this.tab_title(tab, &TabKind::Agent),
                                body: format!("The agent {what}, in {project}.").into(),
                                actions: Vec::new(),
                            });
                        }
                    }
                    AgentViewEvent::Session(id) => {
                        if this.layout.sessions.get(&tab) != Some(id) {
                            this.layout.sessions.insert(tab, id.clone());
                            this.changed(cx);
                        }
                    }
                });
                self.subscriptions.insert(tab, sub);
                if let Some(id) = self.layout.sessions.get(&tab).cloned() {
                    view.update(cx, |v, cx| v.reopen(id, cx));
                }
                Item::Agent(view)
            }
            TabKind::Agents => {
                let view = cx.new(|cx| SessionsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    SessionsEvent::Focus(tab) => this.activate_tab(*tab, cx),
                    SessionsEvent::Reopen(id) => this.reopen_agent(id.clone(), cx),
                    SessionsEvent::New => this.new_agent(cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Sessions(view)
            }
            TabKind::Terminal => {
                let view = cx.new(|cx| TerminalView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                    TerminalViewEvent::Titled(title) => {
                        let short: String = title.chars().take(24).collect();
                        let short = if short.len() < title.len() { format!("{short}…") } else { short };
                        this.tab_titles.insert(tab, short.into());
                        cx.notify();
                    }
                    TerminalViewEvent::Exited => this.close_tab(tab, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Terminal(view)
            }
            TabKind::Projects => {
                let view = cx.new(|cx| ProjectsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    // The project chosen opens in this window in place of
                    // this one, whose layout is saved first.
                    ProjectsEvent::Open { path, new_window } => this.open_project(path, *new_window, cx),
                    ProjectsEvent::ContextMenu { path, is_project, position } => {
                        let target = menus::MenuTarget::Project { path: path.clone(), is_project: *is_project };
                        this.open_context_menu(target, *position, cx);
                    }
                    ProjectsEvent::Dismiss => {
                        this.refocus = true;
                        cx.notify();
                    }
                });
                self.subscriptions.insert(tab, sub);
                Item::Projects(view)
            }
            TabKind::Terminals => {
                let view = cx.new(|_| TerminalsView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    TerminalsEvent::Focus(tab) => {
                        this.focus_tab = Some(*tab);
                        this.activate_tab(*tab, cx);
                    }
                    TerminalsEvent::New => this.new_terminal(cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Terminals(view)
            }
            TabKind::SourceControl => {
                let workspace = cx.entity().downgrade();
                let open: crate::git::scm::OpenBuffers = Rc::new(move |under, cx| {
                    workspace
                        .read_with(cx, |w, _| {
                            w.buffers.iter().filter(|(p, _)| p.starts_with(under)).map(|(_, b)| b.clone()).collect()
                        })
                        .unwrap_or_default()
                });
                Item::Viewer(cx.new(|cx| crate::git::scm::ScmView::new(open, theme, cx)).into())
            }
            TabKind::GitGraph(path) => {
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::commit_graph::GraphView::new(path, theme, cx)).into())
            }
            TabKind::Issue(number) => {
                let workspace = cx.entity().downgrade();
                let set_title: crate::viewers::SetTitle = Rc::new(move |title, cx| {
                    workspace
                        .update(cx, |this, cx| {
                            this.tab_titles.insert(tab, title);
                            cx.notify();
                        })
                        .ok();
                });
                Item::Viewer(cx.new(|cx| crate::git::issues::IssueView::new(*number, set_title, theme, cx)).into())
            }
            TabKind::GitHistory(path) => {
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::history::HistoryView::new(path, theme, cx)).into())
            }
            TabKind::GitDiff { path, of } => {
                let workspace = cx.entity().downgrade();
                let full = self.root.join(path);
                let buffer: crate::git::diff::BufferFor =
                    Rc::new(move |cx| workspace.update(cx, |this, cx| this.buffer_for(full.clone(), cx)).ok());
                let path = self.root.join(path);
                Item::Viewer(cx.new(|cx| crate::git::diff::DiffView::new(path, of.clone(), buffer, theme, cx)).into())
            }
            TabKind::References => {
                let view = cx.new(|_| ReferencesView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    ReferencesEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::References(view)
            }
            TabKind::Problems => {
                let view = cx.new(|cx| crate::lang::problems::ProblemsView::new(self.root.clone(), theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    crate::lang::problems::ProblemsEvent::Open { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                });
                self.subscriptions.insert(tab, sub);
                Item::Viewer(view.into())
            }
            TabKind::Viewer { viewer, path } => {
                let workspace = cx.entity().downgrade();
                let (weak, full) = (workspace.clone(), self.root.join(path));
                let host = ViewerHost {
                    path: self.root.join(path),
                    theme,
                    buffer: Rc::new(move |cx| weak.update(cx, |this, cx| this.buffer_for(full.clone(), cx)).ok()),
                    set_title: Rc::new(move |title, cx| {
                        workspace
                            .update(cx, |this, cx| {
                                this.tab_titles.insert(tab, title);
                                cx.notify();
                            })
                            .ok();
                    }),
                };
                let Some(build) = cx.global::<Registry>().viewer_by_id(viewer).map(|v| v.build.clone()) else {
                    // Its module is gone (a layout from another build): the
                    // file opens as text instead.
                    eprintln!("scroll: no viewer {viewer}; showing {} as text", path.display());
                    let kind = TabKind::File(path.clone());
                    self.layout.tabs.insert(tab, kind.clone());
                    return self.ensure_item(tab, &kind, cx);
                };
                Item::Viewer(build(host, cx))
            }
        };
        self.items.insert(tab, item);
    }

    /// The tab that shows `path`: in viewer `viewer` (`Some("")`: the text
    /// editor), else in its default viewer, else in the text editor.
    pub(super) fn file_tab_kind(&self, path: &Path, viewer: Option<&str>, cx: &App) -> TabKind {
        let path = path.strip_prefix(&self.root).unwrap_or(path).to_path_buf();
        let registry = cx.global::<Registry>();
        let viewer = match viewer {
            Some("") => None,
            Some(id) => registry.viewer_by_id(id),
            None => viewers::default_for(registry.viewers(), &path),
        };
        match viewer {
            Some(v) => TabKind::Viewer { viewer: v.id.to_string(), path },
            None => TabKind::File(path),
        }
    }

    pub(super) fn tab_title(&self, tab: TabId, kind: &TabKind) -> SharedString {
        match kind {
            TabKind::FileTree => self
                .root
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".into())
                .into(),
            TabKind::File(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
                .into(),
            // An agent tab is named after its first prompt.
            TabKind::Agent => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| "Agent".into()),
            TabKind::Agents => "Agents".into(),
            // A shell may title its tab (the running command, the folder).
            TabKind::Terminal => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| "Terminal".into()),
            TabKind::Terminals => "Terminals".into(),
            TabKind::Projects => "Projects".into(),
            TabKind::SourceControl => "Source Control".into(),
            TabKind::Issue(number) => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| format!("#{number}").into()),
            TabKind::GitGraph(path) => match path.file_name() {
                Some(name) => format!("{} (graph)", name.to_string_lossy()).into(),
                None => "Commit Graph".into(),
            },
            TabKind::GitHistory(path) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                format!("{name} (history)").into()
            }
            TabKind::GitDiff { path, of } => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                match of {
                    crate::shell::layout::DiffOf::Unstaged => format!("{name} (changes)"),
                    crate::shell::layout::DiffOf::Staged => format!("{name} (staged)"),
                    crate::shell::layout::DiffOf::Commit(sha) => format!("{name} ({})", &sha[..sha.len().min(7)]),
                }
                .into()
            }
            TabKind::References => "References".into(),
            TabKind::Problems => "Problems".into(),
            // A viewer names its tab; until then, the file name.
            TabKind::Viewer { path, .. } => self.tab_titles.get(&tab).cloned().unwrap_or_else(|| {
                path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
            }),
        }
    }
}
