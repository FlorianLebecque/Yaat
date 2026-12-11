//! The agent graph modal (the main agent and its subagents, drilling into
//! their transcripts), the background commands modal, and the tasks strip.

use std::rc::Rc;

use gpui::{AnyElement, Context, ElementId, SharedString, Window, div, prelude::*, px};
use yaat_agent::tasks::{self, Task, TaskStatus};
use yaat_ui::{
    components::{ButtonKind, ButtonSize, Clickable, Surfaces, button},
    motion,
    theme::{fonts, metrics, space},
};

use super::{AgentView, EntryKind, truncate};
use crate::agent::graph::{self, Crumb};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Modal {
    /// The main agent and its subagents.
    Graph,
    /// Background commands.
    Commands,
}

/// The agent graph's shape (each node's parent), the item of each node, and
/// its layout, or why there is none.
pub(super) type GraphLayout = (Vec<Option<usize>>, Vec<usize>, Result<graph::Layout, SharedString>);

/// The graph's item for the main agent; subagent task `i` is item `i + 1`.
const MAIN_ITEM: usize = 0;
/// The graph's item for the subagents done in earlier turns, stacked.
const STACK_ITEM: usize = usize::MAX;
/// The titles a stack's card names.
const STACK_TITLES: usize = 3;

impl AgentView {
    pub(super) fn open_modal(&mut self, modal: Modal, picked: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        // A subagent's card in a transcript the graph shows drills further.
        if let (Some(Modal::Graph), false, Modal::Graph, Some(drill), Some(node)) =
            (self.modal, self.modal_closing, modal, &self.drill, picked)
        {
            drill.open(node);
            cx.notify();
            return;
        }
        // A stacked subagent opens through the stack's page.
        let stacked =
            |item: usize| item.checked_sub(1).is_some_and(|ti| tasks::stacked(&self.tasks, self.turn).contains(&ti));
        let path = match picked {
            Some(item) if modal == Modal::Graph && stacked(item) => vec![STACK_ITEM, item],
            picked => picked.into_iter().collect(),
        };
        self.drill = Some(graph::Drill::new(modal == Modal::Graph, &path, cx.entity_id()));
        self.modal = Some(modal);
        self.modal_closing = false;
        // Escape closes the modal, not the turn: take focus from the prompt.
        window.focus(&self.modal_focus, cx);
        cx.notify();
    }

    /// Each subagent's task index, in start order.
    fn agent_tasks(&self) -> Vec<usize> {
        (0..self.tasks.len()).filter(|&i| !self.tasks[i].is_command()).collect()
    }

    /// The graph item of subagent task `task`.
    pub(super) fn node_of(&self, task: usize) -> Option<usize> {
        self.tasks.get(task).filter(|t| !t.is_command()).map(|_| task + 1)
    }

    /// The task a tool-call entry started, when it is a subagent.
    pub(super) fn subagent_at(&self, ix: usize) -> Option<usize> {
        self.tasks.iter().position(|t| {
            t.info.task_type == "local_agent" && t.started_by().and_then(|id| self.tools.get(id)) == Some(&ix)
        })
    }

    /// Shown in the main transcript: the main thread, and every request that
    /// waits for the user, whoever asked (a hidden one would block its subagent).
    pub(super) fn in_main(&self, ix: usize) -> bool {
        let e = &self.entries[ix];
        e.parent.is_none() || matches!(e.kind, EntryKind::Permission { .. } | EntryKind::Questions { .. })
    }

