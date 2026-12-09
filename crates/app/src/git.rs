//! The project's git repos (Stele: project/scroll/architecture/git-integration):
//! the repo the project is in and those below it, each with its status, read
//! with `yaat_core::vcs::git` off the UI thread and again whenever a file git
//! knows or a git folder changes. A project switch replaces it. The status
//! bar shows the branch from it.
//!
//! Its tabs are below: Source Control (`scm`), a diff, a file's history, a
//! repo's commit graph, and the issues of the tracker serving the remote.

pub mod commit_graph;
pub mod diff;
pub mod history;
pub mod issues;
pub mod scm;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use gpui::{App, AppContext, Context, Entity, Global, Window, div, prelude::*, px};
use yaat_core::vcs::git::{self, BranchRef, Change, Stash, State, Status, Worktree};
use yaat_ui::theme::space;

use crate::{
    shell::layout::TabKind,
    shell::registry::{self, Module, Registry, RunCommand, StatusSide, TabKindDef},
    shell::tab::Item,
    shell::watch::Watch,
};

/// A file's changes: its path, and `DiffOf::detail` as the detail.
pub const GIT_DIFF: &str = "git_diff";
/// The project's repos: their changes, commits, branches.
pub const SOURCE_CONTROL: &str = "source_control";
/// The commits that changed a file.
pub const GIT_HISTORY: &str = "git_history";
/// A repo's commit graph, its folder as the path.
pub const GIT_GRAPH: &str = "git_graph";

/// Which changes of a file a diff tab shows. Layouts saved before tab kinds
/// were registered hold it as is (`Deserialize`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub enum DiffOf {
    /// Not staged: the index against the working text.
    Unstaged,
    /// Staged: HEAD against the index.
    Staged,
    /// What a commit did: its parent against it.
    Commit(String),
}

impl DiffOf {
    /// As a diff tab's detail: `unstaged`, `staged` or `commit:<sha>`.
    pub fn detail(&self) -> String {
        match self {
            DiffOf::Unstaged => "unstaged".into(),
            DiffOf::Staged => "staged".into(),
            DiffOf::Commit(sha) => format!("commit:{sha}"),
        }
    }

    /// Read back from a diff tab's detail.
    pub fn from_detail(detail: &str) -> Option<DiffOf> {
        match detail {
            "unstaged" => Some(DiffOf::Unstaged),
            "staged" => Some(DiffOf::Staged),
            _ => detail.strip_prefix("commit:").map(|sha| DiffOf::Commit(sha.to_string())),
        }
    }
}

/// Which changes a diff tab of `kind` shows.
pub fn diff_of(kind: &TabKind) -> Option<DiffOf> {
    DiffOf::from_detail(kind.detail.as_deref()?)
}

/// A tab's file name (its path's last part).
fn file_name(kind: &TabKind) -> String {
    kind.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A repo whose branches the Source Control tab is to open, its field
/// focused (the status bar's branch was clicked).
#[derive(Default)]
pub struct RevealBranches(pub Option<PathBuf>);

impl Global for RevealBranches {}

/// What a view (git's, a link in rendered text) asks the workspace to open.
pub enum Open {
    Tab(TabKind),
    /// A tab beside the one asking (an agent's): see `Workspace::open_beside`.
    Beside(TabKind),
    /// A file, absolute, beside the one asking: at a 1-based line and
    /// column in the text editor, else in its usual tab.
    FileAt { path: PathBuf, line: Option<u32>, column: Option<u32> },
    /// A file, absolute, in its usual tab.
    File(PathBuf),
    /// A folder as a project, in a new window.
    Window(PathBuf),
}

#[derive(Default)]
struct Requests(Vec<Open>);

impl Global for Requests {}

/// Asks the workspace of `window` to open `what`: views hold no workspace,
/// so the request waits in a global for the command that opens it.
pub fn open(what: Open, window: &mut Window, cx: &mut App) {
    cx.default_global::<Requests>().0.push(what);
    window.dispatch_action(Box::new(RunCommand { id: "git.open_requested".into() }), cx);
}

/// The diff tab of `path` (absolute) in the project at `root`.
pub fn diff_tab(root: &Path, path: &Path, of: DiffOf) -> TabKind {
    TabKind::with_path(GIT_DIFF, path.strip_prefix(root).unwrap_or(path)).with_detail(of.detail())
}

/// `"git"` settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitSettings {
    /// Minutes between fetches from every remote; 0: never.
    pub auto_fetch: u32,
}

