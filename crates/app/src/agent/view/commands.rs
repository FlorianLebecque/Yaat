//! The agent tab's commands and keys, the globals every agent view shares,
//! and finding the view a command is for.

use std::rc::Rc;

use gpui::{App, AppContext as _, Entity, WeakEntity, Window};
use yaat_agent::{RateLimits, SlashCommand};

use super::{AgentSettings, AgentView, AgentViewEvent, EntryKind, PermState, questions::{QuestionKey, SUBMIT_KEY}};
use crate::{
    agent::sessions::{SessionsEvent, SessionsView},
    agent::sounds::Tune,
    shell::layout::TabKind,
    shell::registry::{self, Module, Registry, TabKindDef},
    shell::tab::Item,
    shell::workspace::notification_tag,
};

/// An agent session's tab.
pub const AGENT: &str = "agent";
/// The open agent sessions and the project's past ones.
pub const AGENTS: &str = "agents";

pub struct AgentModule;

impl Module for AgentModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<AgentSettings>();
        register_tabs(r);
        r.command("agent.cycle_permission_mode", "Switch Permission Mode", |_, window, cx| {
            if let Some(view) = focused(window, cx) {
                view.update(cx, |v, cx| v.cycle_mode(cx));
            }
        })
        .key("shift-tab")
        .key_context("Agent");
        r.command("agent.cycle_effort", "Switch Thinking Effort", |_, window, cx| {
            if let Some(view) = focused(window, cx) {
                view.update(cx, |v, cx| v.cycle_effort(cx));
            }
        })
        .key("alt-e")
        .key_context("Agent");
        // Answer the waiting permission request without the mouse (only when one waits).
        for (id, title, key, answer) in [
            ("agent.allow", "Allow Tool Call", "alt-y", PermState::Allowed),
            ("agent.always_allow", "Always Allow Tool Call", "alt-a", PermState::AlwaysAllowed),
            ("agent.deny", "Deny Tool Call", "alt-n", PermState::Denied),
        ] {
            r.command(id, title, move |_, window, cx| {
                if let Some(view) = focused(window, cx) {
                    view.update(cx, |v, cx| v.answer_only(answer, cx));
                }
            })
            .key(key)
            .key_context("Agent");
        }
        // Answer an AskUserQuestion card from the keyboard, while it has the focus.
        let rows = ["1", "2", "3", "4", "5"].map(|n| (n, QuestionKey::Row(n.parse::<usize>().unwrap() - 1)));
        for (id, title, keys, key) in [
            ("agent.choice_up", "Previous Choice", &["up"][..], QuestionKey::Step(-1)),
            ("agent.choice_down", "Next Choice", &["down"], QuestionKey::Step(1)),
            ("agent.choice_select", "Select Choice", &["space", "enter"], QuestionKey::Select),
            ("agent.question_next", "Next Question", &["tab"], QuestionKey::Question(false)),
            ("agent.question_previous", "Previous Question", &["shift-tab"], QuestionKey::Question(true)),
            ("agent.questions_leave", "Leave Questions", &["escape"], QuestionKey::Leave),
        ]
        .into_iter()
        .map(|(id, title, keys, key)| (id.to_string(), title.to_string(), keys.to_vec(), key))
        .chain(rows.map(|(n, key)| (format!("agent.choice_{n}"), format!("Choice {n}"), vec![n], key)))
        {
            let mut c = r.command(&id, &title, move |_, window, cx| {
                if let Some((view, ix)) = asking(window, cx) {
                    view.update(cx, |v, cx| v.question_key(ix, key, window, cx));
                }
            });
            for k in keys {
                c = c.key(k);
            }
            // Not in an "Other" field: its space and numbers are text.
            c.key_context("AgentQuestions && !TextEdit");
        }
        r.command("agent.questions_submit", "Submit Answers", |_, window, cx| {
            if let Some((view, ix)) = asking(window, cx) {
                view.update(cx, |v, cx| v.send_answers(ix, cx));
            }
        })
        .key(SUBMIT_KEY)
        .key_context("AgentQuestions");
    }
}

/// Every agent view, to find the focused one for a command.
#[derive(Default)]
pub(super) struct AgentViews(pub(super) Vec<WeakEntity<AgentView>>);

impl gpui::Global for AgentViews {}

