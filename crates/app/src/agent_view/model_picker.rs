//! The agent tab's model picker: every backend's models in one menu, grouped
//! by backend. A model of the tab's backend switches the running session; one
//! of another backend ends it, and the next prompt starts that backend.

use std::rc::Rc;

use gpui::{App, AppContext as _, Context, ElementId, Pixels, Point, SharedString};
use yaat_agent::{ModelChoice, acp, claude};
use yaat_ui::menu::{self, At, Menu, MenuRow, PanelBounds, RowBounds};

use super::{AgentView, Backend, EntryKind};

/// Each backend's models, loaded once per run (each takes about a second):
/// `None` while loading, `Err` when the backend could not be asked.
#[derive(Default)]
struct ModelLists {
    started: bool,
    claude: Option<Result<Vec<ModelChoice>, String>>,
    opencode: Option<Result<Vec<ModelChoice>, String>>,
}

impl gpui::Global for ModelLists {}

impl ModelLists {
    fn of(&self, backend: Backend) -> Option<&Result<Vec<ModelChoice>, String>> {
        match backend {
            Backend::Claude => self.claude.as_ref(),
            Backend::OpenCode => self.opencode.as_ref(),
        }
    }
}

/// Asks every backend for its models, once.
fn load(cx: &mut App) {
    if cx.default_global::<ModelLists>().started {
        return;
    }
    cx.global_mut::<ModelLists>().started = true;
    let claude = cx.background_spawn(async { claude::models("claude".as_ref()).map_err(|e| e.to_string()) });
    let opencode = cx.background_spawn(async { acp::opencode_models().map_err(|e| e.to_string()) });
    cx.spawn(async move |cx| {
        let (claude, opencode) = (claude.await, opencode.await);
        cx.update(|cx| {
            let lists = cx.global_mut::<ModelLists>();
            (lists.claude, lists.opencode) = (Some(claude), Some(opencode));
            for view in cx.default_global::<super::AgentViews>().0.clone() {
                view.update(cx, |v, cx| v.sync_efforts(cx)).ok();
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

/// The open picker.
pub(super) struct ModelMenu {
    at: Point<Pixels>,
    highlighted: Option<usize>,
    rows: RowBounds,
    panel: PanelBounds,
}

const BACKENDS: [Backend; 2] = [Backend::Claude, Backend::OpenCode];

/// What each menu row picks, by row index: `None` for a heading or a note.
type Picks = Vec<Option<(Backend, ModelChoice)>>;

impl AgentView {
    pub(super) fn open_model_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        load(cx);
        self.model_menu = match self.model_menu {
            Some(_) => None,
            None => Some(ModelMenu { at, highlighted: None, rows: Default::default(), panel: Default::default() }),
        };
        cx.notify();
    }

    /// The model in use, or chosen to start with: `model` is the session's
    /// name for it, which can be what an alias resolves to.
    fn is_current(&self, backend: Backend, m: &ModelChoice) -> bool {
        backend == self.backend
            && [self.model.as_deref(), self.start_model.as_deref()]
                .into_iter()
                .flatten()
                .any(|x| x == m.id || m.resolved.as_deref() == Some(x))
    }

    /// The menu's rows, one group per backend, each under its name; and what
    /// each row picks (`None` for a heading or a note).
    fn model_rows(&self, cx: &App) -> (Vec<Vec<MenuRow>>, Picks) {
        let lists = cx.try_global::<ModelLists>();
        let row = |title: SharedString, keys: Option<SharedString>, enabled| MenuRow { title, keys, enabled, submenu: false };
        let (mut groups, mut picks) = (Vec::new(), Vec::new());
        for backend in BACKENDS {
            let mut group = vec![row(backend.name().into(), None, false)];
            picks.push(None);
            match lists.and_then(|l| l.of(backend)) {
                None => {
                    group.push(row("Loading…".into(), None, false));
                    picks.push(None);
                }
                Some(Err(e)) => {
                    group.push(row(format!("Unavailable: {}", e.lines().next().unwrap_or("")).into(), None, false));
                    picks.push(None);
                }
                Some(Ok(models)) => {
                    for m in models {
                        let current = self.is_current(backend, m);
                        group.push(row(m.name.clone().into(), current.then(|| "✓".into()), true));
                        picks.push(Some((backend, m.clone())));
                    }
                }
            }
            groups.push(group);
        }
        (groups, picks)
    }

    pub(super) fn render_model_menu(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(open) = &self.model_menu else { return Vec::new() };
        let (groups, picks) = self.model_rows(cx);
        let picks = Rc::new(picks);
        let this = cx.entity().downgrade();
        let (hover, click, dismiss) = (this.clone(), this.clone(), this);
        let panel = Menu {
            id: ElementId::Name("model-menu".into()),
            groups,
            highlighted: open.highlighted,
            chosen: None,
            on_hover: Rc::new(move |row, _, _, cx| {
                hover
                    .update(cx, |this, cx| {
                        if let Some(m) = &mut this.model_menu
                            && m.highlighted != Some(row)
                        {
                            m.highlighted = Some(row);
                            cx.notify();
                        }
                    })
                    .ok();
            }),
            on_click: Rc::new(move |row, _, cx| {
                let pick = picks.get(row).cloned().flatten();
                click
                    .update(cx, |this, cx| {
                        this.model_menu = None;
                        if let Some((backend, model)) = pick {
                            this.choose_model(backend, model, cx);
                        }
                        cx.notify();
                    })
                    .ok();
            }),
            row_bounds: open.rows.clone(),
            panel_bounds: open.panel.clone(),
        }
        .render(&self.theme, At::Point(open.at), false);
        // ponytail: closes at once, without the menu bar's fade out; reuse its closing list if it jars.
        let backdrop = menu::backdrop(
            Pixels::ZERO,
            Rc::new(move |_, cx| {
                dismiss
                    .update(cx, |this, cx| {
                        this.model_menu = None;
                        cx.notify();
                    })
                    .ok();
            }),
        );
        vec![backdrop, panel]
    }

    fn choose_model(&mut self, backend: Backend, model: ModelChoice, cx: &mut Context<Self>) {
        if backend != self.backend {
            if let Some(s) = self.session.take() {
                s.kill();
                self.session_id = None;
                self.busy = false;
                self.streaming.clear();
                let notice = format!("Switched to {} · {}. The next prompt starts a new session.", backend.name(), model.name);
                self.push(None, EntryKind::Notice(notice.into()));
            }
            self.set_backend(backend, cx);
        }
        self.efforts = model.efforts.clone();
        match &self.session {
            // Shown once the session confirms with Model.
            Some(s) => {
                let _ = s.set_model(&model.id);
            }
            None => {
                self.start_model = Some(model.id.clone());
                self.model = Some(model.id.clone().into());
            }
        }
        // An effort the new model does not take is left to its default.
        if self.effort.as_ref().is_some_and(|e| !self.efforts.contains(e)) {
            self.effort = None;
        }
        cx.notify();
    }

    /// The effort levels of the model in use, once the lists are in.
    pub(super) fn sync_efforts(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(models)) = cx.try_global::<ModelLists>().and_then(|l| l.of(self.backend)) else { return };
        if let Some(m) = models.iter().find(|m| self.is_current(self.backend, m)) {
            self.efforts = m.efforts.clone();
            cx.notify();
        }
    }
}
