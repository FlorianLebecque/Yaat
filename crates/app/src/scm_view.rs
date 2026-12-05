//! The Source Control tab (Stele: project/scroll/architecture/git-integration):
//! one section per repo of the project, with its branch and its files in
//! conflict, staged, and changed but not staged. A file opens its diff.

use std::path::{Path, PathBuf};

use gpui::{Context, Hsla, ScrollEvent, SharedString, Window, div, prelude::*, px};
use yaat_core::git::{Change, FileStatus};
use yaat_ui::{
    Theme,
    components::{ScrollArea, line},
    theme::{fonts, metrics, space},
};

use crate::{
    git::{self, Git, Open, Repo},
    layout::DiffOf,
};

/// Which list a file is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Conflicted,
    Staged,
    Changes,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Conflicted => "Merge changes",
            Group::Staged => "Staged changes",
            Group::Changes => "Changes",
        }
    }
}

/// The files of `group` in a repo's status, with the change shown for each.
pub fn files(repo: &Repo, group: Group) -> Vec<(&FileStatus, Change)> {
    repo.status
        .files
        .iter()
        .filter_map(|f| {
            let change = match (group, f.staged, f.unstaged) {
                (Group::Conflicted, _, Some(Change::Conflicted)) => Change::Conflicted,
                (_, _, Some(Change::Conflicted | Change::Ignored)) => return None,
                (Group::Staged, Some(c), _) => c,
                (Group::Changes, _, Some(c)) => c,
                _ => return None,
            };
            Some((f, change))
        })
        .collect()
}

pub struct ScmView {
    scroll: ScrollArea,
    theme: Theme,
}

impl ScmView {
    pub fn new(theme: Theme, cx: &mut Context<Self>) -> Self {
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        }
        Self { scroll: ScrollArea::new(22.), theme }
    }
}

/// A change's letter and colour, as the file tree tints it.
fn badge(t: &Theme, change: Change) -> (&'static str, Hsla) {
    match change {
        Change::Modified => ("M", t.ansi[3]),
        Change::TypeChanged => ("T", t.ansi[3]),
        Change::Added => ("A", t.ansi[2]),
        Change::Untracked => ("U", t.ansi[2]),
        Change::Renamed => ("R", t.ansi[2]),
        Change::Copied => ("C", t.ansi[2]),
        Change::Deleted => ("D", t.ansi[1]),
        Change::Conflicted => ("!", t.ansi[5]),
        Change::Ignored => ("I", t.text_faint),
    }
}

/// What a click on a file opens: its diff, or the file itself when there
/// is nothing to compare it with (new, in conflict).
fn opens(root: &Path, repo: &Repo, f: &FileStatus, group: Group, change: Change) -> Open {
    let path: PathBuf = repo.shown.join(&f.path);
    match (group, change) {
        (Group::Conflicted, _) | (Group::Changes, Change::Untracked) => Open::File(path),
        (Group::Staged, _) => Open::Tab(git::diff_tab(root, &path, DiffOf::Staged)),
        (Group::Changes, _) => Open::Tab(git::diff_tab(root, &path, DiffOf::Unstaged)),
    }
}

impl Render for ScmView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx.reduce_motion());
        let row_h = t.style.row_h;
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let git = Git::global(cx);
        let git = git.as_ref().map(|g| g.read(cx));
        let project = git.map(|g| g.root().to_path_buf()).unwrap_or_default();
        let repos = git.map(|g| g.repos.as_slice()).unwrap_or_default();
        if repos.is_empty() {
            rows.push(
                div().p(px(metrics::GAP)).text_color(t.text_muted).child("No git repository here.").into_any_element(),
            );
        }
        let caption = |text: String| {
            div()
                .h(px(row_h))
                .px(px(metrics::GAP))
                .flex()
                .items_center()
                .text_size(px(fonts::CAPTION))
                .text_color(t.text_muted)
                .font_family(t.style.font_label)
                .child(t.style.label(&text).into_owned())
        };
        let mut n = 0usize;
        for repo in repos {
            let name = match repo.shown.strip_prefix(&project) {
                Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
                _ => repo.shown.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            };
            let branch = repo.status.branch.name.clone().unwrap_or_else(|| "detached".into());
            rows.push(
                div()
                    .h(px(row_h))
                    .px(px(metrics::GAP))
                    .mt(px(space::S8))
                    .flex()
                    .items_center()
                    .gap(px(space::S8))
                    .child(div().text_color(t.text).child(name))
                    .child(div().text_color(t.text_faint).child(branch))
                    .into_any_element(),
            );
            for group in [Group::Conflicted, Group::Staged, Group::Changes] {
                let files = files(repo, group);
                if files.is_empty() {
                    continue;
                }
                rows.push(caption(format!("{} {}", group.title(), files.len())).into_any_element());
                for (f, change) in files {
                    let (letter, color) = badge(&t, change);
                    let file = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let dir = f.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                    let open = std::cell::Cell::new(Some(opens(&project, repo, f, group, change)));
                    n += 1;
                    rows.push(
                        div()
                            .id(("scm-file", n))
                            .h(px(row_h))
                            .mx(px(t.style.row_inset))
                            .px(px(metrics::GAP - t.style.row_inset))
                            .rounded(px(t.style.row_radius))
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .cursor_pointer()
                            .hover(|d| d.bg(t.card_hover))
                            .child(line(SharedString::from(file)).text_color(t.text))
                            .child(line(SharedString::from(dir)).flex_1().min_w_0().text_color(t.text_faint))
                            .child(div().w(px(space::S16)).flex_none().text_color(color).child(letter))
                            .on_click(move |_, window, cx| {
                                if let Some(open) = open.take() {
                                    git::open(open, window, cx);
                                }
                            })
                            .into_any_element(),
                    );
                }
            }
        }
        self.scroll
            .render("source-control", window, div().flex().flex_col().pb(px(metrics::GAP)).children(rows))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}
