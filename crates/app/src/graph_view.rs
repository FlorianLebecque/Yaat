//! A repo's commit graph tab (Stele: project/scroll/architecture/git-integration):
//! the newest commits of every branch in lanes, their refs, the commits to
//! push (↑) and to pull (↓). A commit lists its files, each opening what it
//! did there. Read again when the repo model changes.

use std::{collections::HashSet, path::PathBuf};

use gpui::{Context, Hsla, ScrollEvent, SharedString, Window, div, prelude::*, px};
use yaat_core::git::{self as core_git, Change, GraphCommit, GraphRow};
use yaat_ui::{
    Theme,
    components::{ScrollArea, line},
    theme::{fonts, metrics, space},
};

use crate::{
    git::{self, Git, Open},
    layout::DiffOf,
};

/// How many commits are read.
// ponytail: the newest 500 only; a "more" row when a repo's history is wanted further back.
const LIMIT: usize = 500;
/// A lane's width, a line's thickness, a commit's dot.
const LANE_W: f32 = 14.;
const LINE_W: f32 = 2.;
const DOT: f32 = 8.;
/// The age column ("3 months ago"), so summaries line up.
const AGE_W: f32 = 110.;

pub struct GraphView {
    /// The repo's top folder, as the project names it.
    repo: PathBuf,
    commits: Vec<GraphCommit>,
    rows: Vec<GraphRow>,
    outgoing: HashSet<String>,
    incoming: HashSet<String>,
    /// Commits whose files are shown, and those files.
    files: std::collections::HashMap<String, Vec<(Change, PathBuf)>>,
    scroll: ScrollArea,
    theme: Theme,
}

