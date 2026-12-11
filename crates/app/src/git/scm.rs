//! The Source Control tab (Stele: project/scroll/architecture/git-integration):
//! one section per repo of the project, with its branch and its files in
//! conflict, staged, and changed but not staged. A file opens its diff.

use yaat_ui::tracked::{label_text};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, Context, Div, Entity, Hsla, ScrollEvent, SharedString, Stateful, Window, div, prelude::*, px};
use yaat_core::vcs::git::{self as core_git, Change, FileStatus, StashOp, State};
use yaat_ui::{
    Theme,
    components::{
        ButtonKind, ButtonSize, ChipTone, IconShape, PLUS_ICON, ScrollArea, button_base, chip, disclosure, field_box,
        icon_button_base, line, list_row, list_row_base, tip,
    },
    menu::{At, MenuEvent, MenuRow, MenuStack},
    theme::{fonts, metrics, space},
};

use crate::{
    editor::buffers::FileBuffer,
    editor::{Editor, EditorEvent},
    git::{self, DiffOf, Git, Open, Repo, RevealBranches},
    shell::layout::TabKind,
};

/// Which list a file is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
    /// File lists folded, by repo.
    folded: std::collections::HashSet<(PathBuf, Group)>,
    /// The commit button's menu, and the repo it was opened for.
    menu: Entity<MenuStack>,
    menu_repo: Option<PathBuf>,
    scroll: ScrollArea,
    theme: Theme,
}