impl yaat_core::settings::Settings for GitSettings {
    const NAMESPACE: &'static str = "git";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[Field {
            key: "auto_fetch",
            title: "Fetch every",
            help: "Minutes between fetches from every remote, so behind counts stay true; 0 never fetches.",
            kind: Kind::Number { min: 0., max: 120., step: 1., from: 0. },
        }]
    };
}

pub struct GitModule;

impl Module for GitModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<GitSettings>();
        register_tabs(r);
        r.on_project_open(|root, cx| {
            let git = Git::install(root.to_path_buf(), cx);
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        });
        r.command("git.open_requested", "Git: Open What a View Asked For", |w, _, cx| {
            for what in std::mem::take(&mut cx.default_global::<Requests>().0) {
                match what {
                    Open::Tab(kind) => w.open_kind(kind, cx),
                    Open::Beside(kind) => {
                        w.open_beside(kind, cx);
                    }
                    Open::FileAt { path, line, column } => w.open_file_beside(&path, line, column, cx),
                    Open::File(path) => w.open_file(&path, cx),
                    Open::Window(path) => crate::files::projects::open_in_new_window(&path),
                }
            }
        });
        r.command("git.show", "Source Control", |w, _, cx| w.show_view(TabKind::of(SOURCE_CONTROL), cx))
            .key("ctrl-shift-g")
            .agent_callable();
        r.menu_command("app.view", "git.show").group("1_docks").order(3);
        r.command("git.open_changes", "Open Changes", |w, _, cx| {
            if let Some((path, false)) = w.target_path(cx) {
                let kind = diff_tab(w.root(), &path, DiffOf::Unstaged);
                w.open_kind(kind, cx);
            }
        })
        .when("resource.path && !resource.is_dir");
        r.menu_command("file_tree.entry", "git.open_changes").group("3_git");
        r.menu_command("tab", "git.open_changes").group("3_git");
        r.command("git.graph", "Git: Commit Graph", |w, _, cx| {
            let repo = Git::global(cx).and_then(|g| g.read(cx).shown_repo(w.root(), cx).map(|r| r.shown.clone()));
            if let Some(repo) = repo {
                let rel = repo.strip_prefix(w.root()).unwrap_or(&repo).to_path_buf();
                w.open_kind(TabKind::with_path(GIT_GRAPH, rel), cx);
            }
        });
        r.menu_command("app.view", "git.graph").group("1_docks").order(4);
        r.command("git.file_history", "Open File History", |w, _, cx| {
            if let Some((path, false)) = w.target_path(cx) {
                let rel = path.strip_prefix(w.root()).unwrap_or(&path).to_path_buf();
                w.open_kind(TabKind::with_path(GIT_HISTORY, rel), cx);
            }
        })
        .when("resource.path && !resource.is_dir");
        r.menu_command("file_tree.entry", "git.file_history").group("3_git");
        r.menu_command("tab", "git.file_history").group("3_git");
        r.command("git.sync", "Git: Sync (Pull, then Push)", |_, _, cx| {
            if let Some(git) = Git::global(cx) {
                git.update(cx, |git, cx| git.sync(cx));
            }
        });
        r.status_item("git.branch", StatusSide::Left, |s, cx| {
            let git = Git::global(cx)?;
            let git = git.read(cx);
            let repo = git.shown_repo(s.root, cx)?;
            let b = &repo.status.branch;
            let name = match (&b.name, &b.oid) {
                (Some(name), _) => name.clone(),
                (None, Some(oid)) => format!("({})", &oid[..oid.len().min(7)]),
                (None, None) => return None,
            };
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S4))
                    .child(div().text_color(s.theme.text_faint).child("branch"))
                    .child(name)
                    .into_any_element(),
            )
        })
        .order(0)
        .command("git.branches");
        r.command("git.branches", "Git: Branches", |w, _, cx| {
            let repo = Git::global(cx).and_then(|g| g.read(cx).shown_repo(w.root(), cx).map(|r| r.root.clone()));
            cx.set_global(RevealBranches(repo));
            w.reveal_view(TabKind::of(SOURCE_CONTROL), cx);
        });
        // Who last changed the caret's line, and when; nothing on a line
        // not committed yet.
        r.status_item("git.blame", StatusSide::Left, |s, cx| {
            let editor = crate::editor::active(cx)?;
            let c = editor.read(cx).caret_blame(cx)??;
            let text = format!("{}, {}", c.author, git::ago(c.time, crate::editor::now_secs()));
            Some(div().text_color(s.theme.text_faint).child(text).into_any_element())
        })
        .order(2);
        // How the branch stands with its upstream; a click syncs.
        r.status_item("git.sync", StatusSide::Left, |s, cx| {
            let git = Git::global(cx)?;
            let git = git.read(cx);
            let repo = git.shown_repo(s.root, cx)?;
            let b = &repo.status.branch;
            let t = s.theme;
            let (text, color) = match (&repo.sync, &b.upstream) {
                (Sync::Running, _) => ("syncing…".to_string(), t.text_faint),
                (Sync::Failed(e), _) => (format!("sync failed: {}", verdict(e)), t.ansi[1]),
                (Sync::Idle, Some(_)) => (format!("↓{} ↑{}", b.behind, b.ahead), t.text_muted),
                (Sync::Idle, None) => return None,
            };
            Some(div().text_color(color).child(text).into_any_element())
        })
        .order(1)
        .command("git.sync");
    }
}

