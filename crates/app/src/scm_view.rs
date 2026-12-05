//! The Source Control tab (Stele: project/scroll/architecture/git-integration):
//! one section per repo of the project, with its branch and its files in
//! conflict, staged, and changed but not staged. A file opens its diff.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, Context, Div, Entity, Hsla, ScrollEvent, SharedString, Stateful, Window, div, prelude::*, px};
use yaat_core::git::{self as core_git, Change, FileStatus, StashOp, State};
use yaat_ui::{
    Theme,
    components::{ScrollArea, line},
    theme::{fonts, metrics, space},
};

use crate::{
    buffers::FileBuffer,
    editor::{Editor, EditorEvent},
    git::{self, Git, Open, Repo, RevealBranches},
    layout::{DiffOf, TabKind},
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

/// The open buffers of the files under a path (a file, or a repo's folder).
pub type OpenBuffers = Rc<dyn Fn(&Path, &mut App) -> Vec<Entity<FileBuffer>>>;

/// What Enter in a repo's branch field does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Naming {
    /// Makes a branch, from HEAD or from another one.
    New { from: Option<String> },
    /// Renames this branch.
    Rename(String),
}

/// How a commit is made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Commit,
    /// Replaces the last commit (keeping its message when the field is empty).
    Amend,
    /// Commits, then pushes.
    AndPush,
}

/// How long a destructive button waits for its second click.
const CONFIRM: Duration = Duration::from_secs(3);

pub struct ScmView {
    open_buffers: OpenBuffers,
    /// Each repo's commit message field, by its top folder.
    messages: std::collections::HashMap<PathBuf, Entity<Editor>>,
    /// Repos whose branches are shown, each one's branch field (a filter,
    /// or a name), and what Enter there does.
    branches_open: std::collections::HashSet<PathBuf>,
    /// Repos whose stashes are shown; stashes (by sha) whose files are, and
    /// those files once read.
    stashes_open: std::collections::HashSet<PathBuf>,
    stash_files: std::collections::HashMap<String, Vec<(Change, PathBuf)>>,
    /// Repos whose working trees are shown, and each one's field for a new
    /// working tree's branch.
    worktrees_open: std::collections::HashSet<PathBuf>,
    worktree_fields: std::collections::HashMap<PathBuf, Entity<Editor>>,
    branch_fields: std::collections::HashMap<PathBuf, Entity<Editor>>,
    naming: std::collections::HashMap<PathBuf, Naming>,
    /// A destructive button clicked once, and when: a second click soon
    /// after does it.
    armed: Option<(String, Instant)>,
    scroll: ScrollArea,
    theme: Theme,
}