/// The plan's limit windows: the account's, whichever session saw them last.
/// The title bar shows them.
pub struct AccountLimits(pub RateLimits);

impl gpui::Global for AccountLimits {}

/// The slash commands Claude Code takes here, from the last session started.
pub struct SlashCommands(pub Vec<SlashCommand>);

impl gpui::Global for SlashCommands {}

fn focused(window: &Window, cx: &mut App) -> Option<Entity<AgentView>> {
    live_views(cx).into_iter().find(|v| v.read(cx).prompt.read(cx).focus_handle().is_focused(window))
}

/// The view whose question card has the focus (it or one of its Other
/// fields), and the card's entry index.
fn asking(window: &Window, cx: &mut App) -> Option<(Entity<AgentView>, usize)> {
    let views = live_views(cx);
    let cx: &App = cx;
    views.into_iter().find_map(|v| {
        let ix = v.read(cx).entries.iter().position(|e| matches!(&e.kind, EntryKind::Questions { focus, .. } if focus.contains_focused(window, cx)))?;
        Some((v, ix))
    })
}

pub(super) fn live_views(cx: &mut App) -> Vec<Entity<AgentView>> {
    let all = &mut cx.default_global::<AgentViews>().0;
    all.retain(|v| v.upgrade().is_some());
    all.iter().filter_map(WeakEntity::upgrade).collect()
}

fn register_tabs(r: &mut Registry) {
    super::task_tab::register(r);
    r.tab_kind(TabKindDef {
        id: AGENT,
        panel: false,
        shows_file: false,
        // An agent tab is named after its first prompt.
        title: Rc::new(|_, _, set| set.cloned().unwrap_or_else(|| "Agent".into())),
        build: Rc::new(|w, tab, _, cx| {
            let (root, theme) = (w.root().to_path_buf(), w.theme());
            let view = cx.new(|cx| AgentView::new(root, theme, cx));
            let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                AgentViewEvent::FileEdited { session, edit } => this.on_agent_edit(session, edit, cx),
                AgentViewEvent::Titled(title) => {
                    let line = title.lines().next().unwrap_or("");
                    let short: String = line.chars().take(24).collect();
                    let short = if short.len() < line.len() { format!("{short}…") } else { short };
                    this.set_tab_title(tab, short.into(), cx);
                }
                AgentViewEvent::Alert(tune) => {
                    this.mark(tab, *tune, cx);
                    // Yaat in the background: the desktop says it.
                    if cx.active_window().is_none() && registry::settings::<AgentSettings>(cx, None).notifications {
                        let project = this.root().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        let what = match tune {
                            Tune::Finished => "finished",
                            Tune::NeedsYou => "needs you",
                        };
                        cx.show_system_notification(gpui::SystemNotification {
                            // A newer word from the same agent replaces the last;
                            // clicking it brings the tab (`on_notification_click`).
                            tag: notification_tag(cx.entity_id(), tab).into(),
                            title: this.tab_title(tab, &TabKind::of(AGENT), cx),
                            body: format!("The agent {what}, in {project}.").into(),
                            actions: Vec::new(),
                        });
                    }
                }
                AgentViewEvent::Session(id) => {
                    if this.layout().sessions.get(&tab) != Some(id) {
                        this.edit_layout(|l| _ = l.sessions.insert(tab, id.clone()), cx);
                    }
                }
            });
            w.keep_subscription(tab, sub);
            if let Some(id) = w.layout().sessions.get(&tab).cloned() {
                view.update(cx, |v, cx| v.reopen(id, cx));
            }
            Some(Item::new(&view, cx))
        }),
    });
    r.tab_kind(TabKindDef {
        id: AGENTS,
        panel: true,
        shows_file: false,
        title: Rc::new(|_, _, _| "Agents".into()),
        build: Rc::new(|w, tab, _, cx| {
            let (root, theme) = (w.root().to_path_buf(), w.theme());
            let view = cx.new(|cx| SessionsView::new(root, theme, cx));
            let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                SessionsEvent::Focus(tab) => this.activate_tab(*tab, cx),
                SessionsEvent::Reopen(id) => this.reopen_agent(id.clone(), cx),
                SessionsEvent::New => this.new_agent(cx),
                SessionsEvent::Open(path) => this.open_file(path, cx),
            });
            w.keep_subscription(tab, sub);
            Some(Item::new(&view, cx))
        }),
    });
}