impl GraphView {
    pub fn new(repo: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |this, _, cx| this.reload(cx)).detach();
        }
        let mut view = Self {
            repo,
            commits: Vec::new(),
            rows: Vec::new(),
            outgoing: HashSet::new(),
            incoming: HashSet::new(),
            files: Default::default(),
            scroll: ScrollArea::new(22.),
            theme,
        };
        view.reload(cx);
        view
    }

    /// The repo's real folder, for running git there.
    fn root(&self, cx: &Context<Self>) -> Option<PathBuf> {
        Git::global(cx)?.read(cx).repo_of(&self.repo).map(|r| r.root.clone())
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.root(cx) else { return };
        cx.spawn(async move |this, cx| {
            let (commits, (outgoing, incoming)) = cx
                .background_executor()
                .spawn(async move { (core_git::graph_commits(&root, LIMIT), core_git::outgoing_incoming(&root)) })
                .await;
            this.update(cx, |this, cx| {
                this.rows = core_git::graph_rows(&commits);
                (this.commits, this.outgoing, this.incoming) = (commits, outgoing, incoming);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows a commit's files (read off the UI thread), or hides them.
    fn toggle(&mut self, sha: String, cx: &mut Context<Self>) {
        if self.files.remove(&sha).is_some() {
            return cx.notify();
        }
        let Some(root) = self.root(cx) else { return };
        cx.spawn(async move |this, cx| {
            let at = sha.clone();
            let files = cx.background_executor().spawn(async move { core_git::commit_files(&root, &at) }).await;
            this.update(cx, |this, cx| {
                this.files.insert(sha, files);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// A lane's colour, cycling through the theme's six.
fn lane_color(t: &Theme, lane: usize) -> Hsla {
    t.ansi[1 + lane % 6]
}

/// The graph's cell for one row: lanes passing, coming in, leaving, and
/// the commit's dot (ringed for HEAD). `row: None`: a row of files under a
/// commit, where only the lanes going on show.
fn cell(t: &Theme, row: &GraphRow, files_row: bool, head: bool, h: f32, width: usize) -> gpui::Div {
    let x = |l: usize| l as f32 * LANE_W + LANE_W / 2.;
    let mid = h / 2.;
    let vertical = |l: usize, top: f32, bottom: f32| {
        div()
            .absolute()
            .left(px(x(l) - LINE_W / 2.))
            .w(px(LINE_W))
            .top(px(top))
            .h(px(bottom - top))
            .bg(lane_color(t, l))
    };
    let horizontal = |a: usize, b: usize| {
        let (from, to) = (x(a.min(b)), x(a.max(b)));
        div()
            .absolute()
            .top(px(mid - LINE_W / 2.))
            .h(px(LINE_W))
            .left(px(from))
            .w(px(to - from))
            .bg(lane_color(t, if a == row.lane { b } else { a }))
    };
    let mut d = div().relative().flex_none().h(px(h)).w(px(width as f32 * LANE_W));
    if files_row {
        // Under a commit: what leaves it, and what passes it, carries on.
        let going: HashSet<usize> = row.to_below.iter().chain(&row.through).copied().collect();
        return d.children(going.into_iter().map(|l| vertical(l, 0., h)));
    }
    d = d.children(row.through.iter().map(|&l| vertical(l, 0., h)));
    for &l in &row.from_above {
        d = d.child(vertical(l, 0., mid));
        if l != row.lane {
            d = d.child(horizontal(l, row.lane));
        }
    }
    for &l in &row.to_below {
        d = d.child(vertical(l, mid, h));
        if l != row.lane {
            d = d.child(horizontal(row.lane, l));
        }
    }
    let size = if head { DOT + 2. } else { DOT };
    d.child(
        div()
            .absolute()
            .left(px(x(row.lane) - size / 2.))
            .top(px(mid - size / 2.))
            .size(px(size))
            .rounded_full()
            .bg(if head { t.editor } else { lane_color(t, row.lane) })
            .when(head, |d| d.border(px(LINE_W)).border_color(lane_color(t, row.lane))),
    )
}

impl Render for GraphView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx.reduce_motion());
        let h = t.style.row_h;
        let width = self.rows.iter().map(|r| r.width).max().unwrap_or(1);
        let now = crate::editor::now_secs();
        let project = Git::global(cx).map(|g| g.read(cx).root().to_path_buf()).unwrap_or_default();
        let mut items: Vec<gpui::AnyElement> = Vec::new();
        for (i, (c, row)) in self.commits.iter().zip(&self.rows).enumerate() {
            let head = c.refs.iter().any(|r| r == "HEAD" || r.starts_with("HEAD -> "));
            let sha = c.commit.sha.clone();
            let mark = if self.outgoing.contains(&sha) {
                Some(("↑", "to push"))
            } else if self.incoming.contains(&sha) {
                Some(("↓", "to pull"))
            } else {
                None
            };
            // `origin/HEAD` only names another ref.
            let refs = c.refs.iter().filter(|r| !r.ends_with("/HEAD")).map(|r| {
                let r = r.strip_prefix("HEAD -> ").unwrap_or(r);
                div()
                    .flex_none()
                    .px(px(space::S4))
                    .rounded(px(t.style.small_radius))
                    .bg(t.accent_fill)
                    .text_size(px(fonts::CAPTION))
                    .text_color(t.text)
                    .child(r.to_string())
            });
            let toggle = sha.clone();
            items.push(
                div()
                    .id(("graph", i))
                    .h(px(h))
                    .px(px(metrics::GAP))
                    .flex()
                    .items_center()
                    .gap(px(space::S6))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover))
                    .child(cell(&t, row, false, head, h, width))
                    .children(refs)
                    .child(line(SharedString::from(c.commit.summary.clone())).flex_1().min_w_0().text_color(t.text))
                    .children(mark.map(|(m, _)| div().flex_none().text_color(t.accent).child(m)))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_faint)
                            .child(c.commit.author.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(AGE_W))
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_faint)
                            .child(core_git::ago(c.commit.time, now)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(toggle.clone(), cx)))
                    .into_any_element(),
            );
            // Its files, each opening what the commit did there.
            for (k, (change, path)) in self.files.get(&sha).into_iter().flatten().enumerate() {
                let tab = git::diff_tab(&project, &self.repo.join(path), DiffOf::Commit(sha.clone()));
                let open = std::cell::Cell::new(Some(Open::Tab(tab)));
                let letter = match change {
                    Change::Added => "A",
                    Change::Deleted => "D",
                    _ => "M",
                };
                items.push(
                    div()
                        .id(SharedString::from(format!("graph-file-{i}-{k}")))
                        .h(px(h))
                        .px(px(metrics::GAP))
                        .flex()
                        .items_center()
                        .gap(px(space::S6))
                        .cursor_pointer()
                        .hover(|d| d.bg(t.card_hover))
                        .child(cell(&t, row, true, false, h, width))
                        .child(div().w(px(space::S16)).flex_none().text_color(t.text_muted).child(letter))
                        .child(line(SharedString::from(path.display().to_string())).text_color(t.text_muted))
                        .on_click(move |_, window, cx| {
                            if let Some(open) = open.take() {
                                git::open(open, window, cx);
                            }
                        })
                        .into_any_element(),
                );
            }
        }
        self.scroll
            .render("commit-graph", window, div().flex().flex_col().py(px(space::S8)).children(items))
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
