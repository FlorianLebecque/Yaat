//! The project's issues: the tracker serving its remote (registered
//! forges, `yaat_core::vcs::forge`), issues fetched once and kept, the card
//! shown over a `#51` link and the issue tab.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{
    App, AppContext as _, Context, Entity, Global, Hsla, ScrollEvent, SharedString, Window, div,
    prelude::*, px,
};
use yaat_core::{
    vcs::forge::{Comment, Forge, GitHub, GitLab, Gitea, Issue, Remote, State},
    vcs::git::ago,
    rendered::markdown::{self, Doc},
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, ScrollArea, button},
    theme::{fonts, metrics, space},
};

use crate::{
    render::markdown::{Markdown, render},
    shell::layout::TabKind,
    shell::registry::{Module, Registry, TabKindDef},
    shell::tab::Item,
    viewers::SetTitle,
};

/// An issue (or pull request) of the project's tracker: its number as the
/// detail.
pub const ISSUE: &str = "issue";

/// The tab of issue `number`.
pub fn issue_tab(number: u64) -> TabKind {
    TabKind::of(ISSUE).with_detail(number.to_string())
}

pub struct IssuesModule;

impl Module for IssuesModule {
    fn register(&self, r: &mut Registry) {
        r.forge(Gitea);
        r.forge(GitHub);
        r.forge(GitLab);
        r.on_project_open(|root, cx| Issues::install(root, cx));
        let number = |kind: &TabKind| kind.detail.as_deref().and_then(|d| d.parse::<u64>().ok());
        r.tab_kind(TabKindDef {
            id: ISSUE,
            panel: false,
            shows_file: false,
            title: std::rc::Rc::new(move |kind, _, set| {
                set.cloned().unwrap_or_else(|| format!("#{}", number(kind).unwrap_or_default()).into())
            }),
            build: std::rc::Rc::new(move |w, tab, kind, cx| {
                let (number, set_title, theme) = (number(kind)?, w.title_setter(tab, cx), w.theme());
                Some(Item::any(cx.new(|cx| IssueView::new(number, set_title, theme, cx)).into()))
            }),
        });
    }
}

#[derive(Clone)]
pub enum Fetch {
    Loading,
    Ready(Arc<Issue>),
    Failed(SharedString),
}

pub struct Issues {
    /// The forge serving the project's remote; None: no tracker.
    tracker: Option<(Arc<dyn Forge>, Remote)>,
    root: PathBuf,
    fetched: HashMap<u64, Fetch>,
}

struct IssuesGlobal(Entity<Issues>);

impl Global for IssuesGlobal {}

impl Issues {
    fn install(root: &Path, cx: &mut App) {
        let forges = cx.global::<Registry>().forges().to_vec();
        let tracker = Remote::of_repo(root)
            .and_then(|r| Some((forges.into_iter().find(|f| f.serves(&r.host))?, r)));
        let issues = cx.new(|_| Issues {
            tracker,
            root: root.to_path_buf(),
            fetched: HashMap::new(),
        });
        cx.set_global(IssuesGlobal(issues));
    }

    pub fn global(cx: &App) -> Option<Entity<Issues>> {
        cx.try_global::<IssuesGlobal>().map(|g| g.0.clone())
    }

    /// Whether the project has an issue tracker: `#51` is a link only then.
    pub fn tracked(cx: &App) -> bool {
        Issues::global(cx).is_some_and(|i| i.read(cx).tracker.is_some())
    }

    /// Issue `number`, fetched in the background the first time (or `again`).
    pub fn get(&mut self, number: u64, again: bool, cx: &mut Context<Self>) -> Fetch {
        if !again && let Some(f) = self.fetched.get(&number) {
            return f.clone();
        }
        let Some((forge, remote)) = self.tracker.clone() else {
            return Fetch::Failed("This project has no issue tracker.".into());
        };
        let root = self.root.clone();
        let task = cx
            .background_executor()
            .spawn(async move { forge.issue(&root, &remote, number) });
        cx.spawn(async move |this, cx| {
            let fetched = match task.await {
                Ok(issue) => Fetch::Ready(Arc::new(issue)),
                Err(e) => Fetch::Failed(e.into()),
            };
            this.update(cx, |this, cx| {
                this.fetched.insert(number, fetched);
                cx.notify();
            })
            .ok();
        })
        .detach();
        // Shown again while it reloads.
        let shown = self
            .fetched
            .get(&number)
            .filter(|f| matches!(f, Fetch::Ready(_)))
            .cloned();
        let shown = shown.unwrap_or(Fetch::Loading);
        self.fetched.insert(number, shown.clone());
        shown
    }
}

