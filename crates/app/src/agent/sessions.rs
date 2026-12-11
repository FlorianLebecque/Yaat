//! The Agents tab: the open agent sessions, then the project's past ones,
//! Claude Code's and OpenCode's, newest first. A past one reopens in a new
//! agent tab. A session working in another worktree than the project's
//! own shows that worktree's name. Below them, what Claude Code keeps in
//! the project's memory, newest first: it writes there on its own, so the
//! user sees and can open each memory to check it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use gpui::{Context, ElementId, EventEmitter, ScrollEvent, SharedString, Window, div, prelude::*, px};
use yaat_agent::{
    StoredSession, acp,
    claude::{history, memory},
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, ChipTone, PLUS_ICON, ScrollArea, button, chip, icon_button, line, list_row, section_header, tip},
    theme::{fonts, metrics, space},
};

use crate::{agent::view::Backend, git::Git, shell::layout::TabId};

/// How often the open agents' folders are read again: an agent can move
/// to a worktree in the middle of a turn.
const CWD_EVERY: Duration = Duration::from_secs(3);

/// An agent tab, as the workspace sees it.
#[derive(Clone, PartialEq)]
pub struct OpenAgent {
    pub tab: TabId,
    pub title: SharedString,
    pub session: Option<String>,
}

pub enum SessionsEvent {
    Focus(TabId),
    Reopen(String),
    New,
    /// A memory file, or the memory's index.
    Open(PathBuf),
}

pub struct SessionsView {
    root: PathBuf,
    open: Vec<OpenAgent>,
    /// Keyed as saved (`agent_view::Backend::key`).
    stored: Vec<StoredSession>,
    /// Where each open agent works now, by session key.
    cwds: HashMap<String, PathBuf>,
    memories: Vec<memory::Memory>,
    /// The memory's index, when Claude wrote one.
    index: Option<PathBuf>,
    scroll: ScrollArea,
    theme: Theme,
}

impl EventEmitter<SessionsEvent> for SessionsView {}
impl crate::shell::tab::Tab for SessionsView {}

