//! The project switcher (Gitea #9): a modal listing the projects opened
//! lately, then the git repos under the `projects.roots` folders, filtered as
//! the user types. Choosing one opens it in this window, in place of the
//! current project (`yaat_core::projects` keeps the list).

use std::path::{Path, PathBuf};

use gpui::{
    Animation, AnimationExt, Context, Entity, EventEmitter, KeyDownEvent, Subscription, Window, div, prelude::*, px,
};
use serde::{Deserialize, Serialize};
use yaat_core::projects::{self, Candidate};
use yaat_ui::{
    Theme,
    components::{ShadowSize, shadows},
    motion,
    theme::{fonts, space},
};

use crate::{
    editor::{Editor, EditorEvent},
    registry::{self, Module, Registry},
};

/// The modal's width.
const WIDTH: f32 = 560.;
/// How far below the title bar it opens.
const TOP: f32 = 72.;
/// Rows shown at once; the list scrolls to keep the cursor in them.
const ROWS: usize = 12;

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
        r.command("workspace.switch_project", "Switch Project…", |w, window, cx| w.open_project_switcher(window, cx))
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

pub enum SwitcherEvent {
    Open(PathBuf),
    Dismiss,
}

pub struct ProjectSwitcher {
    field: Entity<Editor>,
    /// Every project listed, and the ones the filter keeps, best first.
    candidates: Vec<Candidate>,
    shown: Vec<usize>,
    /// The row Enter opens, within `shown`; the first row in view.
    cursor: usize,
    top: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SwitcherEvent> for ProjectSwitcher {}

impl ProjectSwitcher {
    /// Lists the recent projects at once, and the repos under the base
    /// folders once found. `current` is left out.
    pub fn new(current: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let theme = *cx.global::<Theme>();
        let field = cx.new(|cx| Editor::new_field(theme, cx));
        window.focus(&field.read(cx).focus_handle(), cx);
        let subscriptions = vec![
            cx.observe(&field, |this, _, cx| this.refilter(cx)),
            cx.subscribe(&field, |this, _, event, cx| match event {
                EditorEvent::Submit => this.open(this.cursor, cx),
                EditorEvent::Cancel => cx.emit(SwitcherEvent::Dismiss),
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
                this.refilter(cx);
            })
            .ok();
        })
        .detach();
        let mut this = Self {
            field,
            candidates: projects::candidates(&recent, &[]),
            shown: Vec::new(),
            cursor: 0,
            top: 0,
            _subscriptions: subscriptions,
        };
        this.shown = (0..this.candidates.len()).collect();
        this
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text(cx);
        self.shown = projects::filter(&self.candidates, &query);
        self.cursor = 0;
        self.top = 0;
        cx.notify();
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.shown.is_empty() {
            return;
        }
        let last = self.shown.len() - 1;
        self.cursor = self.cursor.saturating_add_signed(by).min(last);
        // Keep the cursor's row in view.
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + ROWS {
            self.top = self.cursor + 1 - ROWS;
        }
        cx.notify();
    }

    fn open(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(c) = self.shown.get(row).and_then(|&i| self.candidates.get(i)) {
            cx.emit(SwitcherEvent::Open(c.path.clone()));
        }
    }
}

impl Render for ProjectSwitcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        let home = std::env::var("HOME").unwrap_or_default();
        let rows = self.shown.iter().enumerate().skip(self.top).take(ROWS).map(|(row, &i)| {
            let c = &self.candidates[i];
            let path = c.path.display().to_string();
            let path = match path.strip_prefix(&home) {
                Some(rest) if !home.is_empty() => format!("~{rest}"),
                _ => path,
            };
            div()
                .id(("project", row))
                .flex()
                .items_baseline()
                .gap(px(space::S8))
                .px(px(space::S10))
                .h(px(t.style.row_h))
                .rounded(px(t.style.row_radius))
                .cursor_pointer()
                .when(row == self.cursor, |d| d.bg(t.accent_fill))
                .hover(|d| d.bg(t.card_hover))
                .on_click(cx.listener(move |this, _, _, cx| this.open(row, cx)))
                .child(div().flex_none().text_color(t.text).child(c.name.clone()))
                .child(div().min_w_0().truncate().text_size(px(fonts::CAPTION)).text_color(t.text_faint).child(path))
                .when(c.recent, |d| {
                    d.child(div().ml_auto().flex_none().text_size(px(fonts::CAPTION)).text_color(t.text_muted).child("recent"))
                })
        });
        let empty = self.shown.is_empty();
        div()
            .absolute()
            .top(px(TOP))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("project-switcher")
                    .w(px(WIDTH))
                    .p(px(space::S8))
                    .flex()
                    .flex_col()
                    .gap(px(space::S6))
                    .rounded(px(t.style.panel_radius))
                    .bg(t.glass_raised)
                    .border(px(t.style.border_width))
                    .border_color(t.hairline)
                    .shadow(shadows(&t, t.style.raised_shadow, ShadowSize::Raised))
                    .text_size(px(fonts::BODY))
                    // Before the field's own keys: up and down move through the list.
                    .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        let by = match e.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            "pageup" => -(ROWS as isize),
                            "pagedown" => ROWS as isize,
                            _ => return,
                        };
                        this.move_cursor(by, cx);
                        cx.stop_propagation();
                    }))
                    .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(SwitcherEvent::Dismiss)))
                    .child(
                        div()
                            .relative()
                            .px(px(space::S10))
                            .py(px(space::S6))
                            .rounded(px(t.style.row_radius))
                            .bg(t.card)
                            .child(self.field.clone())
                            .when(self.field.read(cx).text(cx).is_empty(), |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .left(px(space::S10))
                                        .top(px(space::S6))
                                        .text_color(t.text_faint)
                                        .child("Switch to a project…"),
                                )
                            }),
                    )
                    .children(rows)
                    .when(empty, |d| {
                        d.child(div().px(px(space::S10)).py(px(space::S6)).text_color(t.text_faint).child("No project matches"))
                    })
                    .with_animation(
                        "project-switcher-open",
                        Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()),
                        |d, p| d.opacity(p),
                    ),
            )
    }
}
