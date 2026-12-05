//! The project's git repos (Stele: project/scroll/architecture/git-integration):
//! the repo the project is in and those below it, each with its status, read
//! with `yaat_core::git` off the UI thread and again whenever a file git
//! knows or a git folder changes. A project switch replaces it. The status
//! bar shows the branch from it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use gpui::{App, AppContext, Context, Entity, Global, div, prelude::*, px};
use yaat_core::git::{self, Change, Status};
use yaat_ui::theme::space;

use crate::{
    registry::{Module, Registry, StatusSide},
    watch::Watch,
};

pub struct GitModule;

impl Module for GitModule {
    fn register(&self, r: &mut Registry) {
        r.on_project_open(|root, cx| {
            let git = Git::install(root.to_path_buf(), cx);
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        });
        r.status_item("git.branch", StatusSide::Left, |s, cx| {
            let git = Git::global(cx)?;
            let git = git.read(cx);
            if git.root != s.root {
                return None;
            }
            // The repo of the file shown, else the project's.
            let shown = crate::editor::active(cx).map(|e| e.read(cx).buffer().read(cx).path.clone());
            let repo = shown.and_then(|p| git.repo_of(&p)).or(git.repos.first())?;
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
        .order(0);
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
    /// Its top folder.
    pub root: PathBuf,
    pub status: Status,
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
    /// A read is under way; `again`: something changed meanwhile.
    reading: bool,
    again: bool,
}

struct GitGlobal(Entity<Git>);

impl Global for GitGlobal {}

impl Git {
    fn install(root: PathBuf, cx: &mut App) -> Entity<Git> {
        let git = cx.new(|cx| {
            let mut git = Self { root, repos: Vec::new(), watch: None, reading: false, again: false };
            // The project folder too, for a repo made in it (`git init`).
            let watch = crate::watch::watch(
                cx,
                |git: &mut Self, _| {
                    std::iter::once(git.root.clone()).chain(git.repos.iter().flat_map(|r| r.folders.clone())).collect()
                },
                |git, cx| git.refresh(cx),
            );
            git.watch = Some(watch);
            git.refresh(cx);
            git
        });
        cx.set_global(GitGlobal(git.clone()));
        git
    }

    pub fn global(cx: &App) -> Option<Entity<Git>> {
        cx.try_global::<GitGlobal>().map(|g| g.0.clone())
    }

    /// The repo holding `path`: the innermost, when repos nest.
    pub fn repo_of(&self, path: &Path) -> Option<&Repo> {
        self.repos.iter().filter(|r| path.starts_with(&r.root)).max_by_key(|r| r.root.components().count())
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
            Some(Repo { root, status, folders, tints })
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
    use yaat_core::git::FileStatus;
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