impl SessionsView {
    pub fn new(root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            root,
            open: Vec::new(),
            stored: Vec::new(),
            cwds: HashMap::new(),
            memories: Vec::new(),
            index: None,
            scroll: ScrollArea::new(theme.style.row_h),
            theme,
        };
        view.reload(cx);
        view.watch_cwds(cx);
        view.read_memory(cx);
        crate::shell::watch::watch(
            cx,
            |this: &mut Self, _| memory::dir(&this.root).into_iter().collect(),
            |this, cx| this.read_memory(cx),
        );
        view
    }

    fn read_memory(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (memories, index) = cx
                .background_spawn(async move {
                    let index = memory::dir(&root).map(|d| d.join(memory::INDEX)).filter(|p| p.is_file());
                    (memory::list(&root), index)
                })
                .await;
            this.update(cx, |this, cx| {
                if (&this.memories, &this.index) != (&memories, &index) {
                    this.memories = memories;
                    this.index = index;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The agent tabs changed (one opened, closed, or started its session):
    /// the stored list may have too.
    pub fn set_open(&mut self, open: Vec<OpenAgent>, cx: &mut Context<Self>) {
        if self.open != open {
            self.open = open;
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let stored = cx
                .background_spawn(async move {
                    let mut all = history::sessions(&root);
                    all.extend(acp::opencode_sessions(&root).into_iter().map(|s| StoredSession {
                        id: Backend::OpenCode.key(&s.id),
                        ..s
                    }));
                    all.sort_by_key(|s| std::cmp::Reverse(s.modified));
                    all
                })
                .await;
            this.update(cx, |this, cx| {
                this.stored = stored;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the open Claude agents' folders every `CWD_EVERY`, off the UI
    /// thread, for as long as the view lives.
    fn watch_cwds(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((root, ids)) = this.update(cx, |this, _| {
                    let ids: Vec<String> = this
                        .open
                        .iter()
                        .filter_map(|a| a.session.clone())
                        .filter(|k| Backend::from_key(k).0 == Backend::Claude)
                        .collect();
                    (this.root.clone(), ids)
                }) else {
                    return;
                };
                let cwds = cx
                    .background_spawn(async move {
                        ids.into_iter().filter_map(|id| Some((id.clone(), history::session_cwd(&root, &id)?))).collect()
                    })
                    .await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.cwds != cwds {
                        this.cwds = cwds;
                        cx.notify();
                    }
                }) else {
                    return;
                };
                cx.background_executor().timer(CWD_EVERY).await;
            }
        })
        .detach();
    }

    /// Where session `key` works, when it is not the project's own folder:
    /// the worktree's name, its branch and folder for the tooltip, and
    /// whether that worktree is gone.
    fn worktree(&self, key: &str, cx: &gpui::App) -> Option<(String, String, bool)> {
        let cwd = self.cwds.get(key).or_else(|| self.stored.iter().find(|s| s.id == key)?.cwd.as_ref())?;
        let git = Git::global(cx);
        let trees = git.as_ref().map(|g| g.read(cx).repos.iter().flat_map(|r| r.worktrees.clone()).collect::<Vec<_>>());
        worktree_of(cwd, &self.root, &trees.unwrap_or_default())
    }

    fn row(
        &self,
        id: ElementId,
        title: SharedString,
        worktree: Option<(String, String, bool)>,
        detail: SharedString,
    ) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        list_row(&t, id.clone(), 0., false)
            .gap(px(space::S8))
            .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(title))
            .children(worktree.map(|(name, about, gone)| {
                div()
                    .id(ElementId::Name(format!("{id}-worktree").into()))
                    .flex_shrink(1.)
                    .min_w_0()
                    .max_w(px(WORKTREE_MAX_W))
                    .tooltip(tip(about))
                    .child(
                        chip(&t, if gone { ChipTone::Neutral } else { ChipTone::Accent })
                            .text_size(px(fonts::CAPTION))
                            .when(gone, |d| d.text_color(t.text_faint))
                            .child(line(SharedString::from(name))),
                    )
            }))
            .child(div().flex_none().text_color(t.text_faint).child(detail))
    }
}

/// A worktree chip's widest: the title keeps most of the row.
const WORKTREE_MAX_W: f32 = 140.;

/// The worktree `cwd` is in, unless it is the project's own folder (or one
/// below it outside any worktree): its name (the folder's, as
/// `.claude/worktrees/<name>`), a tooltip with its branch and folder, and
/// whether it is gone (no longer among `trees`, yet under the project's
/// `.claude/worktrees`).
fn worktree_of(cwd: &Path, root: &Path, trees: &[yaat_core::vcs::git::Worktree]) -> Option<(String, String, bool)> {
    let tree = trees.iter().filter(|w| cwd.starts_with(&w.path)).max_by_key(|w| w.path.components().count());
    match tree {
        // The project's own checkout, or a folder in it, unless that is a
        // removed worktree's folder (inside the checkout, but no checkout of its own).
        Some(w) if root.starts_with(&w.path) && !cwd.starts_with(root.join(".claude").join("worktrees")) => None,
        Some(w) if !root.starts_with(&w.path) => {
            let name = w.path.file_name()?.to_string_lossy().into_owned();
            let branch = w.branch.clone().unwrap_or_else(|| "detached".into());
            Some((name, format!("Working in {} on {branch}", w.path.display()), false))
        }
        _ => {
            let gone = root.join(".claude").join("worktrees");
            let name = cwd.strip_prefix(&gone).ok()?.components().next()?.as_os_str().to_string_lossy().into_owned();
            let about = format!("Worked in {}, since removed", gone.join(&name).display());
            Some((name, about, true))
        }
    }
}