fn register_tabs(r: &mut Registry) {
    r.tab_kind(TabKindDef {
        id: GIT_DIFF,
        panel: false,
        shows_file: false,
        title: Rc::new(|kind, _, _| {
            let name = file_name(kind);
            match diff_of(kind) {
                Some(DiffOf::Unstaged) => format!("{name} (changes)"),
                Some(DiffOf::Staged) => format!("{name} (staged)"),
                Some(DiffOf::Commit(sha)) => format!("{name} ({})", &sha[..sha.len().min(7)]),
                None => name,
            }
            .into()
        }),
        build: Rc::new(|w, _, kind, cx| {
            let (path, of, theme) = (w.root().join(kind.path.as_deref()?), diff_of(kind)?, w.theme());
            let buffer = w.buffer_source(path.clone(), cx);
            Some(Item::any(cx.new(|cx| diff::DiffView::new(path, of, buffer, theme, cx)).into()))
        }),
    });
    r.tab_kind(TabKindDef {
        id: SOURCE_CONTROL,
        panel: true,
        shows_file: false,
        title: Rc::new(|_, _, _| "Source Control".into()),
        build: Rc::new(|w, _, _, cx| {
            let workspace = cx.entity().downgrade();
            let open: scm::OpenBuffers =
                Rc::new(move |under, cx| workspace.read_with(cx, |w, _| w.buffers_under(under)).unwrap_or_default());
            let theme = w.theme();
            Some(Item::any(cx.new(|cx| scm::ScmView::new(open, theme, cx)).into()))
        }),
    });
    r.tab_kind(TabKindDef {
        id: GIT_HISTORY,
        panel: false,
        shows_file: false,
        title: Rc::new(|kind, _, _| format!("{} (history)", file_name(kind)).into()),
        build: Rc::new(|w, _, kind, cx| {
            let (path, theme) = (w.root().join(kind.path.as_deref()?), w.theme());
            Some(Item::any(cx.new(|cx| history::HistoryView::new(path, theme, cx)).into()))
        }),
    });
    r.tab_kind(TabKindDef {
        id: GIT_GRAPH,
        panel: false,
        shows_file: false,
        title: Rc::new(|kind, _, _| match kind.path.as_ref().and_then(|p| p.file_name()) {
            Some(name) => format!("{} (graph)", name.to_string_lossy()).into(),
            None => "Commit Graph".into(),
        }),
        build: Rc::new(|w, _, kind, cx| {
            let (path, theme) = (w.root().join(kind.path.as_deref()?), w.theme());
            Some(Item::any(cx.new(|cx| commit_graph::GraphView::new(path, theme, cx)).into()))
        }),
    });
}