/// Issue `number` (fetched `again`) and the project's folder; the view
/// redraws when issues arrive.
fn watch<V: 'static>(number: u64, again: bool, cx: &mut Context<V>) {
    let Some(issues) = Issues::global(cx) else {
        return;
    };
    cx.observe(&issues, |_, _, cx| cx.notify()).detach();
    issues.update(cx, |i, cx| i.get(number, again, cx));
}

/// Issue `number` as fetched so far, and the project's folder.
fn issue(number: u64, cx: &mut App) -> Option<(Fetch, PathBuf)> {
    Issues::global(cx).map(|i| i.update(cx, |i, cx| (i.get(number, false, cx), i.root.clone())))
}

fn state_color(t: &Theme, s: State) -> Hsla {
    match s {
        State::Open => t.ansi[2],
        State::Closed => t.ansi[1],
        State::Merged => t.ansi[5],
    }
}

fn state_name(s: State) -> &'static str {
    match s {
        State::Open => "Open",
        State::Closed => "Closed",
        State::Merged => "Merged",
    }
}

/// `● #51 Title`, then the author, age and labels.
fn header(issue: &Issue, size: f32, t: &Theme) -> impl IntoElement {
    let now = crate::editor::now_secs();
    let labels = issue.labels.iter().map(|l| {
        let color: Hsla = l.color.map_or(t.text_muted, |c| gpui::rgb(c).into());
        div()
            .px(px(space::S6))
            .rounded(px(t.style.small_radius))
            .bg(color.opacity(0.18))
            .text_color(color)
            .child(l.name.clone())
    });
    div()
        .flex()
        .flex_col()
        .gap(px(space::S4))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .text_size(px(size))
                .child(
                    div()
                        .flex_none()
                        .size(px(metrics::DOT))
                        .rounded_full()
                        .bg(state_color(t, issue.state)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(t.text_muted)
                        .child(format!("#{}", issue.number)),
                )
                .child(
                    div()
                        .min_w_0()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(issue.title.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(space::S6))
                .text_size(px(fonts::CAPTION))
                .text_color(t.text_faint)
                .child(format!(
                    "{}{} by {}{}",
                    state_name(issue.state),
                    if issue.pull { " pull request" } else { "" },
                    issue.author,
                    issue
                        .created
                        .map(|c| format!(", {}", ago(c, now)))
                        .unwrap_or_default()
                ))
                .children(labels),
        )
}

/// The card over a `#51` link: header and the start of the body.
pub struct IssueCard {
    number: u64,
}

impl IssueCard {
    pub fn new(number: u64, cx: &mut Context<Self>) -> Self {
        watch(number, false, cx);
        Self { number }
    }
}

/// Lines of the body the card shows.
const CARD_LINES: usize = 8;
/// The issue card's width.
const CARD_W: f32 = 420.;

impl Render for IssueCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        let fetched = issue(self.number, cx);
        let card = div()
            .w(px(CARD_W))
            .p(px(space::S10))
            .flex()
            .flex_col()
            .gap(px(space::S8))
            .rounded(px(t.style.row_radius))
            .bg(t.glass_raised)
            .border(px(t.style.border_width))
            .border_color(t.hairline)
            .shadow(yaat_ui::components::shadows(
                &t,
                t.style.raised_shadow,
                yaat_ui::components::ShadowSize::Raised,
            ))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .text_color(t.text);
        match fetched {
            Some((Fetch::Ready(issue), root)) => {
                let mut body: String = issue
                    .body
                    .lines()
                    .take(CARD_LINES)
                    .collect::<Vec<_>>()
                    .join("\n");
                if issue.body.lines().nth(CARD_LINES).is_some() {
                    body.push_str("\n\n…");
                }
                let doc = markdown::parse(&body);
                let md = Markdown {
                    src: &body,
                    doc: &doc,
                    theme: t,
                    size: fonts::CAPTION,
                    reveal: None,
                    id: "issue-card".into(),
                    select: None,
                    base: Some(&root),
                };
                card.child(header(&issue, fonts::BODY, &t))
                    .when(!body.trim().is_empty(), |d| {
                        d.child(div().h(px(1.)).bg(t.hairline))
                            .child(div().text_color(t.text_muted).child(render(&md, cx)))
                    })
            }
            Some((Fetch::Failed(e), _)) => card
                .text_color(t.text_muted)
                .child(format!("#{}: {e}", self.number)),
            _ => card
                .text_color(t.text_muted)
                .child(format!("Loading #{}…", self.number)),
        }
    }
}