/// "now", "5m", "3h", "2d" ago.
fn ago(at: SystemTime) -> String {
    let s = SystemTime::now().duration_since(at).unwrap_or(Duration::ZERO).as_secs();
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        self.scroll.tick(window, cx);
        let open = self.open.iter().map(|a| {
            let tab = a.tab;
            let worktree = a.session.as_deref().and_then(|k| self.worktree(k, cx));
            self.row(ElementId::NamedInteger("open-agent".into(), tab), a.title.clone(), worktree, "open".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Focus(tab))))
        });
        let past = self.stored.iter().filter(|s| !self.open.iter().any(|a| a.session.as_ref() == Some(&s.id)));
        let past = past.map(|s| {
            let id = s.id.clone();
            let title = s.title.lines().next().unwrap_or("").to_string();
            let detail = match Backend::from_key(&id).0 {
                Backend::Claude => ago(s.modified),
                b => format!("{} · {}", b.name(), ago(s.modified)),
            };
            let worktree = self.worktree(&id, cx);
            self.row(ElementId::Name(format!("stored-{id}").into()), title.into(), worktree, detail.into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Reopen(id.clone()))))
        });
        let past: Vec<_> = past.collect();
        let memories: Vec<_> = self
            .memories
            .iter()
            .map(|m| {
                let title = m.description.clone().unwrap_or_else(|| m.name.clone());
                let detail = match &m.kind {
                    Some(kind) => format!("{kind} · {}", ago(m.modified)),
                    None => ago(m.modified),
                };
                let path = m.path.clone();
                self.row(ElementId::Name(format!("memory-{}", m.path.display()).into()), title.into(), None, detail.into())
                    .tooltip(tip(m.name.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Open(path.clone()))))
            })
            .collect();
        let index = self.index.clone();
        self.scroll
            .render(
                "sessions",
                window,
                div()
                    .py(px(self.theme.style.row_inset))
                    .flex()
                    .flex_col()
                    .child(section_header(&self.theme, "Open").child(
                        icon_button(&self.theme, "new-agent", PLUS_ICON, self.theme.style.icon_button_small(), false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::New))),
                    ))
                    .children(open)
                    .child(section_header(&self.theme, "History"))
                    .when(past.is_empty(), |d| {
                        d.child(div().px(px(metrics::GAP)).text_color(self.theme.text_faint).child("No past sessions"))
                    })
                    .children(past)
                    .child(section_header(&self.theme, "Memory").children(index.map(|index| {
                        button(&self.theme, "memory-index", ButtonKind::Ghost, ButtonSize::Small, "Index")
                            .tooltip(tip("What Claude reads of its memory first"))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Open(index.clone()))))
                    })))
                    .when(memories.is_empty(), |d| {
                        d.child(div().px(px(metrics::GAP)).text_color(self.theme.text_faint).child("Claude has kept nothing here yet"))
                    })
                    .children(memories),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .font_family(self.theme.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_buckets() {
        let now = SystemTime::now();
        assert_eq!(ago(now), "now");
        assert_eq!(ago(now - Duration::from_secs(300)), "5m");
        assert_eq!(ago(now - Duration::from_secs(7200)), "2h");
        assert_eq!(ago(now - Duration::from_secs(3 * 86400)), "3d");
    }

    #[test]
    fn worktree_names_only_other_checkouts() {
        let root = Path::new("/p");
        let tree = |path: &str, branch: &str, main: bool| yaat_core::vcs::git::Worktree {
            path: path.into(),
            branch: Some(branch.into()),
            main,
        };
        let trees = [tree("/p", "main", true), tree("/p/.claude/worktrees/scm", "feat/scm", false)];
        // The project itself, or a folder in it: nothing to say.
        assert_eq!(worktree_of(Path::new("/p"), root, &trees), None);
        assert_eq!(worktree_of(Path::new("/p/crates/app"), root, &trees), None);
        let (name, about, gone) = worktree_of(Path::new("/p/.claude/worktrees/scm/crates"), root, &trees).unwrap();
        assert_eq!((name.as_str(), gone), ("scm", false));
        assert!(about.contains("feat/scm"));
        // Removed since: still named, marked gone.
        assert_eq!(worktree_of(Path::new("/p/.claude/worktrees/old"), root, &trees).map(|w| (w.0, w.2)), Some(("old".into(), true)));
    }
}
