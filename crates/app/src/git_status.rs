//! The project's current git branch in the status bar, read with the `git`
//! command (Stele: project/scroll/architecture/git-integration) off the UI
//! thread, again whenever the repository's git folder changes (a checkout
//! from a terminal shows at once).

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use gpui::{Context, Global, div, prelude::*, px};
use yaat_ui::theme::space;

use crate::{
    registry::{Module, Registry, StatusSide},
    workspace::Workspace,
};

/// The branch of the project at the path, as last read; None outside a repo.
#[derive(Default)]
struct Branch(Option<(PathBuf, String)>);

impl Global for Branch {}

pub struct GitModule;

impl Module for GitModule {
    fn register(&self, r: &mut Registry) {
        r.on_project_open(|root, cx| {
            let root = root.to_path_buf();
            refresh(root.clone(), cx);
            // The git folder, or the project's while there is no repository
            // (a `git init` shows too).
            let at = root.clone();
            crate::watch::watch(cx, move |_, _| vec![git_dir(&at).unwrap_or_else(|| at.clone())], move |_, cx| {
                refresh(root.clone(), cx)
            });
        });
        r.status_item("git.branch", StatusSide::Left, |s, cx| {
            let (_, branch) = cx.try_global::<Branch>()?.0.as_ref().filter(|(root, _)| root == s.root)?;
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S4))
                    .child(div().text_color(s.theme.text_faint).child("branch"))
                    .child(branch.clone())
                    .into_any_element(),
            )
        })
        .order(0);
    }
}

/// Reads the branch off the UI thread; redraws if it changed.
fn refresh(root: PathBuf, cx: &mut Context<Workspace>) {
    cx.spawn(async move |this, cx| {
        let at = root.clone();
        let branch = cx.background_executor().spawn(async move { read_branch(&at) }).await;
        this.update(cx, |_, cx| {
            let now = branch.map(|b| (root, b));
            if cx.try_global::<Branch>().map(|b| &b.0) != Some(&now) {
                cx.set_global(Branch(now));
                cx.notify();
            }
        })
        .ok();
    })
    .detach();
}

/// The git folder of the repository `root` is in: `.git` in it or a folder
/// above, or for a worktree the folder its `.git` file points to.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.ancestors().map(|d| d.join(".git")).find(|p| p.exists())?;
    if dot.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let to = Path::new(text.strip_prefix("gitdir:")?.trim());
    Some(dot.parent()?.join(to))
}

/// The branch checked out in `root`, or the short commit when detached;
/// None outside a repo or without `git`.
fn read_branch(root: &Path) -> Option<String> {
    let git = |args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(root).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    match git(&["rev-parse", "--abbrev-ref", "HEAD"])?.as_str() {
        "HEAD" => git(&["rev-parse", "--short", "HEAD"]).map(|sha| format!("({sha})")),
        branch => Some(branch.to_string()),
    }
}

#[test]
fn the_git_folder_is_found_from_a_subfolder_and_a_worktree() {
    let dir = std::env::temp_dir().join(format!("yaat-git-dir-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
    std::fs::create_dir_all(dir.join("repo/sub")).unwrap();
    std::fs::create_dir_all(dir.join("wt")).unwrap();
    std::fs::write(dir.join("wt/.git"), "gitdir: ../repo/.git/worktrees/wt\n").unwrap();
    assert_eq!(git_dir(&dir.join("repo/sub")), Some(dir.join("repo/.git")));
    assert_eq!(git_dir(&dir.join("wt")), Some(dir.join("wt/../repo/.git/worktrees/wt")));
    std::fs::remove_dir_all(&dir).unwrap();
}