impl ScmView {
    pub fn new(open_buffers: OpenBuffers, theme: Theme, cx: &mut Context<Self>) -> Self {
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        }
        let menu = cx.new(|cx| {
            MenuStack::new(
                |_, _| vec![COMMIT_MENU[..3].iter().map(|r| MenuRow::new(*r)).collect(), vec![MenuRow::new(COMMIT_MENU[3])]],
                cx,
            )
        });
        cx.subscribe(&menu, |this: &mut Self, _, event, cx| {
            let (MenuEvent::Chosen { row, .. }, Some(repo)) = (event, this.menu_repo.clone()) else { return };
            match row {
                0 => this.commit(repo, How::AndPush, cx),
                1 => this.commit(repo, How::Amend, cx),
                2 => this.undo_commit(repo, cx),
                _ => this.stash(repo, cx),
            }
        })
        .detach();
        Self {
            open_buffers,
            folded: Default::default(),
            menu,
            menu_repo: None,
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

/// A Lucide icon (ISC), drawn in the text colour.
macro_rules! lucide {
    ($body:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

const PULL_ICON: &[u8] = lucide!(r#"<path d="M12 5v14"/><path d="m19 12-7 7-7-7"/>"#);
const PUSH_ICON: &[u8] = lucide!(r#"<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>"#);
const FETCH_ICON: &[u8] = lucide!(
    r#"<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>"#
);
const GRAPH_ICON: &[u8] = lucide!(
    r#"<circle cx="5" cy="6" r="3"/><path d="M5 9v6"/><circle cx="5" cy="18" r="3"/><path d="M12 3v18"/><circle cx="19" cy="6" r="3"/><path d="M16 15.7A9 9 0 0 0 19 9"/>"#
);
const MINUS_ICON: &[u8] = lucide!(r#"<path d="M5 12h14"/>"#);
const DISCARD_ICON: &[u8] =
    lucide!(r#"<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11"/>"#);
const CHEVRON_ICON: &[u8] = lucide!(r#"<path d="m6 9 6 6 6-6"/>"#);

/// The branch's room in the header before Pull, Push, Fetch and Graph
/// wrap under it.
const BRANCH_MIN_W: f32 = 96.;

/// The commit button's menu, in the order of its rows.
const COMMIT_MENU: [&str; 4] = ["Commit & Push", "Amend Last Commit", "Undo Last Commit", "Stash Changes"];

/// A row's icon button, with what it does as its tooltip. `armed`: a
/// destructive one clicked once, red until the second click.
fn icon(t: &Theme, id: impl Into<gpui::ElementId>, svg: &'static [u8], what: &'static str, armed: bool) -> Stateful<Div> {
    let size = t.style.icon_button_small();
    icon_button_base(t, id, size, IconShape::Square, false)
        .when(armed, |d| d.bg(Hsla { a: 0.16, ..t.error }))
        .child(gpui::svg().data(svg).size(px((size * metrics::ICON_SCALE).round())).text_color(if armed {
            t.error
        } else {
            t.text_muted
        }))
        .tooltip(tip(if armed { "Click again to confirm" } else { what }))
}

/// A small text button in a row's actions.
fn row_button(t: &Theme, id: (&'static str, usize), label: &'static str) -> Stateful<Div> {
    button_base(t, id, ButtonKind::Ghost, ButtonSize::Small).text_size(px(fonts::CAPTION)).child(label)
}

/// A row's actions: over its end, on its hover fill, while the pointer is
/// over the row (`group`) or one of them waits for a second click. The
/// row's text keeps its whole width the rest of the time.
fn actions(t: &Theme, group: &SharedString, armed: bool) -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .right(px(t.style.row_inset))
        .flex()
        .items_center()
        .gap(px(space::S2))
        .pl(px(space::S8))
        .bg(t.card_hover)
        .rounded(px(t.style.row_radius))
        .opacity(0.)
        .group_hover(group.clone(), |d| d.opacity(1.))
        .when(armed, |d| d.opacity(1.))
}

/// A list's heading that folds it: chevron, title, count, then whatever
/// is added (buttons at the right).
fn fold_header(t: &Theme, id: impl Into<gpui::ElementId>, open: bool, title: &str, count: usize) -> Stateful<Div> {
    list_row(t, id, 0., false)
        .gap(px(space::S6))
        .child(disclosure(t, space::S12, if open { 1. } else { 0. }))
        .child(
            div()
                .flex_none()
                .child(label_text(t, title))
                .font_family(t.style.font_label)
                .text_size(px(fonts::BODY - 1.))
                .text_color(t.text_muted),
        )
        .child(chip(t, ChipTone::Neutral).flex_none().text_size(px(fonts::MICRO)).child(count.to_string()))
        .child(div().flex_1())
}

/// A change's letter and colour, as the file tree tints it.
fn badge(t: &Theme, change: Change) -> (&'static str, Hsla) {
    match change {
        Change::Modified => ("M", t.warning),
        Change::TypeChanged => ("T", t.warning),
        Change::Added => ("A", t.success),
        Change::Untracked => ("U", t.success),
        Change::Renamed => ("R", t.success),
        Change::Copied => ("C", t.success),
        Change::Deleted => ("D", t.error),
        Change::Conflicted => ("!", t.ansi[5]),
        Change::Ignored => ("I", t.text_faint),
    }
}

/// A change's letter, at the start of a file's row.
fn letter(t: &Theme, change: Change) -> Div {
    let (letter, color) = badge(t, change);
    div()
        .w(px(space::S12))
        .flex_none()
        .font_family(t.style.font_code)
        .text_size(px(fonts::CAPTION))
        .text_color(color)
        .child(letter)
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

/// Opens it in the workspace, once.
fn opener(open: Open) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let open = std::cell::Cell::new(Some(open));
    move |_, window, cx| {
        if let Some(open) = open.take() {
            git::open(open, window, cx);
        }
    }
}

/// Shows a set's member, or hides it.
fn flip<T: std::hash::Hash + Eq>(set: &mut std::collections::HashSet<T>, item: T) {
    if !set.remove(&item) {
        set.insert(item);
    }
}

impl Render for ScmView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx);
        let row_h = t.style.row_h;
        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        // Fields first: making one needs the context the model's read holds.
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
        let field_in = |field: Entity<Editor>, window: &Window, cx: &App| {
            let focused = field.read(cx).focus_handle().is_focused(window);
            field_box(&t, focused).mx(px(metrics::GAP)).my(px(space::S4)).child(field)
        };
        let now = crate::editor::now_secs();
        let mut n = 0usize;
        for (ix, repo) in repos.iter().enumerate() {
            n += 1;
            // Several repos: each one's name, the ones after the first under a hairline.
            if repos.len() > 1 {
                let name = match repo.shown.strip_prefix(&project) {
                    Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
                    _ => repo.shown.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                };
                rows.push(
                    div()
                        .when(ix > 0, |d| {
                            d.mt(px(space::S8)).border_t(px(t.style.border_width)).border_color(t.hairline)
                        })
                        .pt(px(space::S8))
                        .px(px(metrics::GAP))
                        .h(px(row_h + space::S8))
                        .flex()
                        .items_center()
                        .text_color(t.text)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(line(name))
                        .into_any_element(),
                );
            }

            // The branch, then Pull, Push, Fetch and Graph as icons: the
            // name gives way, the buttons keep their size at any width.
            let b = &repo.status.branch;
            let branch = b.name.clone().unwrap_or_else(|| "detached".into());
            let upstream = b.upstream.is_some();
            let remote = |id: &'static str, svg: &'static [u8], what: &'static str, doing: &'static str, op: fn(&Path) -> Result<(), String>| {
                let root = repo.root.clone();
                icon(&t, (id, n), svg, what, false).on_click(move |_, _, cx| act(&root, doing, op, cx))
            };
            let counts = |arrow: &str, k: u32| {
                (k > 0).then(|| {
                    div().flex_none().text_size(px(fonts::CAPTION)).text_color(t.text_muted).child(format!("{arrow}{k}"))
                })
            };
            let reveal = repo.root.clone();
            let graph = repo.shown.strip_prefix(&project).unwrap_or(&repo.shown).to_path_buf();
            rows.push(
                // Too narrow for both: the buttons wrap under the branch.
                div()
                    .mt(px(space::S4))
                    .pl(px(metrics::GAP))
                    .pr(px(t.style.row_inset))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(space::S2))
                    .child(
                        div()
                            .id(("scm-branch-name", n))
                            .h(px(row_h))
                            .flex_1()
                            .min_w(px(BRANCH_MIN_W))
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .cursor_pointer()
                            .tooltip(tip("Branches"))
                            .child(line(branch).text_color(t.text).font_weight(gpui::FontWeight::MEDIUM))
                            .children(counts("↑", b.ahead))
                            .children(counts("↓", b.behind))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                flip(&mut this.branches_open, reveal.clone());
                                cx.notify();
                            })),
                    )
                    .when(upstream, |d| d.child(remote("scm-pull", PULL_ICON, "Pull", "Pulling", core_git::pull)))
                    .child(remote(
                        "scm-push",
                        PUSH_ICON,
                        if upstream { "Push" } else { "Publish Branch" },
                        "Pushing",
                        core_git::push,
                    ))
                    .child(remote("scm-fetch", FETCH_ICON, "Fetch", "Fetching", core_git::fetch))
                    .child(
                        icon(&t, ("scm-graph", n), GRAPH_ICON, "Commit Graph", false)
                            .on_click(opener(Open::Tab(TabKind::with_path(git::GIT_GRAPH, graph)))),
                    )
                    .into_any_element(),
            );
            // What runs now, or what went wrong last, under the buttons that did it.
            let busy = git.and_then(|g| g.busy.get(&repo.root));
            let error = git.and_then(|g| g.errors.get(&repo.root));
            if busy.is_some() || error.is_some() {
                rows.push(
                    div()
                        .px(px(metrics::GAP))
                        .pb(px(space::S4))
                        .text_size(px(fonts::CAPTION))
                        .whitespace_normal()
                        .map(|d| match busy {
                            Some(doing) => d.text_color(t.text_faint).child(format!("{doing}…")),
                            None => d.text_color(t.error).children(error.cloned()),
                        })
                        .into_any_element(),
                );
            }

            // The commit box: the message, then Commit (all, when nothing is
            // staged), its other ways in the menu beside it.
            let staged = !files(repo, Group::Staged).is_empty();
            let (r, menu_root) = (repo.root.clone(), repo.root.clone());
            rows.push(field_in(fields[&repo.root].clone(), window, cx).into_any_element());
            rows.push(
                div()
                    .mx(px(metrics::GAP))
                    .mb(px(space::S4))
                    .flex()
                    .gap(px(space::S2))
                    .child(
                        button_base(&t, ("scm-commit", n), ButtonKind::Primary, ButtonSize::Medium)
                            .flex_1()
                            .min_w_0()
                            .justify_center()
                            .child(line(if staged { "Commit" } else { "Commit All" }))
                            .on_click(cx.listener(move |this, _, _, cx| this.commit(r.clone(), How::Commit, cx))),
                    )
                    .child(
                        button_base(&t, ("scm-commit-more", n), ButtonKind::Primary, ButtonSize::Medium)
                            .px(px(space::S6))
                            .tooltip(tip("More Actions"))
                            .child(gpui::svg().data(CHEVRON_ICON).size(px(metrics::ICON)).text_color(t.text))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.menu_repo = Some(menu_root.clone());
                                let at = window.mouse_position();
                                this.menu.update(cx, |m, cx| {
                                    if m.is_open() { m.close(cx) } else { m.open("scm-commit", At::Point(at), cx) }
                                });
                            })),
                    )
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
                let small = |id: &'static str, label: &'static str| button_base(&t, (id, n), ButtonKind::Filled, ButtonSize::Small).child(label);
                let (r1, r2) = (repo.root.clone(), repo.root.clone());
                rows.push(
                    div()
                        .mx(px(metrics::GAP))
                        .my(px(space::S4))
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

            // The files: in conflict, staged, changed; each list folds.
            for group in [Group::Conflicted, Group::Staged, Group::Changes] {
                let files = files(repo, group);
                if files.is_empty() {
                    continue;
                }
                n += 1;
                let all: SharedString = format!("scm-group-{n}").into();
                let open = !self.folded.contains(&(repo.root.clone(), group));
                let (root, fold) = (repo.root.clone(), (repo.root.clone(), group));
                let header = fold_header(&t, ("scm-group", n), open, group.title(), files.len())
                    .group(all.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.folded, fold.clone());
                        cx.notify();
                    }));
                let header = match group {
                    Group::Changes => {
                        let key = format!("discard-all {}", repo.root.display());
                        let armed = self.armed(&key);
                        let (r, shown) = (repo.root.clone(), repo.shown.clone());
                        header
                            // Destructive: only under the pointer, unless armed.
                            .child(
                                icon(&t, ("scm-discard-all", n), DISCARD_ICON, "Discard All Changes", armed)
                                    .when(!armed, |d| d.opacity(0.).group_hover(all.clone(), |d| d.opacity(1.)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        if this.confirm(key.clone(), cx) {
                                            this.discard(r.clone(), shown.clone(), None, cx);
                                        }
                                    })),
                            )
                            .child(icon(&t, ("scm-stage-all", n), PLUS_ICON, "Stage All Changes", false).on_click(
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    act(&root, "Staging", |r| core_git::stage(r, None), cx)
                                },
                            ))
                    }
                    Group::Staged => header.child(
                        icon(&t, ("scm-unstage-all", n), MINUS_ICON, "Unstage All Changes", false).on_click(
                            move |_, _, cx| {
                                cx.stop_propagation();
                                act(&root, "Unstaging", |r| core_git::unstage(r, None), cx)
                            },
                        ),
                    ),
                    Group::Conflicted => header,
                };
                rows.push(header.into_any_element());
                if !open {
                    continue;
                }
                for (f, change) in files {
                    let file = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let dir = f.path.parent().map(|d| d.display().to_string()).unwrap_or_default();
                    n += 1;
                    let hover: SharedString = format!("scm-row-{n}").into();
                    let (root, path) = (repo.root.clone(), f.path.clone());
                    // Staged: back out; otherwise (changed, or resolved): in.
                    let button = if group == Group::Staged {
                        icon(&t, ("scm-unstage", n), MINUS_ICON, "Unstage", false).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let path = path.clone();
                            act(&root, "Unstaging", move |r| core_git::unstage(r, Some(&path)), cx);
                        })
                    } else if group == Group::Conflicted {
                        // Resolved: its open text saved first, then staged, unless markers remain.
                        let full = repo.shown.join(&f.path);
                        icon(&t, ("scm-resolve", n), PLUS_ICON, "Mark Resolved", false).on_click(cx.listener(
                            move |this, _, _, cx| {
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
                            },
                        ))
                    } else {
                        icon(&t, ("scm-stage", n), PLUS_ICON, "Stage", false).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let path = path.clone();
                            act(&root, "Staging", move |r| core_git::stage(r, Some(&path)), cx);
                        })
                    };
                    // Changes not staged can be thrown away, after a second click.
                    let key = format!("discard {}", repo.root.join(&f.path).display());
                    let armed = group == Group::Changes && self.armed(&key);
                    let discard = (group == Group::Changes).then(|| {
                        let (r, shown, path) = (repo.root.clone(), repo.shown.clone(), f.path.clone());
                        icon(&t, ("scm-discard", n), DISCARD_ICON, "Discard Changes", armed).on_click(cx.listener(
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                if this.confirm(key.clone(), cx) {
                                    this.discard(r.clone(), shown.clone(), Some(path.clone()), cx);
                                }
                            },
                        ))
                    });
                    rows.push(
                        list_row(&t, ("scm-file", n), 0., false)
                            .group(hover.clone())
                            .relative()
                            .gap(px(space::S6))
                            .child(letter(&t, change))
                            .child(line(SharedString::from(file)).text_color(t.text))
                            .child(
                                line(SharedString::from(dir))
                                    .flex_1()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            .child(actions(&t, &hover, armed).children(discard).child(button))
                            .on_click(opener(opens(&project, repo, f, group, change)))
                            .into_any_element(),
                    );
                }
            }

            // Branches: folded until asked for.
            n += 1;
            let open = self.branches_open.contains(&repo.root);
            let toggle = repo.root.clone();
            rows.push(
                fold_header(&t, ("scm-branches", n), open, "Branches", repo.branches.len())
                    .mt(px(space::S4))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.branches_open, toggle.clone());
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
                rows.push(field_in(field, window, cx).into_any_element());
                if let Some(hint) = hint {
                    rows.push(
                        div()
                            .mx(px(metrics::GAP))
                            .mb(px(space::S4))
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_faint)
                            .child(format!("{hint}; Escape cancels."))
                            .into_any_element(),
                    );
                }
                for b in repo.branches.iter().filter(|b| b.name.to_lowercase().contains(&filter)) {
                    n += 1;
                    let hover: SharedString = format!("scm-branch-{n}").into();
                    let (root, name, remote) = (repo.root.clone(), b.name.clone(), b.remote);
                    let delete_key = format!("delete-branch {} {}", repo.root.display(), b.name);
                    let armed = self.armed(&delete_key);
                    let mut buttons: Vec<gpui::AnyElement> = Vec::new();
                    {
                        let (root, name) = (root.clone(), name.clone());
                        buttons.push(
                            row_button(&t, ("scm-branch-from", n), "New")
                                .tooltip(tip("New Branch From Here"))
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
                                row_button(&t, (id, n), label)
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
                            row_button(&t, ("scm-rename", n), "Rename")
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
                            row_button(&t, ("scm-delete", n), if armed { "Delete?" } else { "Delete" })
                                .when(armed, |d| d.text_color(t.error))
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
                        list_row(&t, ("scm-branch", n), 0., false)
                            .group(hover.clone())
                            .relative()
                            .gap(px(space::S6))
                            .child(
                                div()
                                    .w(px(space::S12))
                                    .flex_none()
                                    .text_color(t.accent)
                                    .child(if b.current { "●" } else { "" }),
                            )
                            .child(line(SharedString::from(b.name.clone())).text_color(if remote {
                                t.text_muted
                            } else {
                                t.text
                            }))
                            .child(
                                line(SharedString::from(core_git::ago(b.time, now)))
                                    .flex_1()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            .child(actions(&t, &hover, armed).children(buttons))
                            .on_click(move |_, _, cx| {
                                let name = sw_name.clone();
                                act(&sw_root, "Switching", move |r| core_git::switch(r, &name, remote), cx);
                            })
                            .into_any_element(),
                    );
                }
            }

            // Stashes: folded until asked for; Stash at hand on the heading.
            n += 1;
            let open = self.stashes_open.contains(&repo.root);
            let (toggle, stash_root) = (repo.root.clone(), repo.root.clone());
            rows.push(
                fold_header(&t, ("scm-stashes", n), open, "Stashes", repo.stashes.len())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.stashes_open, toggle.clone());
                        cx.notify();
                    }))
                    .child(icon(&t, ("scm-stash", n), PLUS_ICON, "Stash Changes", false).on_click(cx.listener(
                        move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.stash(stash_root.clone(), cx);
                        },
                    )))
                    .into_any_element(),
            );
            if open {
                for st in &repo.stashes {
                    n += 1;
                    let hover: SharedString = format!("scm-stash-{n}").into();
                    let drop_key = format!("drop {} {}", repo.root.display(), st.sha);
                    let armed = self.armed(&drop_key);
                    let op = |id: &'static str, label: &'static str, doing: &'static str, what: StashOp| {
                        let (root, name) = (repo.root.clone(), st.name.clone());
                        row_button(&t, (id, n), label).on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let name = name.clone();
                            act(&root, doing, move |r| core_git::stash_op(r, &name, what), cx);
                        })
                    };
                    let (drop_root, drop_name) = (repo.root.clone(), st.name.clone());
                    let buttons = actions(&t, &hover, armed)
                        .child(op("scm-stash-apply", "Apply", "Applying", StashOp::Apply))
                        .child(op("scm-stash-pop", "Pop", "Popping", StashOp::Pop))
                        .child(
                            row_button(&t, ("scm-stash-drop", n), if armed { "Drop?" } else { "Drop" })
                                .when(armed, |d| d.text_color(t.error))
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
                    let shown = self.stash_files.contains_key(&st.sha);
                    let (root, sha) = (repo.root.clone(), st.sha.clone());
                    rows.push(
                        list_row(&t, ("scm-stash-row", n), 0., false)
                            .group(hover.clone())
                            .relative()
                            .gap(px(space::S6))
                            .child(disclosure(&t, space::S12, if shown { 1. } else { 0. }))
                            .child(line(SharedString::from(message)).text_color(t.text))
                            .child(
                                line(SharedString::from(core_git::ago(st.time, now)))
                                    .flex_1()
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
                        let full = repo.shown.join(path);
                        let tab = git::diff_tab(&project, &full, DiffOf::Commit(st.sha.clone()));
                        rows.push(
                            list_row(&t, ("scm-stash-file", n), space::S12 + space::S6, false)
                                .gap(px(space::S6))
                                .child(letter(&t, *change))
                                .child(line(SharedString::from(path.display().to_string())).text_color(t.text_muted))
                                .on_click(opener(Open::Tab(tab)))
                                .into_any_element(),
                        );
                    }
                }
            }

            // Working trees: folded until asked for.
            n += 1;
            let open = self.worktrees_open.contains(&repo.root);
            let toggle = repo.root.clone();
            rows.push(
                fold_header(&t, ("scm-worktrees", n), open, "Working trees", repo.worktrees.len())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.worktrees_open, toggle.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
            );
            if open {
                rows.push(field_in(worktree_fields[&repo.root].clone(), window, cx).into_any_element());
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
                    let buttons = actions(&t, &hover, armed)
                        .when(!here, |d| {
                            d.child(row_button(&t, ("scm-worktree-open", n), "Open").tooltip(tip("Open in a New Window")).on_click(
                                move |_, window, cx| {
                                    git::open(Open::Window(window_path.clone()), window, cx);
                                },
                            ))
                        })
                        .when(!w.main && !here, |d| {
                            d.child(
                                row_button(&t, ("scm-worktree-remove", n), if armed { "Remove?" } else { "Remove" })
                                    .when(armed, |d| d.text_color(t.error))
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
                        list_row_base(&t, 0.)
                            .id(("scm-worktree", n))
                            .group(hover.clone())
                            .relative()
                            .gap(px(space::S6))
                            .hover(|d| d.bg(t.card_hover))
                            .child(
                                div()
                                    .w(px(space::S12))
                                    .flex_none()
                                    .text_color(t.accent)
                                    .child(if here { "●" } else { "" }),
                            )
                            .child(
                                line(SharedString::from(w.branch.clone().unwrap_or_else(|| "detached".into())))
                                    .text_color(t.text),
                            )
                            .child(
                                line(SharedString::from(shown))
                                    .flex_1()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint),
                            )
                            .child(buttons)
                            .into_any_element(),
                    );
                }
            }
        }
        div()
            .size_full()
            .relative()
            .child(
                self.scroll
                    .render("source-control", window, div().flex().flex_col().pb(px(metrics::GAP)).children(rows))
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                        this.scroll.wheel(e);
                        cx.notify();
                    }))
                    .size_full(),
            )
            .child(self.menu.clone())
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}
