//! A subagent's transcript, or a background command's output, as a tab of
//! its own: dragged out of the agent graph (or the commands modal) by the
//! page's crumb. It draws the same page the modal does, read-only, live
//! while the agent tab's session runs; it closes with that tab, and a
//! restored layout drops it (Stele: project/yaat/architecture/agent-task-graph).

use std::rc::Rc;

use gpui::{AnyElement, App, AppContext as _, Context, Entity, SharedString, Subscription, WeakEntity, Window, div, prelude::*};
use yaat_ui::modal::Crumb;

use super::{AgentView, commands::live_views, truncate};
use crate::shell::{
    layout::TabKind,
    registry::{Registry, TabKindDef},
    tab::{Item, Tab},
    workspace::DraggedTab,
};

/// A task of an agent tab (subagent or background command) as a tab. Its
/// detail is the session's key and the task's id, a space between them.
pub const AGENT_TASK: &str = "agent_task";
/// The longest title a task's tab takes from its description.
const TITLE_CHARS: usize = 32;

pub(super) fn register(r: &mut Registry) {
    r.tab_kind(TabKindDef {
        id: AGENT_TASK,
        panel: false,
        shows_file: false,
        // Named when it drops, after its task.
        title: Rc::new(|_, _, set| set.cloned().unwrap_or_else(|| "Subagent".into())),
        build: Rc::new(|w, tab, kind, cx| {
            // Only a live session has its tasks: a history replay carries
            // neither their events nor their messages. Unfound, it goes.
            let (agent, task) = find(kind, cx)?;
            // It closes with its agent tab.
            let gone = cx.observe_release(&agent, move |this, _, cx| this.close_tab(tab, cx));
            w.keep_subscription(tab, gone);
            let view = cx.new(|cx| TaskTab::new(&agent, task, cx));
            Some(Item::new(&view, cx))
        }),
    });
}

/// The open agent view and the task id a tab of `kind` shows.
fn find(kind: &TabKind, cx: &mut App) -> Option<(Entity<AgentView>, String)> {
    let (session, task) = kind.detail.as_deref()?.split_once(' ')?;
    let agent = live_views(cx).into_iter().find(|v| {
        let v = v.read(cx);
        v.session_id().as_deref() == Some(session) && v.tasks.iter().any(|t| t.info.task_id == task)
    })?;
    Some((agent, task.to_string()))
}

pub struct TaskTab {
    agent: WeakEntity<AgentView>,
    task: String,
    _live: Subscription,
}

impl TaskTab {
    fn new(agent: &Entity<AgentView>, task: String, cx: &mut Context<Self>) -> Self {
        // Redrawn whenever its agent's view changes.
        let live = cx.observe(agent, |_, _, cx| cx.notify());
        Self { agent: agent.downgrade(), task, _live: live }
    }
}

impl Tab for TaskTab {}

impl Render for TaskTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let task = self.task.clone();
        let page = self.agent.upgrade().and_then(|a| a.update(cx, |a, cx| a.task_page(&task, cx)));
        div().size_full().children(page)
    }
}

impl AgentView {
    /// Task `ti`'s page, as the modal draws it: a subagent's transcript, a
    /// command's output.
    fn task_page(&self, task: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ti = self.tasks.iter().position(|t| t.info.task_id == task)?;
        Some(match self.tasks[ti].is_command() {
            true => self.render_command_output(ti),
            false => self.render_node_transcript(ti + 1, cx),
        })
    }

    /// The crumb naming task `ti`'s page in the modal (`text`): it drags the
    /// page out as a tab, and the modal makes way for where it drops.
    pub(super) fn task_crumb(&self, text: SharedString, ti: usize, cx: &mut Context<Self>) -> Crumb {
        let (Some(session), Some(task)) = (self.session_id(), self.tasks.get(ti)) else { return Crumb::new(text) };
        let kind = TabKind::of(AGENT_TASK).with_detail(format!("{session} {}", task.info.task_id));
        let dragged = DraggedTab::open(kind, truncate(&task.info.description, TITLE_CHARS).into());
        let this = cx.entity().downgrade();
        Crumb::new(text).draggable(move |d| {
            d.on_drag(dragged, move |dragged, _, window, cx| {
                this.update(cx, |v, cx| v.close_modal(window, cx)).ok();
                dragged.chip(cx)
            })
        })
    }
}
