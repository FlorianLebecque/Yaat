//! The Projects panel (Gitea #9): the projects opened lately, then the git
//! repos under the `projects.roots` folders, filtered as the user types.
//! Choosing one opens it in this window, in place of the current project
//! (`yaat_core::projects` keeps the list).

use std::path::{Path, PathBuf};

use std::time::Instant;

use gpui::{Context, Entity, EventEmitter, KeyDownEvent, ScrollEvent, Subscription, Window, div, prelude::*, px};
use serde::{Deserialize, Serialize};
use yaat_core::projects::{self, Candidate};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    theme::{fonts, metrics, space},
};

use crate::{
    editor::{Editor, EditorEvent},
    registry::{self, Module, Registry},
};

/// Rows Page Up and Page Down move by.
const PAGE: isize = 10;

/// `"projects"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectsSettings {
    /// Folders searched for git repos, `~` for the home folder.
    pub roots: Vec<String>,
}

impl Default for ProjectsSettings {
    fn default() -> Self {
        Self { roots: vec!["~/Repos".into()] }
    }
}

impl yaat_core::settings::Settings for ProjectsSettings {
    const NAMESPACE: &'static str = "projects";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[Field {
            key: "roots",
            title: "Project folders",
            help: "Folders searched for git repos to switch to, a few levels down.",
            kind: Kind::List,
        }]
    };
}

pub struct ProjectsModule;

impl Module for ProjectsModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<ProjectsSettings>();
        r.command("workspace.switch_project", "Switch Project…", |w, _, cx| w.show_projects(cx))
            .key("ctrl-alt-p");
        r.menu_command("app.file", "workspace.switch_project").group("0_project");
    }
}

/// Where the recent projects are kept, next to the saved layouts.
fn recent_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("yaat/recent-projects"))
}

/// Puts `root` first among the recent projects.
pub fn remember(root: &Path) {
    let Some(file) = recent_path() else { return };
    let mut recent = projects::load_recent(&file);
    projects::touch(&mut recent, root);
    if let Err(e) = projects::save_recent(&file, &recent) {
        eprintln!("yaat: cannot save the recent projects: {e}");
    }
}

pub enum ProjectsEvent {
    Open(PathBuf),
    /// Escape in an empty filter: focus goes back to the workspace.
    Dismiss,
}

pub struct ProjectsView {
    field: Entity<Editor>,
    /// The filter last applied, so redraws of the field keep the cursor.
    query: String,
    /// Every project listed, and the ones the filter keeps, best first.
    candidates: Vec<Candidate>,
    shown: Vec<usize>,
    /// The row Enter opens, within `shown`.
    cursor: usize,
    scroll: ScrollArea,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProjectsEvent> for ProjectsView {}

impl ProjectsView {
    /// Lists the recent projects at once, and the repos under the base
    /// folders once found. `current` is left out.
    pub fn new(current: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Editor::new_field(theme, cx));
        let subscriptions = vec![
            cx.observe(&field, |this, _, cx| this.refilter(cx)),
            cx.subscribe(&field, |this, field, event, cx| match event {
                EditorEvent::Submit => this.open(this.cursor, cx),
                EditorEvent::Cancel if field.read(cx).text(cx).is_empty() => cx.emit(ProjectsEvent::Dismiss),
                EditorEvent::Cancel => field.update(cx, |f, cx| f.clear(cx)),
                _ => {}
            }),
        ];
        let recent: Vec<PathBuf> =
            recent_path().map(|f| projects::load_recent(&f)).unwrap_or_default().into_iter().filter(|p| *p != current).collect();
        let roots: Vec<PathBuf> =
            registry::settings::<ProjectsSettings>(cx, None).roots.iter().map(|r| projects::expand_home(r)).collect();
        // Scanning walks folders: off the UI thread.
        let scan = cx.background_executor().spawn(async move {
            roots.iter().flat_map(|r| projects::scan(r, projects::SCAN_DEPTH)).collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let scanned: Vec<PathBuf> = scan.await;
            this.update(cx, |this, cx| {
                let recent: Vec<PathBuf> = this.candidates.iter().filter(|c| c.recent).map(|c| c.path.clone()).collect();
                let scanned: Vec<PathBuf> = scanned.into_iter().filter(|p| *p != current).collect();
                this.candidates = projects::candidates(&recent, &scanned);
                let query = this.field.read(cx).text(cx);
                this.filter(query, cx);
            })
            .ok();
        })
        .detach();
        let candidates = projects::candidates(&recent, &[]);
        Self {
            field,
            query: String::new(),
            shown: (0..candidates.len()).collect(),
            candidates,
            cursor: 0,
            scroll: ScrollArea::new(theme.style.row_h),
            _subscriptions: subscriptions,
        }
    }