/// Markdown and its source.
type Parsed = (String, Doc);

/// The issue tab: the issue, its body and comments, read fresh when opened.
pub struct IssueView {
    number: u64,
    /// The issue and its body's and comments' Markdown, parsed once.
    shown: Option<(Arc<Issue>, Vec<Parsed>)>,
    set_title: SetTitle,
    scroll: ScrollArea,
    theme: Theme,
}

impl IssueView {
    pub fn new(number: u64, set_title: SetTitle, theme: Theme, cx: &mut Context<Self>) -> Self {
        watch(number, true, cx);
        Self {
            number,
            shown: None,
            set_title,
            scroll: ScrollArea::new(22.),
            theme,
        }
    }
}

/// A readable column, centred in wide panes.
const MAX_WIDTH: f32 = 780.;

impl Render for IssueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx);
        let (fetched, root) =
            issue(self.number, cx).unwrap_or((Fetch::Failed("No project.".into()), PathBuf::new()));
        if let Fetch::Ready(issue) = &fetched
            && !self
                .shown
                .as_ref()
                .is_some_and(|(s, _)| Arc::ptr_eq(s, issue))
        {
            let texts = std::iter::once(&issue.body)
                .chain(issue.comments.iter().map(|c: &Comment| &c.body));
            self.shown = Some((
                issue.clone(),
                texts.map(|s| (s.clone(), markdown::parse(s))).collect(),
            ));
            (self.set_title)(format!("#{} {}", issue.number, issue.title).into(), cx);
        }
        let now = crate::editor::now_secs();
        let content = match (&self.shown, &fetched) {
            (Some((issue, docs)), _) => {
                let md = |i: usize, cx: &mut App| {
                    let (src, doc) = &docs[i];
                    let md = Markdown {
                        src,
                        doc,
                        theme: t,
                        size: fonts::BODY + 1.,
                        reveal: None,
                        id: format!("issue-{i}").into(),
                        select: None,
                        base: Some(&root),
                    };
                    render(&md, cx)
                };
                let url = issue.url.clone();
                let mut col = div().flex().flex_col().gap(px(metrics::GAP)).child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(space::S8))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(header(issue, fonts::BODY + 4., &t)),
                        )
                        .child(
                            button(
                                &t,
                                "issue-web",
                                ButtonKind::Ghost,
                                ButtonSize::Small,
                                "Open in browser",
                            )
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                        ),
                );
                if !issue.body.trim().is_empty() {
                    col = col.child(md(0, cx));
                }
                for (i, c) in issue.comments.iter().enumerate() {
                    col = col.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(space::S6))
                            .pt(px(metrics::GAP))
                            .border_t_1()
                            .border_color(t.hairline)
                            .child(
                                div()
                                    .text_size(px(fonts::CAPTION))
                                    .text_color(t.text_faint)
                                    .child(format!(
                                        "{}{}",
                                        c.author,
                                        c.created
                                            .map(|c| format!(", {}", ago(c, now)))
                                            .unwrap_or_default()
                                    )),
                            )
                            .child(md(i + 1, cx)),
                    );
                }
                col.into_any_element()
            }
            (None, Fetch::Failed(e)) => div()
                .text_color(t.text_muted)
                .child(format!("#{}: {e}", self.number))
                .into_any_element(),
            (None, _) => div()
                .text_color(t.text_muted)
                .child(format!("Loading #{}…", self.number))
                .into_any_element(),
        };
        self.scroll
            .render(
                "issue",
                window,
                div()
                    .flex()
                    .justify_center()
                    .px(px(metrics::GAP * 3.))
                    .py(px(metrics::GAP * 2.5))
                    .child(div().w_full().max_w(px(MAX_WIDTH)).child(content)),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .bg(t.editor)
            .font_family(t.style.font_ui)
            .text_color(t.text)
    }
}