impl ScmView {
    pub fn new(open_buffers: OpenBuffers, theme: Theme, cx: &mut Context<Self>) -> Self {
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        }
        Self {
            open_buffers,
            messages: Default::default(),
            branches_open: Default::default(),
            stashes_open: Default::default(),
            stash_files: Default::default(),
            worktrees_open: Default::default(),
            worktree_fields: Default::default(),
            branch_fields: Default::default(),
            naming: Default::default(),
            armed: None,
            scroll: ScrollArea::new(22.),
            theme,
        }
    }

    /// The commit message field of `repo`, made on first use; Enter commits.
    fn message(&mut self, repo: &Path, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(m) = self.messages.get(repo) {
            return m.clone();
        }
        let theme = self.theme;
        let field = cx.new(|cx| Editor::new_prompt(theme, cx).with_placeholder("Message (Enter to commit)"));
        let at = repo.to_path_buf();
        cx.subscribe(&field, move |this, _, event, cx| {
            if let EditorEvent::Submit = event {
                this.commit(at.clone(), How::Commit, cx);
            }
        })
        .detach();
        self.messages.insert(repo.to_path_buf(), field.clone());
        field
    }

    /// Commits in `repo` with its field's message (a smart commit when
    /// nothing is staged); the field empties once it worked.
    /// `how`: a plain commit, an amend, or a commit then a push.
    fn commit(&mut self, repo: PathBuf, how: How, cx: &mut Context<Self>) {
        let field = self.message(&repo, cx);
        let message = field.read(cx).text(cx);
        let Some(git) = Git::global(cx) else { return };
        let doing = match how {
            How::Commit => "Committing",
            How::Amend => "Amending",
            How::AndPush => "Committing and pushing",
        };
        git.update(cx, |git, cx| {
            git.act_then(
                &repo,
                doing,
                move |r| {
                    core_git::commit(r, &message, how == How::Amend)?;
                    if how == How::AndPush { core_git::push(r) } else { Ok(()) }
                },
                move |cx, worked| {
                    if worked {
                        field.update(cx, |f, cx| f.clear(cx));
                    }
                },
                cx,
            )
        });
    }

    /// The branch field of `repo`, made on first use: it filters the list as
    /// you type; Enter makes (or renames to) the name typed.
    fn branch_field(&mut self, repo: &Path, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(f) = self.branch_fields.get(repo) {
            return f.clone();
        }
        let theme = self.theme;
        let field = cx.new(|cx| Editor::new_field(theme, cx).with_placeholder("Filter, or a new branch's name"));
        let at = repo.to_path_buf();
        cx.subscribe(&field, move |this, field, event, cx| match event {
            EditorEvent::Submit => {
                let name = field.read(cx).text(cx).trim().to_string();
                if name.is_empty() {
                    return;
                }
                let naming = this.naming.remove(&at).unwrap_or(Naming::New { from: None });
                let done = field.clone();
                let op = move |r: &Path| match &naming {
                    Naming::New { from } => core_git::create_branch(r, &name, from.as_deref()),
                    Naming::Rename(old) => core_git::rename_branch(r, old, &name),
                };
                if let Some(git) = Git::global(cx) {
                    git.update(cx, |git, cx| {
                        git.act_then(
                            &at,
                            "Branching",
                            op,
                            move |cx, worked| {
                                if worked {
                                    done.update(cx, |f, cx| f.clear(cx));
                                }
                            },
                            cx,
                        )
                    });
                }
            }
            EditorEvent::Cancel => {
                this.naming.remove(&at);
                field.update(cx, |f, cx| f.clear(cx));
                cx.notify();
            }
            _ => cx.notify(),
        })
        .detach();
        self.branch_fields.insert(repo.to_path_buf(), field.clone());
        field
    }

    /// The field of `repo` naming a new working tree's branch; Enter makes
    /// it beside the repo.
    fn worktree_field(&mut self, repo: &Path, cx: &mut Context<Self>) -> Entity<Editor> {
        if let Some(f) = self.worktree_fields.get(repo) {
            return f.clone();
        }
        let theme = self.theme;
        let field = cx.new(|cx| Editor::new_field(theme, cx).with_placeholder("A new branch, for a new working tree"));
        let at = repo.to_path_buf();
        cx.subscribe(&field, move |_, field, event, cx| {
            if let EditorEvent::Submit = event {
                let branch = field.read(cx).text(cx).trim().to_string();
                if branch.is_empty() {
                    return;
                }
                let done = field.clone();
                let Some(git) = Git::global(cx) else { return };
                git.update(cx, |git, cx| {
                    git.act_then(
                        &at,
                        "Making a working tree",
                        move |r| core_git::add_worktree(r, &core_git::worktree_path(r, &branch), &branch),
                        move |cx, worked| {
                            if worked {
                                done.update(cx, |f, cx| f.clear(cx));
                            }
                        },
                        cx,
                    )
                });
            }
        })
        .detach();
        self.worktree_fields.insert(repo.to_path_buf(), field.clone());
        field
    }

    /// Stashes every change in `repo`, named by the commit field's text,
    /// which empties once it worked.
    fn stash(&mut self, repo: PathBuf, cx: &mut Context<Self>) {
        let field = self.message(&repo, cx);
        let message = field.read(cx).text(cx);
        let Some(git) = Git::global(cx) else { return };
        git.update(cx, |git, cx| {
            git.act_then(
                &repo,
                "Stashing",
                move |r| core_git::stash(r, &message),
                move |cx, worked| {
                    if worked {
                        field.update(cx, |f, cx| f.clear(cx));
                    }
                },
                cx,
            )
        });
    }

    /// Shows a stash's files (read off the UI thread), or hides them.
    fn toggle_stash(&mut self, repo: PathBuf, sha: String, cx: &mut Context<Self>) {
        if self.stash_files.remove(&sha).is_some() {
            return cx.notify();
        }
        cx.spawn(async move |this, cx| {
            let at = sha.clone();
            let files = cx.background_executor().spawn(async move { core_git::commit_files(&repo, &at) }).await;
            this.update(cx, |this, cx| {
                this.stash_files.insert(sha, files);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Undoes the last commit, its changes staged and its message back in
    /// the field to commit again.
    fn undo_commit(&mut self, repo: PathBuf, cx: &mut Context<Self>) {
        let field = self.message(&repo, cx);
        let Some(git) = Git::global(cx) else { return };
        let message = std::sync::Arc::new(std::sync::Mutex::new(None));
        let got = message.clone();
        git.update(cx, |git, cx| {
            git.act_then(
                &repo,
                "Undoing the last commit",
                move |r| {
                    *got.lock().unwrap() = Some(core_git::undo_commit(r)?);
                    Ok(())
                },
                move |cx, _| {
                    if let Some(m) = message.lock().unwrap().take() {
                        field.update(cx, |f, cx| {
                            f.clear(cx);
                            f.insert(&m, cx);
                        });
                    }
                },
                cx,
            )
        });
    }

    /// A destructive button's click: the first arms it, the second (soon
    /// after) says go.
    fn confirm(&mut self, key: String, cx: &mut Context<Self>) -> bool {
        let go = matches!(&self.armed, Some((k, at)) if *k == key && at.elapsed() < CONFIRM);
        self.armed = if go { None } else { Some((key, Instant::now())) };
        cx.notify();
        if !go {
            // Disarmed once its time is up.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(CONFIRM).await;
                this.update(cx, |_, cx| cx.notify()).ok();
            })
            .detach();
        }
        go
    }

    fn armed(&self, key: &str) -> bool {
        matches!(&self.armed, Some((k, at)) if k == key && at.elapsed() < CONFIRM)
    }

    /// Throws away the changes to `path` under `shown` (`None`: all of
    /// them), then takes the open buffers there from disk again.
    fn discard(&mut self, repo: PathBuf, shown: PathBuf, path: Option<PathBuf>, cx: &mut Context<Self>) {
        let under = path.as_ref().map_or(shown.clone(), |p| shown.join(p));
        let buffers = (self.open_buffers)(&under, cx);
        let Some(git) = Git::global(cx) else { return };
        git.update(cx, |git, cx| {
            git.act_then(
                &repo,
                "Discarding",
                move |r| core_git::discard(r, path.as_deref()),
                move |cx, _| {
                    for b in buffers {
                        b.update(cx, |f, cx| {
                            f.reload();
                            cx.notify();
                        });
                    }
                },
                cx,
            )
        });
    }
}

/// Runs a git action on `repo` through the repo model.
fn act(repo: &Path, doing: &'static str, op: impl FnOnce(&Path) -> Result<(), String> + Send + 'static, cx: &mut App) {
    if let Some(git) = Git::global(cx) {
        git.update(cx, |git, cx| git.act(repo, doing, op, cx));
    }
}

/// A small text button in a row, shown while the pointer is over the row
/// (`group`); its click is its own, not the row's.
fn row_button(t: &Theme, id: (&'static str, usize), group: &SharedString, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(space::S6))
        .rounded(px(t.style.small_radius))
        .text_color(t.text_muted)
        .cursor_pointer()
        .hover(|d| d.bg(t.card).text_color(t.text))
        .opacity(0.)
        .group_hover(group.clone(), |d| d.opacity(1.))
        .child(label)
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
        // Commit fields first: making one needs the context the model's read holds.
        let roots: Vec<PathBuf> =
            Git::global(cx).map(|g| g.read(cx).repos.iter().map(|r| r.root.clone()).collect()).unwrap_or_default();
        let fields: std::collections::HashMap<PathBuf, Entity<Editor>> =
            roots.iter().map(|r| (r.clone(), self.message(r, cx))).collect();
        let branch_fields: std::collections::HashMap<PathBuf, Entity<Editor>> =
            roots.iter().map(|r| (r.clone(), self.branch_field(r, cx))).collect();
        let worktree_fields: std::collections::HashMap<PathBuf, Entity<Editor>> =
            roots.iter().map(|r| (r.clone(), self.worktree_field(r, cx))).collect();
        // The status bar's branch was clicked: its repo's branches, the field focused.
        if let Some(repo) = cx.try_global::<RevealBranches>().and_then(|r| r.0.clone()) {
            cx.set_global(RevealBranches(None));
            if let Some(field) = branch_fields.get(&repo) {
                self.branches_open.insert(repo.clone());
                window.focus(&field.read(cx).focus_handle(), cx);
            }
        }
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
                .gap(px(space::S6))
                .text_size(px(fonts::CAPTION))
                .text_color(t.text_muted)
                .font_family(t.style.font_label)
                .child(div().flex_1().child(t.style.label(&text).into_owned()))
        };
        let mut n = 0usize;
        for repo in repos {
            let name = match repo.shown.strip_prefix(&project) {
                Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
                _ => repo.shown.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            };
            let b = &repo.status.branch;
            let branch = b.name.clone().unwrap_or_else(|| "detached".into());
            // Pull, Push and Fetch, at once: what they do shows here, then
            // any error under the header.
            let remote = |id: &'static str, label: String, doing: &'static str, op: fn(&Path) -> Result<(), String>| {
                let root = repo.root.clone();
                div()
                    .id((id, n))
                    .px(px(space::S6))
                    .rounded(px(t.style.small_radius))
                    .text_size(px(fonts::CAPTION))
                    .text_color(t.text_muted)
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover).text_color(t.text))
                    .child(label)
                    .on_click(move |_, _, cx| act(&root, doing, op, cx))
            };
            let upstream = b.upstream.is_some();
            rows.push(
                div()
                    .h(px(row_h))
                    .px(px(metrics::GAP))
                    .mt(px(space::S8))
                    .flex()
                    .items_center()
                    .gap(px(space::S8))
                    .child(div().text_color(t.text).child(name))
                    .child(div().flex_1().min_w_0().text_color(t.text_faint).child(branch))
                    .when(upstream, |d| {
                        d.child(remote("scm-pull", format!("Pull ↓{}", b.behind), "Pulling", core_git::pull))
                    })
                    .child(remote(
                        "scm-push",
                        if upstream { format!("Push ↑{}", b.ahead) } else { "Publish".into() },
                        "Pushing",
                        core_git::push,
                    ))
                    .child(remote("scm-fetch", "Fetch".into(), "Fetching", core_git::fetch))
                    .child({
                        let rel = repo.shown.strip_prefix(&project).unwrap_or(&repo.shown).to_path_buf();
                        let open = std::cell::Cell::new(Some(Open::Tab(TabKind::GitGraph(rel))));
                        div()
                            .id(("scm-graph", n))
                            .px(px(space::S6))
                            .rounded(px(t.style.small_radius))
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_muted)
                            .cursor_pointer()
                            .hover(|d| d.bg(t.card_hover).text_color(t.text))
                            .child("Graph")
                            .on_click(move |_, window, cx| {
                                if let Some(open) = open.take() {
                                    git::open(open, window, cx);
                                }
                            })
                    })
                    .children(
                        git.and_then(|g| g.busy.get(&repo.root))
                            .map(|doing| div().text_color(t.text_faint).child(format!("{doing}…"))),
                    )
                    .into_any_element(),
            );
            // The commit box: the message, then Commit (all, when nothing is staged).
            let field = fields[&repo.root].clone();
            let staged = !files(repo, Group::Staged).is_empty();
            let r = repo.root.clone();
            rows.push(
                div()
                    .mx(px(metrics::GAP))
                    .mt(px(space::S4))
                    .flex()
                    .flex_col()
                    .gap(px(space::S6))
                    .child(
                        div()
                            .px(px(space::S8))
                            .py(px(space::S4))
                            .rounded(px(t.style.small_radius))
                            .border(px(t.style.border_width))
                            .border_color(t.hairline)
                            .bg(t.editor)
                            .child(field),
                    )
                    .child(
                        div()
                            .id(("scm-commit", n))
                            .h(px(row_h))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(t.style.small_radius))
                            .bg(t.accent_fill)
                            .hover(|d| d.bg(t.accent_fill_strong))
                            .cursor_pointer()
                            .child(if staged { "Commit" } else { "Commit All" })
                            .on_click(cx.listener(move |this, _, _, cx| this.commit(r.clone(), How::Commit, cx))),
                    )
                    .child({
                        let small = |id: &'static str, label: &'static str| {
                            div()
                                .id((id, n))
                                .px(px(space::S6))
                                .rounded(px(t.style.small_radius))
                                .text_size(px(fonts::CAPTION))
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(|d| d.bg(t.card_hover).text_color(t.text))
                                .child(label)
                        };
                        let (r1, r2, r3) = (repo.root.clone(), repo.root.clone(), repo.root.clone());
                        let has_commit = repo.status.branch.oid.is_some();
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(space::S4))
                            .child(
                                small("scm-commit-push", "Commit & Push").on_click(
                                    cx.listener(move |this, _, _, cx| this.commit(r1.clone(), How::AndPush, cx)),
                                ),
                            )
                            .when(has_commit, |d| {
                                d.child(small("scm-amend", "Amend").on_click(
                                    cx.listener(move |this, _, _, cx| this.commit(r2.clone(), How::Amend, cx)),
                                ))
                                .child(
                                    small("scm-undo", "Undo Last Commit")
                                        .on_click(cx.listener(move |this, _, _, cx| this.undo_commit(r3.clone(), cx))),
                                )
                            })
                    })
                    .into_any_element(),
            );
            // Midway through a merge or a rebase: how to get out.
            if let Some(state) = repo.state {
                let (what, how) = match state {
                    State::Merging => ("Merging", "Resolve the conflicts, stage them, then Commit."),
                    State::Rebasing => ("Rebasing", "Resolve the conflicts, stage them, then Continue."),
                    State::CherryPicking => ("Cherry-picking", "Resolve the conflicts, stage them, then Continue."),
                    State::Reverting => ("Reverting", "Resolve the conflicts, stage them, then Continue."),
                };
                let small = |id: &'static str, label: &'static str| {
                    div()
                        .id((id, n))
                        .px(px(space::S6))
                        .rounded(px(t.style.small_radius))
                        .bg(t.card)
                        .hover(|d| d.bg(t.card_hover))
                        .cursor_pointer()
                        .child(label)
                };
                let (r1, r2) = (repo.root.clone(), repo.root.clone());
                rows.push(
                    div()
                        .mx(px(metrics::GAP))
                        .mt(px(space::S6))
                        .p(px(space::S8))
                        .rounded(px(t.style.small_radius))
                        .bg(Hsla { a: 0.14, ..t.ansi[5] })
                        .flex()
                        .flex_col()
                        .gap(px(space::S4))
                        .text_size(px(fonts::CAPTION))
                        .child(div().text_color(t.text).child(what))
                        .child(div().text_color(t.text_muted).child(how))
                        .child(
                            div()
                                .flex()
                                .gap(px(space::S4))
                                .child(small("scm-abort", "Abort").on_click(move |_, _, cx| {
                                    act(&r1, "Aborting", move |r| core_git::abort(r, state), cx)
                                }))
                                .when(state != State::Merging, |d| {
                                    d.child(small("scm-continue", "Continue").on_click(move |_, _, cx| {
                                        act(&r2, "Continuing", move |r| core_git::continue_(r, state), cx)
                                    }))
                                }),
                        )
                        .into_any_element(),
                );
            }
            // Branches: folded until asked for.
            let open = self.branches_open.contains(&repo.root);
            let toggle = repo.root.clone();
            rows.push(
                caption(format!("{} Branches {}", if open { "▾" } else { "▸" }, repo.branches.len()))
                    .id(("scm-branches", n))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.branches_open.remove(&toggle) {
                            this.branches_open.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                let field = branch_fields[&repo.root].clone();
                let naming = self.naming.get(&repo.root).cloned();
                let filter = match naming {
                    Some(Naming::Rename(_)) => String::new(),
                    _ => field.read(cx).text(cx).to_lowercase(),
                };
                let hint = match &naming {
                    Some(Naming::New { from: Some(from) }) => Some(format!("Enter makes a branch from {from}")),
                    Some(Naming::Rename(old)) => Some(format!("Enter renames {old}")),
                    _ => None,
                };
                rows.push(
                    div()
                        .mx(px(metrics::GAP))
                        .px(px(space::S8))
                        .py(px(space::S4))
                        .rounded(px(t.style.small_radius))
                        .border(px(t.style.border_width))
                        .border_color(t.hairline)
                        .bg(t.editor)
                        .child(field)
                        .into_any_element(),
                );
                if let Some(hint) = hint {
                    rows.push(
                        div()
                            .mx(px(metrics::GAP))
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_faint)
                            .child(format!("{hint}; Escape cancels."))
                            .into_any_element(),
                    );
                }
                let now = crate::editor::now_secs();
                for b in repo.branches.iter().filter(|b| b.name.to_lowercase().contains(&filter)) {
                    n += 1;
                    let hover: SharedString = format!("scm-branch-{n}").into();
                    let (root, name, remote) = (repo.root.clone(), b.name.clone(), b.remote);
                    let button = |id: &'static str, label: &'static str| row_button(&t, (id, n), &hover, label);
                    let delete_key = format!("delete-branch {} {}", repo.root.display(), b.name);
                    let armed = self.armed(&delete_key);
                    let mut buttons: Vec<gpui::AnyElement> = Vec::new();
                    {
                        let (root, name) = (root.clone(), name.clone());
                        buttons.push(
                            button("scm-branch-from", "New")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.naming.insert(root.clone(), Naming::New { from: Some(name.clone()) });
                                    if let Some(f) = this.branch_fields.get(&root) {
                                        window.focus(&f.read(cx).focus_handle(), cx);
                                    }
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    if !b.current {
                        for (id, label, doing, rebase) in
                            [("scm-merge", "Merge", "Merging", false), ("scm-rebase", "Rebase", "Rebasing", true)]
                        {
                            let (root, name) = (root.clone(), name.clone());
                            buttons.push(
                                button(id, label)
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let name = name.clone();
                                        act(
                                            &root,
                                            doing,
                                            move |r| {
                                                if rebase {
                                                    core_git::rebase(r, &name)
                                                } else {
                                                    core_git::merge(r, &name)
                                                }
                                            },
                                            cx,
                                        );
                                    })
                                    .into_any_element(),
                            );
                        }
                    }
                    if !remote {
                        let (root, name) = (root.clone(), name.clone());
                        buttons.push(
                            button("scm-rename", "Rename")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.naming.insert(root.clone(), Naming::Rename(name.clone()));
                                    if let Some(f) = this.branch_fields.get(&root) {
                                        f.update(cx, |f, cx| {
                                            f.clear(cx);
                                            f.insert(&name, cx);
                                        });
                                        window.focus(&f.read(cx).focus_handle(), cx);
                                    }
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    if !remote && !b.current {
                        let (root, name) = (root.clone(), name.clone());
                        buttons.push(
                            button("scm-delete", if armed { "Delete? Click again" } else { "Delete" })
                                .when(armed, |d| d.opacity(1.).text_color(t.ansi[1]))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if this.confirm(delete_key.clone(), cx) {
                                        let name = name.clone();
                                        act(&root, "Deleting", move |r| core_git::delete_branch(r, &name, false), cx);
                                    }
                                }))
                                .into_any_element(),
                        );
                    }
                    let (sw_root, sw_name) = (root.clone(), name.clone());
                    rows.push(
                        div()
                            .id(("scm-branch", n))
                            .group(hover.clone())
                            .relative()
                            .h(px(row_h))
                            .mx(px(t.style.row_inset))
                            .px(px(metrics::GAP - t.style.row_inset))
                            .rounded(px(t.style.row_radius))
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .cursor_pointer()
                            .hover(|d| d.bg(t.card_hover))
                            .child(div().w(px(space::S8)).flex_none().text_color(t.accent).child(if b.current {
                                "●"
                            } else {
                                ""
                            }))
                            .child(line(SharedString::from(b.name.clone())).text_color(if remote {
                                t.text_muted
                            } else {
                                t.text
                            }))
                            .child(
                                line(SharedString::from(core_git::ago(b.time, now)))
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            // Over the row's end, on its hover colour: the name keeps its room.
                            .child(
                                div()
                                    .absolute()
                                    .right(px(space::S4))
                                    .flex()
                                    .bg(t.card_hover)
                                    .rounded(px(t.style.small_radius))
                                    .opacity(0.)
                                    .group_hover(hover.clone(), |d| d.opacity(1.))
                                    .children(buttons),
                            )
                            .on_click(move |_, _, cx| {
                                let name = sw_name.clone();
                                act(&sw_root, "Switching", move |r| core_git::switch(r, &name, remote), cx);
                            })
                            .into_any_element(),
                    );
                }
            }
            // Stashes: folded until asked for.
            let open = self.stashes_open.contains(&repo.root);
            let (toggle, stash_root) = (repo.root.clone(), repo.root.clone());
            rows.push(
                caption(format!("{} Stashes {}", if open { "▾" } else { "▸" }, repo.stashes.len()))
                    .id(("scm-stashes", n))
                    .group(SharedString::from(format!("scm-stashes-{n}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.stashes_open.remove(&toggle) {
                            this.stashes_open.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
                    .child(
                        row_button(&t, ("scm-stash", n), &SharedString::from(format!("scm-stashes-{n}")), "Stash")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stash(stash_root.clone(), cx);
                            })),
                    )
                    .into_any_element(),
            );
            if open {
                let now = crate::editor::now_secs();
                for st in &repo.stashes {
                    n += 1;
                    let hover: SharedString = format!("scm-stash-{n}").into();
                    let drop_key = format!("drop {} {}", repo.root.display(), st.sha);
                    let armed = self.armed(&drop_key);
                    let op = |id: &'static str, label: &'static str, doing: &'static str, what: StashOp| {
                        let (root, name) = (repo.root.clone(), st.name.clone());
                        row_button(&t, (id, n), &hover, label).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let name = name.clone();
                            act(&root, doing, move |r| core_git::stash_op(r, &name, what), cx);
                        })
                    };
                    let (drop_root, drop_name) = (repo.root.clone(), st.name.clone());
                    let buttons = div()
                        .absolute()
                        .right(px(space::S4))
                        .flex()
                        .bg(t.card_hover)
                        .rounded(px(t.style.small_radius))
                        .opacity(0.)
                        .group_hover(hover.clone(), |d| d.opacity(1.))
                        .when(armed, |d| d.opacity(1.))
                        .child(op("scm-stash-apply", "Apply", "Applying", StashOp::Apply))
                        .child(op("scm-stash-pop", "Pop", "Popping", StashOp::Pop))
                        .child(
                            row_button(
                                &t,
                                ("scm-stash-drop", n),
                                &hover,
                                if armed { "Drop? Click again" } else { "Drop" },
                            )
                            .when(armed, |d| d.opacity(1.).text_color(t.ansi[1]))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.confirm(drop_key.clone(), cx) {
                                    let name = drop_name.clone();
                                    act(
                                        &drop_root,
                                        "Dropping",
                                        move |r| core_git::stash_op(r, &name, StashOp::Drop),
                                        cx,
                                    );
                                }
                            })),
                        );
                    // "On main: message": the branch is the repo's business, the message the user's.
                    let message = st.message.split_once(": ").map_or(st.message.as_str(), |(_, m)| m).to_string();
                    let (root, sha) = (repo.root.clone(), st.sha.clone());
                    rows.push(
                        div()
                            .id(("scm-stash-row", n))
                            .group(hover.clone())
                            .relative()
                            .h(px(row_h))
                            .mx(px(t.style.row_inset))
                            .px(px(metrics::GAP - t.style.row_inset))
                            .rounded(px(t.style.row_radius))
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .cursor_pointer()
                            .hover(|d| d.bg(t.card_hover))
                            .child(line(SharedString::from(message)).text_color(t.text))
                            .child(
                                line(SharedString::from(core_git::ago(st.time, now)))
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            .child(buttons)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle_stash(root.clone(), sha.clone(), cx)),
                            )
                            .into_any_element(),
                    );
                    // Its files, each opening what the stash changed there.
                    for (change, path) in self.stash_files.get(&st.sha).into_iter().flatten() {
                        n += 1;
                        let (letter, color) = badge(&t, *change);
                        let full = repo.shown.join(path);
                        let tab = git::diff_tab(&project, &full, DiffOf::Commit(st.sha.clone()));
                        let open = std::cell::Cell::new(Some(Open::Tab(tab)));
                        rows.push(
                            div()
                                .id(("scm-stash-file", n))
                                .h(px(row_h))
                                .mx(px(t.style.row_inset))
                                .pl(px(metrics::GAP * 2.))
                                .pr(px(metrics::GAP - t.style.row_inset))
                                .rounded(px(t.style.row_radius))
                                .flex()
                                .items_center()
                                .gap(px(space::S6))
                                .cursor_pointer()
                                .hover(|d| d.bg(t.card_hover))
                                .child(
                                    line(SharedString::from(path.display().to_string()))
                                        .flex_1()
                                        .min_w_0()
                                        .text_color(t.text_muted),
                                )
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
            // Working trees: folded until asked for.
            let open = self.worktrees_open.contains(&repo.root);
            let toggle = repo.root.clone();
            rows.push(
                caption(format!("{} Working trees {}", if open { "▾" } else { "▸" }, repo.worktrees.len()))
                    .id(("scm-worktrees", n))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.worktrees_open.remove(&toggle) {
                            this.worktrees_open.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                rows.push(
                    div()
                        .mx(px(metrics::GAP))
                        .px(px(space::S8))
                        .py(px(space::S4))
                        .rounded(px(t.style.small_radius))
                        .border(px(t.style.border_width))
                        .border_color(t.hairline)
                        .bg(t.editor)
                        .child(worktree_fields[&repo.root].clone())
                        .into_any_element(),
                );
                let home = std::env::var("HOME").unwrap_or_default();
                for w in &repo.worktrees {
                    n += 1;
                    let hover: SharedString = format!("scm-worktree-{n}").into();
                    let shown = w.path.display().to_string();
                    let shown = match shown.strip_prefix(&home) {
                        Some(rest) if !home.is_empty() => format!("~{rest}"),
                        _ => shown,
                    };
                    let here = w.path == repo.root;
                    let remove_key = format!("remove-worktree {}", w.path.display());
                    let armed = self.armed(&remove_key);
                    let (root, path) = (repo.root.clone(), w.path.clone());
                    let window_path = w.path.clone();
                    let buttons = div()
                        .absolute()
                        .right(px(space::S4))
                        .flex()
                        .bg(t.card_hover)
                        .rounded(px(t.style.small_radius))
                        .opacity(0.)
                        .group_hover(hover.clone(), |d| d.opacity(1.))
                        .when(armed, |d| d.opacity(1.))
                        .when(!here, |d| {
                            d.child(row_button(&t, ("scm-worktree-open", n), &hover, "Open").on_click(
                                move |_, window, cx| {
                                    git::open(Open::Window(window_path.clone()), window, cx);
                                },
                            ))
                        })
                        .when(!w.main && !here, |d| {
                            d.child(
                                row_button(
                                    &t,
                                    ("scm-worktree-remove", n),
                                    &hover,
                                    if armed { "Remove? Click again" } else { "Remove" },
                                )
                                .when(armed, |d| d.opacity(1.).text_color(t.ansi[1]))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.confirm(remove_key.clone(), cx) {
                                        let path = path.clone();
                                        act(
                                            &root,
                                            "Removing a working tree",
                                            move |r| core_git::remove_worktree(r, &path),
                                            cx,
                                        );
                                    }
                                })),
                            )
                        });
                    rows.push(
                        div()
                            .id(("scm-worktree", n))
                            .group(hover.clone())
                            .relative()
                            .h(px(row_h))
                            .mx(px(t.style.row_inset))
                            .px(px(metrics::GAP - t.style.row_inset))
                            .rounded(px(t.style.row_radius))
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .hover(|d| d.bg(t.card_hover))
                            .child(div().w(px(space::S8)).flex_none().text_color(t.accent).child(if here {
                                "●"
                            } else {
                                ""
                            }))
                            .child(
                                line(SharedString::from(w.branch.clone().unwrap_or_else(|| "detached".into())))
                                    .text_color(t.text),
                            )
                            .child(
                                line(SharedString::from(shown))
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            .child(buttons)
                            .into_any_element(),
                    );
                }
            }
            if let Some(e) = git.and_then(|g| g.errors.get(&repo.root)) {
                rows.push(
                    div()
                        .mx(px(metrics::GAP))
                        .my(px(space::S4))
                        .text_size(px(fonts::CAPTION))
                        .text_color(t.ansi[1])
                        .whitespace_normal()
                        .child(e.clone())
                        .into_any_element(),
                );
            }
            for group in [Group::Conflicted, Group::Staged, Group::Changes] {
                let files = files(repo, group);
                if files.is_empty() {
                    continue;
                }
                n += 1;
                let all: SharedString = format!("scm-group-{n}").into();
                let root = repo.root.clone();
                let header = caption(format!("{} {}", group.title(), files.len())).group(all.clone());
                let header = match group {
                    Group::Changes => {
                        let key = format!("discard-all {}", repo.root.display());
                        let (r, shown) = (repo.root.clone(), repo.shown.clone());
                        let label = if self.armed(&key) { "Discard all? Click again" } else { "Discard All" };
                        header
                            .child(
                                row_button(&t, ("scm-discard-all", n), &all, label)
                                    .when(self.armed(&key), |d| d.opacity(1.).text_color(t.ansi[1]))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.confirm(key.clone(), cx) {
                                            this.discard(r.clone(), shown.clone(), None, cx);
                                        }
                                    })),
                            )
                            .child(
                                row_button(&t, ("scm-stage-all", n), &all, "Stage All")
                                    .on_click(move |_, _, cx| act(&root, "Staging", |r| core_git::stage(r, None), cx)),
                            )
                    }
                    Group::Staged => header.child(
                        row_button(&t, ("scm-unstage-all", n), &all, "Unstage All")
                            .on_click(move |_, _, cx| act(&root, "Unstaging", |r| core_git::unstage(r, None), cx)),
                    ),
                    Group::Conflicted => header,
                };
                rows.push(header.into_any_element());
                for (f, change) in files {
                    let (letter, color) = badge(&t, change);
                    let file = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let dir = f.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                    let open = std::cell::Cell::new(Some(opens(&project, repo, f, group, change)));
                    n += 1;
                    let hover: SharedString = format!("scm-row-{n}").into();
                    let (root, path) = (repo.root.clone(), f.path.clone());
                    // Staged: back out; otherwise (changed, or resolved): in.
                    let button = if group == Group::Staged {
                        row_button(&t, ("scm-unstage", n), &hover, "−").on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let path = path.clone();
                            act(&root, "Unstaging", move |r| core_git::unstage(r, Some(&path)), cx);
                        })
                    } else if group == Group::Conflicted {
                        // Resolved: its open text saved first, then staged, unless markers remain.
                        let full = repo.shown.join(&f.path);
                        row_button(&t, ("scm-resolve", n), &hover, "+").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            for b in (this.open_buffers)(&full, cx) {
                                b.update(cx, |f, cx| {
                                    if f.buffer.is_dirty()
                                        && let Err(e) = f.save()
                                    {
                                        eprintln!("yaat: cannot save {}: {e}", f.path.display());
                                    }
                                    cx.notify();
                                });
                            }
                            let path = path.clone();
                            act(
                                &root,
                                "Staging",
                                move |r| {
                                    let text = std::fs::read_to_string(r.join(&path)).unwrap_or_default();
                                    if !core_git::conflicts(&text).is_empty() {
                                        return Err(format!("{} still has conflicts to resolve.", path.display()));
                                    }
                                    core_git::stage(r, Some(&path))
                                },
                                cx,
                            );
                        }))
                    } else {
                        row_button(&t, ("scm-stage", n), &hover, "+").on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let path = path.clone();
                            act(&root, "Staging", move |r| core_git::stage(r, Some(&path)), cx);
                        })
                    };
                    // Changes not staged can be thrown away, after a second click.
                    let discard = (group == Group::Changes).then(|| {
                        let key = format!("discard {}", repo.root.join(&f.path).display());
                        let armed = self.armed(&key);
                        let (r, shown, path) = (repo.root.clone(), repo.shown.clone(), f.path.clone());
                        row_button(&t, ("scm-discard", n), &hover, if armed { "Discard?" } else { "↺" })
                            .when(armed, |d| d.opacity(1.).text_color(t.ansi[1]))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.confirm(key.clone(), cx) {
                                    this.discard(r.clone(), shown.clone(), Some(path.clone()), cx);
                                }
                            }))
                    });
                    rows.push(
                        div()
                            .id(("scm-file", n))
                            .group(hover.clone())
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
                            .children(discard)
                            .child(button)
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