    /// The filter field, which the panel focuses when shown by its key.
    pub fn focus_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        self.field.read(cx).focus_handle()
    }

    /// Filters again when the field's text changed.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text(cx);
        if query != self.query {
            self.filter(query, cx);
        }
    }

    fn filter(&mut self, query: String, cx: &mut Context<Self>) {
        self.shown = projects::filter(&self.candidates, &query);
        self.query = query;
        self.cursor = 0;
        self.scroll.scroll.reset();
        cx.notify();
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() - 1;
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
        // Keep the cursor's row in view.
        let row_h = cx.global::<Theme>().style.row_h;
        let height = self.scroll.view_height();
        self.scroll.scroll.reveal(self.cursor as f32 * row_h, height, 0., Instant::now());
        cx.notify();
    }

    fn open(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.shown.get(row).and_then(|&i| self.candidates.get(i)) {
            cx.emit(ProjectsEvent::Open(c.path.clone()));
        }
    }
}

impl Render for ProjectsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx.reduce_motion());
        let home = std::env::var("HOME").unwrap_or_default();
        let rows: Vec<_> = self
            .shown
            .iter()
            .enumerate()
            .map(|(row, &i)| {
                let c = &self.candidates[i];
                let path = c.path.display().to_string();
                let path = match path.strip_prefix(&home) {
                    Some(rest) if !home.is_empty() => format!("~{rest}"),
                    _ => path,
                };
                div()
                    .id(("project", row))
                    .h(px(t.style.row_h))
                    .mx(px(t.style.row_inset))
                    .px(px(metrics::GAP - t.style.row_inset))
                    .rounded(px(t.style.row_radius))
                    .flex()
                    .items_baseline()
                    .gap(px(space::S8))
                    .cursor_pointer()
                    .when(row == self.cursor, |d| d.bg(t.accent_fill))
                    .hover(|d| d.bg(t.card_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(row, cx)))
                    .child(div().flex_none().text_color(t.text).child(c.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(fonts::CAPTION)).text_color(t.text_faint).child(path))
                    .when(c.recent, |d| {
                        d.child(div().flex_none().text_size(px(fonts::CAPTION)).text_color(t.text_muted).child("recent"))
                    })
            })
            .collect();
        let field = div()
            .flex_none()
            .relative()
            .mx(px(t.style.row_inset))
            .my(px(t.style.row_inset))
            .px(px(metrics::GAP - t.style.row_inset))
            .py(px(space::S6))
            .rounded(px(t.style.row_radius))
            .bg(t.card)
            .child(self.field.clone())
            .when(self.query.is_empty(), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(metrics::GAP - t.style.row_inset))
                        .top(px(space::S6))
                        .text_color(t.text_faint)
                        .child("Switch to a project…"),
                )
            });
        let list = self
            .scroll
            .render(
                "projects",
                window,
                div().pb(px(t.style.row_inset)).flex().flex_col().when(rows.is_empty(), |d| {
                    d.child(div().px(px(metrics::GAP)).text_color(t.text_faint).child("No project matches"))
                })
                .children(rows),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .flex_1()
            .min_h_0();
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            // Before the field's own keys: up and down move through the list.
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let by = match e.keystroke.key.as_str() {
                    "up" => -1,
                    "down" => 1,
                    "pageup" => -PAGE,
                    "pagedown" => PAGE,
                    _ => return,
                };
                this.move_cursor(by, cx);
                cx.stop_propagation();
            }))
            .child(field)
            .child(list)
    }
}
