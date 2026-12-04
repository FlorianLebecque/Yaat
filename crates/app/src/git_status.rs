//! The project's current git branch in the status bar, read with the `git`
//! command (Stele: project/scroll/architecture/git-integration) every few
//! seconds, off the UI thread.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use gpui::{Global, div, prelude::*, px};
use yaat_ui::theme::space;

use crate::registry::{Module, Registry, StatusSide};

/// How often the branch is read again (a checkout from a terminal shows
/// this soon after).
const POLL: Duration = Duration::from_secs(3);

/// The branch of the project at the path, as last read; None outside a repo.
#[derive(Default)]
struct Branch(Option<(PathBuf, String)>);

impl Global for Branch {}

pub struct GitModule;

impl Module for GitModule {
    fn register(&self, r: &mut Registry) {
        r.on_project_open(|root, cx| {
            let root = root.to_path_buf();
            cx.spawn(async move |this, cx| {
                loop {
                    let at = root.clone();
                    let branch = cx.background_executor().spawn(async move { read_branch(&at) }).await;
                    let gone = this
                        .update(cx, |_, cx| {
                            let now = branch.map(|b| (root.clone(), b));
                            if cx.try_global::<Branch>().map(|b| &b.0) != Some(&now) {
                                cx.set_global(Branch(now));
                                cx.notify();
                            }
                        })
                        .is_err();
                    if gone {
                        return;
                    }
                    cx.background_executor().timer(POLL).await;
                }
            })
            .detach();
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
