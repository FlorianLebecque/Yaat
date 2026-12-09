//! The agent tab's model picker: every backend's models in one menu (the
//! shared `MenuStack`), grouped by backend. A model of the tab's backend
//! switches the running session; one of another backend ends it, and the
//! next prompt starts that backend.

use std::{cell::RefCell, rc::Rc};

use gpui::{App, AppContext as _, Context, Entity, Pixels, Point, Subscription};
use yaat_agent::{ModelChoice, acp, claude};
use yaat_ui::menu::{At, MenuEvent, MenuRow, MenuStack};

use super::{AgentSettings, AgentView, Backend, EntryKind};
use crate::shell::registry;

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

const BACKENDS: [Backend; 2] = [Backend::Claude, Backend::OpenCode];

/// What each row picks, by row index across the groups.
type Picks = Vec<Option<(Backend, ModelChoice)>>;

/// The tab's model as the picker marks it. Kept apart from the tab: menu
/// keys arrive while the workspace is being updated.
#[derive(Clone, Default)]
pub(super) struct Current {
    backend: Backend,
    /// The session's name for its model, and the model chosen to start with.
    names: Vec<String>,
}

impl Current {
    fn is(&self, backend: Backend, m: &ModelChoice) -> bool {
        backend == self.backend && self.names.iter().any(|x| *x == m.id || m.resolved.as_deref() == Some(x))
    }
}

/// Whether the picker lists `m`: the models `agent.models` names, or by
/// default Claude's aliases (`opus`, …, which Claude Code points at its
/// latest models; its pinned versions are left out) and every OpenCode
/// model. The model in use always shows.
fn listed(named: &[String], backend: Backend, m: &ModelChoice, current: &Current) -> bool {
    current.is(backend, m)
        || match named {
            [] => backend != Backend::Claude || !m.id.starts_with("claude-"),
            named => named.iter().any(|n| *n == m.id || m.resolved.as_ref() == Some(n)),
        }
}

/// The picker's rows, one group per backend under its name, and what each
/// row picks (`None` for a heading or a note).
fn rows(current: &Current, cx: &App) -> (Vec<Vec<MenuRow>>, Picks) {
    let lists = cx.try_global::<ModelLists>();
    let named = registry::settings::<AgentSettings>(cx, None).models;
    let (mut groups, mut picks) = (Vec::new(), Vec::new());
    for backend in BACKENDS {
        let mut group = vec![MenuRow::note(backend.name())];
        picks.push(None);
        match lists.and_then(|l| l.of(backend)) {
            None => {
                group.push(MenuRow::note("Loading…"));
                picks.push(None);
            }
            Some(Err(e)) => {
                group.push(MenuRow::note(format!("Unavailable: {}", e.lines().next().unwrap_or(""))));
                picks.push(None);
            }
            Some(Ok(models)) => {
                for m in models.iter().filter(|m| listed(&named, backend, m, current)) {
                    group.push(MenuRow::new(m.name.clone()).keys(current.is(backend, m).then_some("✓")));
                    picks.push(Some((backend, m.clone())));
                }
            }
        }
        groups.push(group);
    }
    (groups, picks)
}

/// The picker's menu and what its rows read.
pub(super) struct ModelPicker {
    pub(super) menu: Entity<MenuStack>,
    current: Rc<RefCell<Current>>,
    _events: Subscription,
}

impl ModelPicker {
    pub(super) fn new(cx: &mut Context<AgentView>) -> Self {
        let current = Rc::new(RefCell::new(Current::default()));
        let shown = current.clone();
        let menu = cx.new(|cx| MenuStack::new(move |_, cx| rows(&shown.borrow(), cx).0, cx));
        let events = cx.subscribe(&menu, |this: &mut AgentView, _, event, cx| {
            if let MenuEvent::Chosen { row, .. } = event {
                let current = this.picker.current.borrow().clone();
                if let Some((backend, model)) = rows(&current, cx).1.get(*row).cloned().flatten() {
                    this.choose_model(backend, model, cx);
                }
            }
        });
        Self { menu, current, _events: events }
    }
}

impl AgentView {
    pub(super) fn open_model_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        load(cx);
        self.sync_picker();
        self.picker.menu.update(cx, |m, cx| {
            if m.is_open() {
                m.close(cx);
            } else {
                m.open("models", At::Point(at), cx);
            }
        });
    }

    /// Tells the picker which model the tab is on.
    pub(super) fn sync_picker(&self) {
        let names = [self.model.as_ref().map(|m| m.to_string()), self.start_model.clone()].into_iter().flatten().collect();
        *self.picker.current.borrow_mut() = Current { backend: self.backend, names };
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
        self.sync_picker();
        cx.notify();
    }

    /// The effort levels of the model in use, once the lists are in.
    pub(super) fn sync_efforts(&mut self, cx: &mut Context<Self>) {
        self.sync_picker();
        let current = self.picker.current.borrow().clone();
        let Some(Ok(models)) = cx.try_global::<ModelLists>().and_then(|l| l.of(self.backend)) else { return };
        if let Some(m) = models.iter().find(|m| current.is(self.backend, m)) {
            self.efforts = m.efforts.clone();
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> ModelChoice {
        ModelChoice { id: id.into(), ..Default::default() }
    }

    #[test]
    fn claude_lists_its_aliases_unless_models_are_named() {
        let none = Current::default();
        assert!(listed(&[], Backend::Claude, &model("opus"), &none));
        assert!(!listed(&[], Backend::Claude, &model("claude-opus-4-8"), &none));
        assert!(listed(&[], Backend::OpenCode, &model("opencode/big-pickle"), &none));
        let named = ["claude-opus-4-8".to_string()];
        assert!(listed(&named, Backend::Claude, &model("claude-opus-4-8"), &none));
        assert!(!listed(&named, Backend::Claude, &model("opus"), &none));
        assert!(!listed(&named, Backend::OpenCode, &model("opencode/big-pickle"), &none));
        // The model in use shows, named or not.
        let on = Current { backend: Backend::OpenCode, names: vec!["opencode/big-pickle".into()] };
        assert!(listed(&named, Backend::OpenCode, &model("opencode/big-pickle"), &on));
    }
}