/// What git concluded: its last line before any hints ("Automatic merge
/// failed; …", "error: failed to push …", "fatal: …").
fn verdict(said: &str) -> &str {
    said.lines().rev().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("hint:")).unwrap_or(said)
}

/// The last sync of a repo, while it shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Sync {
    #[default]
    Idle,
    Running,
    /// What git said; cleared by the next sync.
    Failed(String),
}

impl Repo {
    /// `path` from the repo's top folder, whether named by its real path or
    /// as the project names it; None outside the repo.
    pub fn relative(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(&self.root).or_else(|_| path.strip_prefix(&self.shown)).ok().map(Path::to_path_buf)
    }
}

/// How a file or folder shows in the tree, weakest first: a folder takes
/// the strongest of what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tint {
    Ignored,
    /// New: untracked, added, renamed or copied.
    Added,
    /// Modified or deleted.
    Modified,
    Conflicted,
}

/// One repo of the project, as last read.
pub struct Repo {
    /// Its top folder, its real path; `shown`, as the project names it
    /// (symlinks kept).
    pub root: PathBuf,
    pub shown: PathBuf,
    pub sync: Sync,
    pub status: Status,
    /// Its branches, local first; what it is midway through, if anything.
    pub branches: Vec<BranchRef>,
    pub state: Option<State>,
    pub stashes: Vec<Stash>,
    pub worktrees: Vec<Worktree>,
    /// Watched for changes: its git folder and the folders of its files.
    folders: Vec<PathBuf>,
    /// Tints of the files and folders it lists, by path as the project names
    /// them (under the project's folder as opened, symlinks kept).
    tints: HashMap<PathBuf, Tint>,
}

pub struct Git {
    root: PathBuf,
    /// The repo the project is in first, then those below it.
    pub repos: Vec<Repo>,
    watch: Option<Watch>,
    /// What runs in a repo now ("Pushing"), and the last error there, by
    /// repo; kept across reads.
    pub busy: HashMap<PathBuf, &'static str>,
    pub errors: HashMap<PathBuf, String>,
    /// A read is under way; `again`: something changed meanwhile.
    reading: bool,
    again: bool,
}

struct GitGlobal(Entity<Git>);

impl Global for GitGlobal {}

impl Git {
    fn install(root: PathBuf, cx: &mut App) -> Entity<Git> {
        let git = cx.new(|cx| {
            let mut git = Self {
                root,
                repos: Vec::new(),
                watch: None,
                busy: HashMap::new(),
                errors: HashMap::new(),
                reading: false,
                again: false,
            };
            // The project folder too, for a repo made in it (`git init`).
            let watch = crate::shell::watch::watch(
                cx,
                |git: &mut Self, _| {
                    std::iter::once(git.root.clone()).chain(git.repos.iter().flat_map(|r| r.folders.clone())).collect()
                },
                |git, cx| git.refresh(cx),
            );
            git.watch = Some(watch);
            git.refresh(cx);
            git.auto_fetch(cx);
            git
        });
        cx.set_global(GitGlobal(git.clone()));
        git
    }