    /// Plays the modal out, then drops it (unless it was reopened meanwhile).
    pub(super) fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_none() || self.modal_closing {
            return;
        }
        self.modal_closing = true;
        window.focus(&self.prompt.read(cx).focus_handle(), cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::CLOSE).await;
            this.update(cx, |this, cx| {
                if this.modal_closing {
                    this.modal_closing = false;
                    this.modal = None;
                    this.drill = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// A page of a modal, what a card drills into: scrolling.
    fn page(&self, id: ElementId, body: Vec<AnyElement>) -> AnyElement {
        let t = self.theme;
        div()
            .id(id)
            .size_full()
            .overflow_y_scroll()
            .p(px(metrics::GAP * 1.5))
            .flex()
            .flex_col()
            .gap(px(space::S10))
            .when(body.is_empty(), |d| d.child(div().text_color(t.text_faint).child("Nothing yet.")))
            .children(body)
            .into_any_element()
    }

    /// What a graph node did, the page it drills into: the main agent's or a
    /// subagent's transcript.
    pub(super) fn render_node_transcript(&self, node: usize, cx: &mut Context<Self>) -> AnyElement {
        let task = node.checked_sub(1).and_then(|ti| self.tasks.get(ti));
        // A subagent's messages, before and after any resume; the main agent's.
        let shown = (0..self.entries.len())
            .filter(|&ix| match (task, &self.entries[ix].parent) {
                (Some(t), Some(p)) => t.owns(p),
                (None, p) => p.is_none(),
                (Some(_), None) => false,
            })
            .collect();
        let body = self.render_transcript(shown, false, cx);
        self.page(ElementId::NamedInteger("graph-transcript".into(), node as u64), body)
    }

    /// The subagents done in earlier turns, the page the stack's card drills
    /// into: their cards, newest first, each drilling into its transcript.
    fn render_stack(&self, drill: &graph::Drill) -> AnyElement {
        let cards: Vec<AnyElement> = tasks::stacked(&self.tasks, self.turn)
            .into_iter()
            .map(|ti| graph::Node { item: ti + 1, ..self.task_node(&self.tasks[ti]) })
            .map(|node| graph::page_card(&node, drill, self.theme))
            .collect();
        let grid = (!cards.is_empty()).then(|| div().flex().flex_wrap().gap(px(space::S16)).children(cards).into_any_element());
        self.page(ElementId::Name("graph-stack".into()), grid.into_iter().collect())
    }

    /// A background command's output, the page its row drills into.
    pub(super) fn render_command_output(&self, ti: usize) -> AnyElement {
        let t = self.theme;
        let text = match self.tasks.get(ti) {
            Some(Task { output: Some(text), .. }) => text.clone(),
            Some(task) if task.status == TaskStatus::Running => "The output shows when the command ends.".into(),
            _ => "No output.".into(),
        };
        let body = div().font_family(t.style.font_code).text_size(px(fonts::CAPTION)).text_color(t.text_muted).child(text);
        self.page(ElementId::NamedInteger("command-output".into(), ti as u64), vec![body.into_any_element()])
    }

    /// The main agent (node 0), the subagents done in earlier turns as one
    /// stack, then every other subagent in start order. A subagent's parent is
    /// the subagent whose transcript holds the tool call that started it, else the main agent.
    fn graph_nodes(&self) -> Vec<graph::Node> {
        use graph::{Node, NodeState};
        let title = self.entries.iter().find_map(|e| match &e.kind {
            EntryKind::User(text, ..) => Some(SharedString::from(truncate(text, 60))),
            _ => None,
        });
        let mut nodes = vec![Node {
            title: title.unwrap_or_else(|| "Main agent".into()),
            kind: format!("{} · {}", self.backend.name(), self.model.as_deref().unwrap_or("agent")).into(),
            detail: Some(if self.busy { "Working" } else { "Idle" }.into()),
            stats: (self.cost_usd > 0.).then(|| format!("${:.2}", self.cost_usd).into()),
            state: if self.busy { NodeState::Running } else { NodeState::Idle },
            parent: None,
            item: MAIN_ITEM,
            alert: None,
            stack: false,
            from: None,
        }];
        let stacked = tasks::stacked(&self.tasks, self.turn);
        if !stacked.is_empty() {
            nodes.push(self.stack_node(&stacked));
        }
        let first = nodes.len();
        let agents: Vec<usize> = self.agent_tasks().into_iter().filter(|ti| !stacked.contains(ti)).collect();
        for &ti in &agents {
            let task = &self.tasks[ti];
            let parent = task
                .started_by()
                .and_then(|id| self.tools.get(id))
                .and_then(|&ix| self.entries[ix].parent.as_ref())
                .and_then(|p| agents.iter().position(|&a| self.tasks[a].owns(p)))
                .map_or(0, |n| first + n);
            // Resumed: back out of the stack it may have been in.
            let from = (task.runs > 1).then_some(STACK_ITEM);
            nodes.push(Node { parent: Some(parent), item: ti + 1, from, ..self.task_node(task) });
        }
        nodes
    }

    /// The card the subagents done in earlier turns (`stacked`, newest
    /// first) stack into: how many, the latest titles, and how many failed.
    fn stack_node(&self, stacked: &[usize]) -> graph::Node {
        use graph::NodeState;
        let failed = tasks::failed(&self.tasks, stacked);
        let titles: Vec<&str> = stacked.iter().take(STACK_TITLES).map(|&ti| self.tasks[ti].info.description.as_str()).collect();
        graph::Node {
            title: format!("{} done", stacked.len()).into(),
            kind: "Earlier turns".into(),
            detail: Some(titles.join(" · ").into()),
            stats: None,
            state: if failed > 0 { NodeState::Failed } else { NodeState::Done },
            parent: Some(0),
            item: STACK_ITEM,
            alert: (failed > 0).then(|| format!("{failed} failed").into()),
            stack: true,
            from: None,
        }
    }

    /// A task as a node, without its parent or item.
    pub(super) fn task_node(&self, task: &Task) -> graph::Node {
        use graph::NodeState;
        let kind = match (task.info.task_type.as_str(), &task.info.subagent_type) {
            ("local_agent", Some(s)) => format!("Subagent · {s}"),
            ("local_agent", None) => "Subagent".into(),
            ("local_bash", _) => "Background command".into(),
            (other, _) => other.to_string(),
        };
        let (state, detail) = match task.status {
            TaskStatus::Running => (NodeState::Running, task.activity.clone()),
            TaskStatus::Completed => (NodeState::Done, task.summary.clone().or(Some("Done".into()))),
            TaskStatus::Stopped => (NodeState::Done, Some("Stopped".into())),
            TaskStatus::Failed => (NodeState::Failed, task.summary.clone().or(Some("Failed".into()))),
        };
        let stats = match (task.tool_uses, task.tokens) {
            (Some(u), Some(n)) => Some(format!("{u} tools · {:.1}k", n as f64 / 1000.)),
            (None, Some(n)) => Some(format!("{:.1}k tok", n as f64 / 1000.)),
            (Some(u), None) => Some(format!("{u} tools")),
            (None, None) => None,
        };
        graph::Node {
            title: task.info.description.clone().into(),
            kind: kind.into(),
            detail: detail.map(Into::into),
            stats: stats.map(Into::into),
            state,
            parent: None,
            item: MAIN_ITEM,
            alert: None,
            stack: false,
            from: None,
        }
    }

    /// Lays the graph of shape `parents` out in the background, unless it
    /// is laid out already or being laid out: `dot` runs once per shape,
    /// whichever `items` fill its places.
    fn lay_out_graph(&mut self, parents: Vec<Option<usize>>, items: Vec<usize>, cx: &mut Context<Self>) {
        if let Some((p, i, _)) = &mut self.graph_layout
            && *p == parents
        {
            *i = items;
            return;
        }
        if let Some((p, i)) = &mut self.graph_pending
            && *p == parents
        {
            *i = items;
            return;
        }
        self.graph_pending = Some((parents.clone(), items));
        let task = cx.background_executor().spawn({
            let parents = parents.clone();
            async move { graph::layout(&parents) }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| SharedString::from(format!("The agent graph could not be laid out: {e}")));
            this.update(cx, |this, cx| {
                if this.graph_pending.as_ref().is_some_and(|(p, _)| *p == parents)
                    && let Some((parents, items)) = this.graph_pending.take()
                {
                    this.graph_layout = Some((parents, items, result));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// The background commands, newest last: state, Stop while running; a
    /// click drills into its output.
    fn render_commands(&self, drill: &graph::Drill, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let rows = (0..self.tasks.len()).filter(|&i| self.tasks[i].is_command()).map(|ti| {
            let task = &self.tasks[ti];
            let running = task.status == TaskStatus::Running;
            let state = match task.status {
                TaskStatus::Running => "Running",
                TaskStatus::Completed => "Done",
                TaskStatus::Stopped => "Stopped",
                TaskStatus::Failed => "Failed",
            };
            let open = drill.clone();
            let id = task.info.task_id.clone();
            div()
                .id(ElementId::NamedInteger("command-row".into(), ti as u64))
                .relative()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .px(px(space::S10))
                .py(px(space::S8))
                .card(&t)
                .clickable(&t)
                .on_click(cx.listener(move |_, _, _, cx| {
                    open.open(ti);
                    cx.notify();
                }))
                .child(drill.card(ti))
                .child(graph::status_dot(self.task_node(task).state.color(t), running, ti as u64))
                .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(task.info.description.clone()))
                .child(div().flex_none().text_color(t.text_faint).child(state))
                .when(running, |d| {
                    d.child(
                        button(&t, ElementId::NamedInteger("stop-command".into(), ti as u64), ButtonKind::Ghost, ButtonSize::Small, "Stop")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.stop_task(id.clone(), cx);
                            })),
                    )
                })
        });
        div()
            .id("commands")
            .size_full()
            .overflow_y_scroll()
            .p(px(metrics::GAP * 1.5))
            .flex()
            .flex_col()
            .gap(px(space::S4))
            .text_size(px(fonts::CAPTION))
            .children(rows)
            .into_any_element()
    }

    /// The open modal: the agent graph or the commands.
    pub(super) fn render_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use graph::{Root, View};
        let which = self.modal?;
        let drill = self.drill.clone()?;
        let t = self.theme;
        let this = cx.entity().downgrade();
        let close: graph::OnClose = Rc::new(move |window, cx| {
            let _ = this.update(cx, |v, cx| v.close_modal(window, cx));
        });
        let (closing, focus) = (self.modal_closing, self.modal_focus.clone());
        match which {
            Modal::Graph => {
                let nodes = self.graph_nodes();
                self.lay_out_graph(nodes.iter().map(|n| n.parent).collect(), nodes.iter().map(|n| n.item).collect(), cx);
                let (layout, note) = match &self.graph_layout {
                    Some((_, items, Ok(l))) => (Some((l, items.as_slice())), None),
                    Some((_, _, Err(e))) => (None, Some(e.as_ref())),
                    None => (None, None),
                };
                let (view, leaving) = drill.step(layout.map(|l| (nodes.as_slice(), l)), window);
                let pages = [Some(view), leaving]
                    .into_iter()
                    .flatten()
                    .filter_map(|v| match v {
                        View::Item(STACK_ITEM) => Some((STACK_ITEM, self.render_stack(&drill))),
                        View::Item(node) => Some((node, self.render_node_transcript(node, cx))),
                        View::Root => None,
                    })
                    .collect();
                // A stacked subagent is not in the graph. A subagent's
                // transcript drags out by its crumb as a tab.
                let crumb = match view {
                    View::Item(STACK_ITEM) => nodes.iter().find(|n| n.item == STACK_ITEM).map(|n| Crumb::new(n.title.clone())),
                    View::Item(MAIN_ITEM) => nodes.first().map(|n| Crumb::new(n.title.clone())),
                    View::Item(item) => {
                        let ti = item - 1;
                        let title = nodes.iter().find(|n| n.item == item).map(|n| n.title.clone());
                        title
                            .or_else(|| self.tasks.get(ti).map(|t| t.info.description.clone().into()))
                            .map(|title| self.task_crumb(title, ti, cx))
                    }
                    View::Root => None,
                };
                let root = Root::Graph { nodes: &nodes, layout, note };
                Some(graph::modal("agent-graph", "Agents", crumb, &drill, root, pages, closing, &focus, t, close, window))
            }
            Modal::Commands => {
                let (view, leaving) = drill.step(None, window);
                let pages = [Some(view), leaving]
                    .into_iter()
                    .flatten()
                    .filter_map(|v| match v {
                        View::Item(ti) => Some((ti, self.render_command_output(ti))),
                        View::Root => None,
                    })
                    .collect();
                let crumb = match view {
                    View::Item(ti) => {
                        self.tasks.get(ti).map(|task| task.info.description.clone().into()).map(|title| self.task_crumb(title, ti, cx))
                    }
                    View::Root => None,
                };
                let root = Root::Page(self.render_commands(&drill, cx));
                Some(graph::modal("commands-modal", "Commands", crumb, &drill, root, pages, closing, &focus, t, close, window))
            }
        }
    }

    fn stop_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            let _ = s.stop_task(&task_id);
        }
        cx.notify();
    }

    pub(super) fn render_tasks(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.theme;
        if self.background.is_empty() {
            return None;
        }
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(space::S4))
                .mx(px(metrics::GAP))
                .text_size(px(fonts::CAPTION))
                .children(self.background.iter().enumerate().map(|(i, task)| {
                    let id = task.task_id.clone();
                    let kind = if task.task_type == "local_agent" { "Subagent" } else { "Background" };
                    // Progress, from its task events: what it does now, and its tokens.
                    let known = self.tasks.iter().find(|t| t.info.task_id == task.task_id);
                    let activity = known.and_then(|t| t.activity.clone());
                    let tokens = known.and_then(|t| t.tokens).map(|n| format!("{:.1}k tok", n as f64 / 1000.));
                    div()
                        .flex()
                        .items_center()
                        .gap(px(space::S6))
                        .px(px(space::S8))
                        .py(px(space::S4))
                        .rounded(px(t.style.row_radius))
                        .bg(t.card)
                        .child(div().size(px(metrics::DOT)).rounded_full().bg(t.accent))
                        .child(div().text_color(t.text_muted).child(kind))
                        .child(div().flex_1().min_w_0().truncate().text_color(t.text_faint).child(match activity {
                            Some(a) => format!("{} · {a}", task.description),
                            None => task.description.clone(),
                        }))
                        .children(tokens.map(|s| div().text_color(t.text_faint).child(s)))
                        .child(
                            button(&t, ElementId::NamedInteger("stop-task".into(), i as u64), ButtonKind::Ghost, ButtonSize::Small, "Stop")
                                .on_click(cx.listener(move |this, _, _, cx| this.stop_task(id.clone(), cx))),
                        )
                })),
        )
    }
}
