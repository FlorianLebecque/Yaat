//! A file's history tab (Stele: project/scroll/architecture/git-integration):
//! the commits that changed it, newest first, through renames. A commit
//! opens what it did to the file, under the name it had then. Read again
//! when the repo model changes (a new commit).

use std::path::PathBuf;

use gpui::{Context, ScrollEvent, SharedString, Window, div, prelude::*, px};
use yaat_core::git::{self as core_git, Commit};
use yaat_ui::{
    Theme,
    components::{ScrollArea, line},
    theme::{fonts, metrics, space},
};

use crate::{
    git::{self, Git, Open},
    layout::DiffOf,
};

pub struct HistoryView {
    /// The file, absolute.
    path: PathBuf,
    commits: Vec<(Commit, PathBuf)>,
    /// Where the file's repo is, as the project names it; None outside one.
    repo: Option<(PathBuf, PathBuf)>,
    read: bool,
    scroll: ScrollArea,
    theme: Theme,
}

impl HistoryView {
    pub fn new(path: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |this, _, cx| this.reload(cx)).detach();
        }
        let mut view = Self { path, commits: Vec::new(), repo: None, read: false, scroll: ScrollArea::new(22.), theme };
        view.reload(cx);
        view
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some((root, shown, rel)) = Git::global(cx).and_then(|g| {
            let r = g.read(cx).repo_of(&self.path)?;
            Some((r.root.clone(), r.shown.clone(), r.relative(&self.path)?))
        }) else {
            return;
        };
        self.repo = Some((root.clone(), shown));
        cx.spawn(async move |this, cx| {
            let commits = cx.background_executor().spawn(async move { core_git::file_history(&root, &rel) }).await;
            this.update(cx, |this, cx| {
                this.commits = commits;
                this.read = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx.reduce_motion());
        let project = Git::global(cx).map(|g| g.read(cx).root().to_path_buf()).unwrap_or_default();
        let now = crate::editor::now_secs();
        let note = match (&self.repo, self.read, self.commits.is_empty()) {
            (None, _, _) => Some("Not in a git repository."),
            (_, true, true) => Some("No commit has this file yet."),
            _ => None,
        };
        let rows = self.commits.iter().enumerate().map(|(i, (c, at))| {
            let shown = self.repo.as_ref().map(|(_, shown)| shown.join(at)).unwrap_or_default();
            let open =
                std::cell::Cell::new(Some(Open::Tab(git::diff_tab(&project, &shown, DiffOf::Commit(c.sha.clone())))));
            div()
                .id(("history", i))
                .mx(px(t.style.row_inset))
                .px(px(metrics::GAP - t.style.row_inset))
                .py(px(space::S4))
                .rounded(px(t.style.row_radius))
                .flex()
                .flex_col()
                .cursor_pointer()
                .hover(|d| d.bg(t.card_hover))
                .child(line(SharedString::from(c.summary.clone())).text_color(t.text))
                .child(
                    div()
                        .flex()
                        .gap(px(space::S8))
                        .text_size(px(fonts::CAPTION))
                        .text_color(t.text_faint)
                        .child(c.author.clone())
                        .child(core_git::ago(c.time, now))
                        .child(c.sha[..c.sha.len().min(7)].to_string())
                        // Renamed since: the name it had.
                        .when(shown != self.path, |d| d.child(at.display().to_string())),
                )
                .on_click(move |_, window, cx| {
                    if let Some(open) = open.take() {
                        git::open(open, window, cx);
                    }
                })
        });
        self.scroll
            .render(
                "file-history",
                window,
                div()
                    .flex()
                    .flex_col()
                    .py(px(space::S8))
                    .children(note.map(|n| div().px(px(metrics::GAP)).text_color(t.text_muted).child(n)))
                    .children(rows),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .bg(t.editor)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}