    /// The project's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn global(cx: &App) -> Option<Entity<Git>> {
        cx.try_global::<GitGlobal>().map(|g| g.0.clone())
    }

    /// The repo holding `path`: the innermost, when repos nest.
    pub fn repo_of(&self, path: &Path) -> Option<&Repo> {
        self.repos.iter().filter(|r| r.relative(path).is_some()).max_by_key(|r| r.root.components().count())
    }

    /// The repo of the file shown, else the project's; None for another
    /// project's window or outside a repo.
    pub fn shown_repo(&self, root: &Path, cx: &App) -> Option<&Repo> {
        if self.root != root {
            return None;
        }
        let shown = crate::editor::active(cx).map(|e| e.read(cx).buffer().read(cx).path.clone());
        shown.and_then(|p| self.repo_of(&p)).or(self.repos.first())
    }

    /// Runs `op` on the repo at `repo` off the UI thread, `doing` saying what
    /// for the Source Control tab; then reads the repos again. Its error, if
    /// any, stays shown until the next action there.
    pub fn act(
        &mut self,
        repo: &Path,
        doing: &'static str,
        op: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.act_then(repo, doing, op, |_, _| {}, cx);
    }

    /// [`Self::act`], then `then` on the UI thread, told whether it worked.
    pub fn act_then(
        &mut self,
        repo: &Path,
        doing: &'static str,
        op: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut App, bool) + 'static,
        cx: &mut Context<Self>,
    ) {
        let repo = repo.to_path_buf();
        self.errors.remove(&repo);
        self.busy.insert(repo.clone(), doing);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let at = repo.clone();
            let done = cx.background_executor().spawn(async move { op(&at) }).await;
            this.update(cx, |git, cx| {
                git.busy.remove(&repo);
                let worked = done.is_ok();
                if let Err(e) = done {
                    git.errors.insert(repo, e);
                }
                git.refresh(cx);
                then(cx, worked);
            })
            .ok();
        })
        .detach();
    }

    /// Pulls then pushes the repo shown, off the UI thread; its status item
    /// says how it goes.
    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let Some(repo) = self.shown_repo(&root, cx).filter(|r| r.sync != Sync::Running).map(|r| r.root.clone()) else {
            return;
        };
        self.set_sync(&repo, Sync::Running, cx);
        cx.spawn(async move |this, cx| {
            let at = repo.clone();
            let done = cx.background_executor().spawn(async move { git::sync(&at) }).await;
            this.update(cx, |git, cx| {
                git.set_sync(&repo, done.err().map_or(Sync::Idle, Sync::Failed), cx);
                git.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_sync(&mut self, repo: &Path, sync: Sync, cx: &mut Context<Self>) {
        if let Some(r) = self.repos.iter_mut().find(|r| r.root == repo) {
            r.sync = sync;
            cx.notify();
        }
    }

    /// How `path` (as the project names it) shows: its own tint, else that of
    /// an ignored folder it is in.
    pub fn tint(&self, path: &Path) -> Option<Tint> {
        let own = self.repos.iter().find_map(|r| r.tints.get(path));
        own.copied().or_else(|| {
            let ignored = |p: &Path| self.repos.iter().any(|r| r.tints.get(p) == Some(&Tint::Ignored));
            path.ancestors().skip(1).any(ignored).then_some(Tint::Ignored)
        })
    }

    /// Fetches every repo every `git.auto_fetch` minutes, quietly: a fetch
    /// that fails (offline) is tried again next time. The setting is read
    /// each round, so a change applies from the next.
    fn auto_fetch(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(minutes) = this.update(cx, |_, cx| registry::settings::<GitSettings>(cx, None).auto_fetch)
                else {
                    return;
                };
                // Off: look at the setting again in a minute.
                cx.background_executor().timer(Duration::from_secs(60 * u64::from(minutes.max(1)))).await;
                if minutes == 0 {
                    continue;
                }
                let Ok(repos) = this.update(cx, |git, _| git.repos.iter().map(|r| r.root.clone()).collect::<Vec<_>>())
                else {
                    return;
                };
                cx.background_executor()
                    .spawn(async move {
                        for r in repos {
                            let _ = git::fetch_unasked(&r);
                        }
                    })
                    .await;
                if this.update(cx, |git, cx| git.refresh(cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Reads the repos and their status again, off the UI thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading {
            self.again = true;
            return;
        }
        self.reading = true;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let repos = cx.background_executor().spawn(async move { read(&root) }).await;
            this.update(cx, |git, cx| {
                // A sync under way or failed stays shown across reads.
                let mut repos = repos;
                for r in &mut repos {
                    if let Some(old) = git.repos.iter().find(|o| o.root == r.root) {
                        r.sync = old.sync.clone();
                    }
                }
                git.repos = repos;
                git.reading = false;
                // The folders may have changed: watch them.
                if let Some(w) = &git.watch {
                    w.resync();
                }
                cx.notify();
                if std::mem::take(&mut git.again) {
                    git.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

fn read(project: &Path) -> Vec<Repo> {
    // Repos are named by their real path; the tree by the project's.
    let real = project.canonicalize().unwrap_or_else(|_| project.to_path_buf());
    git::repos(project)
        .into_iter()
        .filter_map(|root| {
            // A folder that stopped being a repo since it was found is left out.
            let status = git::status(&root).ok()?;
            // ponytail: one watch per folder holding tracked files; a repo with
            // tens of thousands of folders may meet the inotify watch limit.
            let folders = git::git_dir(&root).into_iter().chain(git::tracked_dirs(&root)).collect();
            let shown = match root.strip_prefix(&real) {
                Ok(rel) => project.join(rel),
                Err(_) => root.clone(),
            };
            let tints = tints(&shown, &status);
            let (branches, state) = (git::branches(&root), git::state(&root));
            let (stashes, worktrees) = (git::stashes(&root), git::worktrees(&root));
            Some(Repo { root, shown, sync: Sync::Idle, status, branches, state, stashes, worktrees, folders, tints })
        })
        .collect()
}

/// The tint of each file `status` lists, under `root`, and of each folder
/// above it in the repo; an ignored folder is listed as itself.
fn tints(root: &Path, status: &Status) -> HashMap<PathBuf, Tint> {
    let mut out = HashMap::new();
    for f in &status.files {
        let tint = match (f.staged, f.unstaged) {
            (_, Some(Change::Conflicted)) => Tint::Conflicted,
            (_, Some(Change::Ignored)) => Tint::Ignored,
            (_, Some(Change::Modified | Change::Deleted | Change::TypeChanged)) => Tint::Modified,
            (Some(Change::Modified | Change::Deleted | Change::TypeChanged), _) => Tint::Modified,
            _ => Tint::Added,
        };
        let path = root.join(&f.path);
        // Folders show what they hold, but an ignored file does not dim them.
        if tint != Tint::Ignored {
            for dir in path.ancestors().skip(1).take_while(|d| d.starts_with(root) && *d != root) {
                let t = out.entry(dir.to_path_buf()).or_insert(tint);
                *t = (*t).max(tint);
            }
        }
        out.insert(path, tint);
    }
    out
}

#[test]
fn files_and_the_folders_above_them_are_tinted() {
    use yaat_core::vcs::git::FileStatus;
    let file = |path: &str, staged, unstaged| FileStatus { path: path.into(), staged, unstaged, from: None };
    let status = Status {
        files: vec![
            file("src/new.rs", None, Some(Change::Untracked)),
            file("src/deep/edit.rs", Some(Change::Added), Some(Change::Modified)),
            file("src/deep/both.rs", None, Some(Change::Conflicted)),
            file("build/", None, Some(Change::Ignored)),
            file("gone.rs", Some(Change::Deleted), None),
        ],
        ..Status::default()
    };
    let t = tints(Path::new("/p"), &status);
    let at = |p: &str| t.get(Path::new(p)).copied();
    assert_eq!(at("/p/src/new.rs"), Some(Tint::Added));
    assert_eq!(at("/p/src/deep/edit.rs"), Some(Tint::Modified));
    assert_eq!(at("/p/src/deep"), Some(Tint::Conflicted));
    assert_eq!(at("/p/src"), Some(Tint::Conflicted));
    assert_eq!(at("/p/build"), Some(Tint::Ignored));
    assert_eq!(at("/p/gone.rs"), Some(Tint::Modified));
    assert_eq!(at("/p"), None);
}

#[test]
fn the_verdict_is_the_last_line_before_hints() {
    let said = "From /up\n   a..b  main -> origin/main\nAuto-merging f.txt\nCONFLICT (content): Merge conflict in f.txt\nAutomatic merge failed; fix conflicts and then commit the result.";
    assert_eq!(verdict(said), "Automatic merge failed; fix conflicts and then commit the result.");
    let push = "To /up\n ! [rejected]  main -> main (fetch first)\nerror: failed to push some refs to '/up'\nhint: Updates were rejected\nhint: ";
    assert_eq!(verdict(push), "error: failed to push some refs to '/up'");
}
