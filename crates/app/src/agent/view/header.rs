//! The agent tab's header: model, permission mode, thinking effort, the
//! agents and commands buttons, cache and context.

use gpui::{Context, div, prelude::*, px};
use yaat_agent::tasks::{Task, TaskStatus};
use yaat_ui::{
    components::{ButtonKind, ButtonSize, button_base, meter, step_slider},
    theme::{fonts, metrics, space},
};

use super::{AgentView, Backend, EFFORTS, graph_modal::Modal};

const EFFORT_LABELS: [&str; 5] = ["Low", "Medium", "High", "Extra high", "Max"];

fn effort_label(level: &str) -> String {
    match EFFORTS.iter().position(|e| *e == level) {
        Some(i) => EFFORT_LABELS[i].into(),
        None => level[..1].to_uppercase() + &level[1..],
    }
}

fn mode_label(mode: &str) -> String {
    match mode {
        "build" => "Build".into(),
        "default" => "Ask".into(),
        "auto" => "Auto".into(),
        "plan" => "Plan".into(),
        "acceptEdits" => "Accept edits".into(),
        "bypassPermissions" => "Bypass".into(),
        "dontAsk" => "Don't ask".into(),
        m => m.into(),
    }
}

impl AgentView {
    /// Ask → Auto → Plan → Ask. Before the session starts, the choice is what it starts in.
    pub(super) fn cycle_mode(&mut self, cx: &mut Context<Self>) {
        let modes = self.backend.modes();
        let at = self.mode.as_deref().and_then(|m| modes.iter().position(|x| *x == m));
        let next = modes[at.map_or(0, |i| (i + 1) % modes.len())].to_string();
        if let Some(s) = &self.session {
            let _ = s.set_permission_mode(&next);
        }
        // Shown at once; the session confirms with PermissionMode.
        self.mode = Some(next);
        cx.notify();
    }

    /// Low → Medium → High → XHigh → Max → Low. Before the session starts, the
    /// choice is what it starts at.
    pub(super) fn cycle_effort(&mut self, cx: &mut Context<Self>) {
        if self.efforts.is_empty() {
            return;
        }
        let at = self.effort.as_deref().and_then(|e| self.efforts.iter().position(|x| x == e));
        let next = self.efforts[at.map_or(0, |i| (i + 1) % self.efforts.len())].clone();
        self.set_effort(&next, cx);
    }

    /// Before the session starts, the level is what it starts at.
    fn set_effort(&mut self, level: &str, cx: &mut Context<Self>) {
        // Dragging along the slider repeats the stop it is on.
        if self.effort.as_deref() == Some(level) {
            return;
        }
        if let Some(s) = &self.session {
            let _ = s.set_effort(level);
        }
        // Shown at once; the session confirms with Effort.
        self.effort = Some(level.to_string());
        cx.notify();
    }

    pub(super) fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mode = button_base(&t, "permission-mode", ButtonKind::Filled, ButtonSize::Small)
            .text_color(if self.mode.as_deref() == Some("default") { t.text_muted } else { t.text })
            .child(self.mode.as_deref().map_or_else(|| format!("{}'s default", self.backend.name()), mode_label))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_mode(cx)));
        // A slider of the five levels: filled up to the one in use; click or drag along it.
        let at = self.effort.as_deref().and_then(|e| self.efforts.iter().position(|x| x == e));
        let me = cx.entity().downgrade();
        let stops = step_slider(&t, "effort-stop", self.efforts.len(), at, move |i, _, cx| {
            me.update(cx, |this, cx| {
                if let Some(level) = this.efforts.get(i).cloned() {
                    this.set_effort(&level, cx);
                }
            })
            .ok();
        });
        let effort = div()
            .id("thinking-effort")
            .flex()
            .items_center()
            .gap(px(space::S4))
            .child(div().text_color(t.text_faint).child("Effort"))
            .child(stops)
            // Unknown until the session starts and reports the level its settings chose.
            .child(div().text_color(t.text_muted).child(self.effort.as_deref().map_or("Default".into(), effort_label)));
        // "Agents · 1/3 running": subagents and background commands, each opening its modal.
        let button = |id: &'static str, name: &str, commands: bool, modal: Modal| {
            let tasks = self.tasks.iter().filter(|t| t.is_command() == commands);
            let (n, running) = tasks.fold((0, 0), |(n, r), t| (n + 1, r + usize::from(t.status == TaskStatus::Running)));
            button_base(&t, id, ButtonKind::Filled, ButtonSize::Small)
                .text_color(if running > 0 { t.text } else { t.text_muted })
                .child(match (n, running) {
                    (0, _) => name.to_string(),
                    (n, 0) => format!("{name} · {n}"),
                    (n, r) => format!("{name} · {r}/{n} running"),
                })
                .on_click(cx.listener(move |this, _, window, cx| this.open_modal(modal, None, window, cx)))
        };
        let agents = button("open-agent-graph", "Agents", false, Modal::Graph);
        let commands = self.tasks.iter().any(Task::is_command).then(|| button("open-commands", "Commands", true, Modal::Commands));
        // Warm: the next prompt reads the conversation from the cache; cold: it pays for all of it again.
        // Claude's cache lifetimes; other backends' providers keep theirs unknown.
        let cache = self.last_usage.filter(|_| self.backend == Backend::Claude).map(|u| {
            let (text, color) = match self.cache_left() {
                Some(left) => (format!("warm {}m · {:.0}\u{202f}% hit", left.as_secs().div_ceil(60), u.hit_rate() * 100.), t.text_muted),
                None => ("cold".to_string(), t.warning),
            };
            div()
                .flex()
                .gap(px(space::S4))
                .child(div().text_color(t.text_faint).child("Cache"))
                .child(div().text_color(color).child(text))
        });
        let compacted = (self.compactions > 0).then(|| {
            div()
                .flex()
                .gap(px(space::S4))
                .child(div().text_color(t.text_faint).child("Compacted"))
                .child(div().text_color(t.text_muted).child(format!("×{}", self.compactions)))
        });
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(space::S12))
            .gap_y(px(space::S4))
            .px(px(metrics::GAP * 1.5))
            .py(px(space::S8))
            .text_size(px(fonts::CAPTION))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S6))
                    .child(div().size(px(metrics::DOT)).rounded_full().bg(if self.busy { t.accent } else { t.text_faint }))
                    .child(
                        button_base(&t, "model", ButtonKind::Ghost, ButtonSize::Small)
                            .child(format!(
                                "{} · {}",
                                self.backend.name(),
                                self.model.clone().unwrap_or_else(|| "default model".into())
                            ))
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| this.open_model_menu(e.position, cx)),
                            ),
                    ),
            )
            .child(mode)
            .when(!self.efforts.is_empty(), |d| d.child(effort))
            .child(agents)
            .children(commands)
            .child(div().flex_1())
            .children(compacted)
            .children(cache)
            .child(meter(&t, "Context", self.context_percent))
    }
}
