//! One agent tab: a Claude Code session, its transcript, permission prompts,
//! usage gauges and background tasks (Stele: project/yaat/architecture/
//! agent-sessions-are-tabs, agents-over-acp). The session starts with the
//! first prompt and ends when the tab closes.

use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, Entity, EventEmitter, ExternalPaths,
    FocusHandle, FontWeight, Hsla, ScrollEvent, SharedString,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use yaat_agent::{
    AgentEvent, AgentSession, Attachment, AttachmentContent, FileEdit, PermissionDecision, RateLimits, TaskInfo,
    SlashCommand, TokenUsage,
    acp::{AcpConfig, AcpSession},
    claude::{
        ClaudeConfig, ClaudeSession,
        history::{self, Replay},
    },
};
use yaat_ui::{
    Theme,
    components::{ScrollArea, ShadowSize, line, shadows},
    motion::{self, Reveal},
    theme::{fonts, metrics, space},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    agent_graph,
    agent_tasks::{self, Task, TaskStatus},
    ask,
    editor::{Editor, EditorEvent},
    markdown::{self, Markdown},
    registry::{self, Module, Registry},
    text_select::{Pieces, Selectable},
};
use yaat_core::text_select::Break;
use yaat_core::markdown::{self as md, Doc};

mod model_picker;

/// `"agent"` settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// The permission mode a new agent starts in: `"default"` (ask),
    /// `"auto"` or `"plan"`; any other value is ignored. Unset: Claude Code's own default.
    pub permission_mode: Option<String>,
    /// The thinking effort a new agent starts at: `"low"`, `"medium"`,
    /// `"high"`, `"xhigh"` or `"max"`. Unset: Claude Code's own `effortLevel`.
    pub effort: Option<String>,
    /// Where new and reopened agents open: `"right_dock"`, or `"split"`
    /// (a pane split off the editor area, shared by later agents).
    pub open_in: OpenIn,
    /// The models the agent tab's picker lists, by id (`opus`,
    /// `opencode/big-pickle`). Empty: Claude's current models (its aliases)
    /// and every OpenCode model.
    pub models: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenIn {
    #[default]
    RightDock,
    Split,
}

impl yaat_core::settings::Settings for AgentSettings {
    const NAMESPACE: &'static str = "agent";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field {
                key: "permission_mode",
                title: "Permission mode",
                help: "What a new agent starts in. Unset: Claude Code's own default.",
                kind: Kind::Choice(&MODES),
            },
            Field {
                key: "effort",
                title: "Thinking effort",
                help: "How hard a new agent thinks; higher spends more of the plan. Unset: Claude Code's effortLevel.",
                kind: Kind::Choice(&EFFORTS),
            },
            Field {
                key: "models",
                title: "Models in the picker",
                help: "Model ids the agent's model picker lists, e.g. opus, sonnet, opencode/big-pickle. Empty: Claude's current models and every OpenCode model.",
                kind: Kind::List,
            },
            Field {
                key: "open_in",
                title: "Open agents in",
                help: "New and reopened agents open in the right dock, or a split shared by later agents.",
                kind: Kind::Choice(&["right_dock", "split"]),
            },
        ]
    };
}

pub struct AgentModule;

impl Module for AgentModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<AgentSettings>();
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
struct AgentViews(Vec<WeakEntity<AgentView>>);

impl gpui::Global for AgentViews {}

/// The plan's limit windows: the account's, whichever session saw them last.
/// The title bar shows them.
pub struct AccountLimits(pub RateLimits);

impl gpui::Global for AccountLimits {}

/// The slash commands Claude Code takes here, from the last session started.
pub struct SlashCommands(pub Vec<SlashCommand>);

impl gpui::Global for SlashCommands {}

/// How many completions show at once.
const SLASH_MAX: usize = 8;

/// The commands matching `query` (no slash), names starting with it first,
/// then names containing it; case-insensitive.
fn matching<'a>(commands: &'a [SlashCommand], query: &str) -> Vec<&'a SlashCommand> {
    let q = query.to_lowercase();
    let (mut starts, mut contains): (Vec<_>, Vec<_>) = commands
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&q))
        .partition(|c| c.name.to_lowercase().starts_with(&q));
    starts.sort_by(|a, b| a.name.cmp(&b.name));
    contains.sort_by(|a, b| a.name.cmp(&b.name));
    starts.extend(contains);
    starts.truncate(SLASH_MAX);
    starts
}

/// A step through `len` sent prompts from `at` (`None`: the draft, past the
/// newest). `None` when the step goes nowhere.
fn recall_step(len: usize, at: Option<usize>, up: bool) -> Option<Option<usize>> {
    match (at, up) {
        (None, true) => len.checked_sub(1).map(Some),
        (Some(0), true) => None,
        (Some(i), true) => Some(Some(i - 1)),
        (Some(i), false) if i + 1 < len => Some(Some(i + 1)),
        (Some(_), false) => Some(None),
        (None, false) => None,
    }
}

/// The prompt cache's default lifetime; requests can ask for an hour.
const CACHE_TTL_DEFAULT: Duration = Duration::from_secs(300);

// Lucide `paperclip` (ISC).
const ATTACH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"/></svg>"#;

/// The send arrow and the stop square as one closed outline on a 24 grid,
/// point for point, so one morphs into the other. The arrow retraces its tip
/// (tip, right wing, tip, base, tip, left wing); the square is the same six
/// points spread out (top middle, top right, bottom right, bottom middle,
/// bottom left, top left), so the wings rise into the top corners and the
/// tip slides down into the bottom ones.
const ARROW: [(f32, f32); 6] = [(12., 5.), (19., 12.), (12., 5.), (12., 19.), (12., 5.), (5., 12.)];
const SQUARE: [(f32, f32); 6] = [(12., 6.5), (17.5, 6.5), (17.5, 17.5), (12., 17.5), (6.5, 17.5), (6.5, 6.5)];

/// The morph's time constant: done in about 3 TAU (~150 ms).
const MORPH_TAU: f32 = 0.05;

/// The send/stop shape at `t` (0: arrow, 1: square), `size` px wide: a
/// round-jointed outline, filling in as it becomes the square.
fn send_stop_icon(t: f32, size: f32, color: Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let s = size / 24.;
            let at = |i: usize| {
                let (a, b) = (ARROW[i], SQUARE[i]);
                bounds.origin + gpui::point(px((a.0 + (b.0 - a.0) * t) * s), px((a.1 + (b.1 - a.1) * t) * s))
            };
            let outline = |mut p: gpui::PathBuilder| {
                p.move_to(at(0));
                (1..6).for_each(|i| p.line_to(at(i)));
                p.close();
                p.build()
            };
            let stroke = gpui::StrokeOptions {
                line_width: 2. * s,
                line_cap: gpui::LineCap::Round,
                line_join: gpui::LineJoin::Round,
                ..Default::default()
            };
            if let Ok(path) = outline(gpui::PathBuilder::fill()) {
                window.paint_path(path, color.opacity(t));
            }
            if let Ok(path) = outline(gpui::PathBuilder::default().with_style(gpui::PathStyle::Stroke(stroke))) {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
}

/// A round, bare icon button `size` across.
fn icon_button(id: &'static str, icon: &'static [u8], color: Hsla, size: f32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .child(gpui::svg().data(icon).size(px((size * metrics::ICON_SCALE).round())).text_color(color))
}

const CHECK: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;

/// A choice's label line height: its mark is centred on the first line.
const CHOICE_LINE: f32 = 20.;
/// A choice's radio mark or checkbox.
const CHOICE_MARK: f32 = 14.;
/// The tick inside a picked checkbox.
const CHOICE_CHECK: f32 = 10.;
/// Sends a question card's answers, from anywhere in it (an Other field too).
const SUBMIT_KEY: &str = "ctrl-enter";

/// How a choice row shows.
struct Choice {
    /// A checkbox, not a radio mark.
    multi: bool,
    picked: bool,
    /// The keyboard is on it.
    cursor: bool,
    /// The number key that picks it, while the card has the keys.
    number: Option<usize>,
}

/// One of a question's choices as a row: a radio mark (or a checkbox for a
/// multiple choice), the label, and its description underneath, both wrapping.
fn choice_row(t: &Theme, id: String, choice: Choice, label: SharedString, description: Option<SharedString>) -> gpui::Stateful<gpui::Div> {
    let Choice { multi, picked, cursor, number } = choice;
    let mark = div()
        .flex_none()
        .size(px(CHOICE_MARK))
        .flex()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(if picked { t.accent } else { t.text_faint });
    let mark = if multi {
        mark.rounded(px((t.style.small_radius - 1.).max(0.)))
            .when(picked, |d| d.bg(t.accent_fill_strong).child(gpui::svg().data(CHECK).size(px(CHOICE_CHECK)).text_color(t.accent)))
    } else {
        mark.rounded_full().when(picked, |d| d.child(div().size(px(metrics::DOT)).rounded_full().bg(t.accent)))
    };
    div()
        .id(SharedString::from(id))
        .flex()
        .items_start()
        .gap(px(space::S10))
        .px(px(space::S10))
        .py(px(space::S6))
        .rounded(px((t.style.row_radius - 2.).max(0.)))
        .border(px(t.style.border_width))
        .border_color(if picked { t.accent } else if cursor { t.text_faint } else { t.hairline })
        .bg(match (picked, cursor) {
            (true, true) => t.accent_fill_strong,
            (true, false) => t.accent_fill,
            (false, true) => t.card_hover,
            (false, false) => t.card,
        })
        .cursor_pointer()
        .when(!picked, |d| d.hover(|d| d.bg(t.card_hover)))
        .child(div().flex_none().h(px(CHOICE_LINE)).flex().items_center().child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().w_full().line_height(px(CHOICE_LINE)).text_color(t.text).child(label))
                .children(description.map(|d| div().w_full().text_size(px(fonts::CAPTION)).text_color(t.text_muted).child(d))),
        )
        .children(number.map(|n| {
            div().flex_none().line_height(px(CHOICE_LINE)).text_size(px(fonts::CAPTION)).text_color(t.text_faint).child(n.to_string())
        }))
}

/// A gauge's bar width.
const GAUGE_W: f32 = 30.;
/// A gauge's bar height.
const GAUGE_H: f32 = 4.;

/// A labelled bar for a percentage; "–" while unknown.
pub fn gauge(t: Theme, label: &'static str, value: Option<f64>) -> gpui::Div {
    let v = value.unwrap_or(0.).clamp(0., 100.);
    let color: Hsla = if v >= 80. { t.warning } else { t.text_muted };
    div()
        .flex()
        .items_center()
        .gap(px(space::S4))
        .child(div().text_color(t.text_faint).child(label))
        .child(
            div()
                .w(px(GAUGE_W))
                .h(px(GAUGE_H))
                .rounded_full()
                .bg(t.card)
                .child(div().h_full().rounded_full().w(px(GAUGE_W * v as f32 / 100.)).bg(color)),
        )
        .child(div().text_color(t.text_muted).child(match value {
            Some(v) => format!("{v:.0}\u{202f}%"),
            None => "–".into(),
        }))
}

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

fn live_views(cx: &mut App) -> Vec<Entity<AgentView>> {
    let all = &mut cx.default_global::<AgentViews>().0;
    all.retain(|v| v.upgrade().is_some());
    all.iter().filter_map(WeakEntity::upgrade).collect()
}

/// The modes `shift-tab` cycles through, in order. Accept-edits is left out:
/// Yaat's edit tools are always allowed, and reviewed afterwards.
const MODES: [&str; 3] = ["default", "auto", "plan"];

/// The effort levels `alt-e` cycles through, lowest first.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const EFFORT_LABELS: [&str; 5] = ["Low", "Medium", "High", "Extra high", "Max"];
/// One stop of the effort slider; five of them with their gaps span about two gauges.
const EFFORT_STOP_W: f32 = 10.;
const EFFORT_STOP_GAP: f32 = 2.;

/// The agent a tab runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Backend {
    #[default]
    Claude,
    OpenCode,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Claude => "Claude",
            Backend::OpenCode => "OpenCode",
        }
    }

    /// The modes `shift-tab` cycles through.
    fn modes(self) -> &'static [&'static str] {
        match self {
            Backend::Claude => &MODES,
            Backend::OpenCode => &["build", "plan"],
        }
    }

    /// How a session is saved (layouts, review): Claude's id as it is, others
    /// prefixed with their backend.
    pub fn key(self, id: &str) -> String {
        match self {
            Backend::Claude => id.to_string(),
            Backend::OpenCode => format!("opencode:{id}"),
        }
    }

    pub fn from_key(key: &str) -> (Self, &str) {
        match key.strip_prefix("opencode:") {
            Some(id) => (Backend::OpenCode, id),
            None => (Backend::Claude, key),
        }
    }
}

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

/// What the workspace needs to hear from an agent tab.
pub enum AgentViewEvent {
    /// The agent wrote a file; it is on disk already.
    FileEdited { session: String, edit: FileEdit },
    /// The tab's title: the session's first prompt.
    Titled(SharedString),
    /// The Claude Code session the tab shows: started or reopened.
    Session(String),
}

#[derive(Clone, Copy, PartialEq)]
enum ToolState {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum PermState {
    Pending,
    Allowed,
    AlwaysAllowed,
    Denied,
    Withdrawn,
}

enum EntryKind {
    /// A prompt and the names of the files sent with it.
    User(SharedString, Vec<SharedString>),
    /// A reply, shown at an even pace as it streams.
    /// Rendered as Markdown; `doc` is parsed from `text` whenever it grows.
    Assistant { text: String, doc: Doc, reveal: Reveal },
    Tool { name: SharedString, summary: SharedString, state: ToolState, output: Option<SharedString> },
    /// `always`: the rules "Always" saves, joined; empty when none is offered.
    Permission { request_id: String, tool: SharedString, summary: SharedString, always: SharedString, state: PermState },
    /// Claude's AskUserQuestion: answered by allowing the call with `answers` added to `input`.
    /// `others`: each question's "Other" field, while picked. `focus`: the
    /// card's, for its keys; `cursor` shows while it has it.
    /// `state`: Pending, Allowed (answered), Denied or Withdrawn.
    Questions {
        request_id: String,
        input: Value,
        questions: Vec<ask::Question>,
        others: Vec<Option<OtherField>>,
        cursor: ask::Cursor,
        focus: FocusHandle,
        state: PermState,
    },
    Edit { path: SharedString, added: usize, removed: usize },
    Notice(SharedString),
}

/// What a key does in a focused AskUserQuestion card.
#[derive(Clone, Copy)]
enum QuestionKey {
    /// Up or down a row, on through the questions.
    Step(isize),
    /// Tab: the next question (`true`: the previous one).
    Question(bool),
    /// Space or Enter: the row under the cursor.
    Select,
    /// A number: that row of the current question.
    Row(usize),
    /// Escape: back to the prompt.
    Leave,
}

/// A question's free-text answer: its field, whose text is copied into the
/// question as it changes, and its subscriptions.
struct OtherField {
    editor: Entity<Editor>,
    _subs: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum Modal {
    /// The main agent and its subagents.
    Graph,
    /// Background commands.
    Commands,
}

/// The agent graph's shape (each node's parent), the item of each node, and
/// its layout, or why there is none.
type GraphLayout = (Vec<Option<usize>>, Vec<usize>, Result<agent_graph::Layout, SharedString>);

/// The graph's item for the main agent; subagent task `i` is item `i + 1`.
const MAIN_ITEM: usize = 0;
/// The graph's item for the subagents done in earlier turns, stacked.
const STACK_ITEM: usize = usize::MAX;
/// The titles a stack's card names.
const STACK_TITLES: usize = 3;

struct Entry {
    id: u64,
    /// Tool-use id of the subagent that produced it.
    parent: Option<String>,
    kind: EntryKind,
}

pub struct AgentView {
    root: PathBuf,
    backend: Backend,
    /// The model a new session starts with; `None`: the backend's default.
    start_model: Option<String>,
    /// The effort levels the model takes, lowest first (OpenCode's differ by
    /// model; empty until known).
    efforts: Vec<String>,
    picker: model_picker::ModelPicker,
    session: Option<Arc<dyn AgentSession>>,
    session_id: Option<String>,
    /// A stored session this tab reopened: the next prompt resumes it.
    resume: Option<String>,
    /// A reopened session's history is replaying (OpenCode replays it live).
    replaying: bool,
    model: Option<SharedString>,
    /// The permission mode: as the session reports it, or as chosen before it
    /// starts. `None`: Claude Code's default, not yet reported.
    mode: Option<String>,
    /// The thinking effort: as the session reports it, or as chosen before
    /// it starts. `None`: Claude Code's settings, not yet reported.
    effort: Option<String>,
    entries: Vec<Entry>,
    next_entry: u64,
    /// Entry index of each tool call, by tool-use id.
    tools: HashMap<String, usize>,
    /// Entry index of each permission request, by request id.
    permissions: HashMap<String, usize>,
    /// A question card just arrived: it takes the focus from an empty prompt.
    ask_focus: Option<FocusHandle>,
    /// The question card that has the focus (entry index), as of this frame.
    asking: Option<usize>,
    /// Live background tasks, as the session lists them.
    background: Vec<TaskInfo>,
    /// Every task of the session (subagents, background commands), in start order, kept after they end.
    tasks: Vec<Task>,
    /// The user's prompts so far: the turn a task runs in.
    turn: u64,
    /// The open modal.
    modal: Option<Modal>,
    /// What it shows, drilled into: a graph node, or a command's task index.
    drill: Option<agent_graph::Drill>,
    /// The modal is playing out; it goes when that ends.
    modal_closing: bool,
    modal_focus: FocusHandle,
    /// The agent graph's last layout, with the shape (each node's parent) it is for.
    graph_layout: Option<GraphLayout>,
    /// The shape being laid out now, and its items.
    graph_pending: Option<(Vec<Option<usize>>, Vec<usize>)>,
    busy: bool,
    /// What the main thread is doing while busy: "Thinking", "Writing", "Running Bash"…
    activity: SharedString,
    /// When the current turn started, for the elapsed time.
    busy_since: Option<Instant>,
    /// Redraws once a second while busy; replaced (so cancelled) each turn.
    _clock: Option<gpui::Task<()>>,
    cost_usd: f64,
    context_percent: Option<f64>,
    /// The main thread's last request: how the prompt cache served it, when,
    /// and how long what it cached lives.
    last_usage: Option<TokenUsage>,
    last_request: Option<Instant>,
    cache_ttl: Duration,
    /// Redraws once a minute while the cache is warm, for the time left.
    _cache_clock: Option<gpui::Task<()>>,
    /// How many times the conversation was compacted.
    compactions: u32,
    /// The prompt: the same text field as a file tab, in prompt mode.
    prompt: Entity<Editor>,
    /// Files pasted or dropped on the prompt, sent with it.
    attachments: Vec<Attachment>,
    _prompt_events: Subscription,
    /// The prompt holds no text: with a turn running, its button stops.
    prompt_empty: bool,
    _prompt_watch: Subscription,
    /// The prompt is a slash command being typed: its name so far.
    slash_query: Option<String>,
    /// The highlighted completion.
    slash_selected: usize,
    /// Up/Down through the prompts sent, like a shell: the one shown.
    recalled: Option<usize>,
    /// The send/stop button's shape: 0 the send arrow, 1 the stop square.
    morph: motion::Glide,
    scroll: ScrollArea,
    /// The transcript's text, selectable.
    select: Selectable,
    /// The transcript keeps its end in view; scrolling up stops that,
    /// scrolling back to the end resumes it.
    follow: bool,
    /// The reply entry each thread (main, or a subagent's tool-use id) is streaming into.
    streaming: HashMap<Option<String>, usize>,
    /// Runs of steps shown in full, by their first entry's id.
    expanded: std::collections::HashSet<u64>,
    /// Content changed: look at the new layout on the next frame.
    measure: bool,
    /// The last frame something moved on.
    last_frame: Option<Instant>,
    theme: Theme,
}

impl EventEmitter<AgentViewEvent> for AgentView {}

/// A reply entry for `text`, parsed, starting hidden.
fn reply(text: String) -> EntryKind {
    EntryKind::Assistant { doc: md::parse(&text), text, reveal: Reveal::default() }
}

impl Drop for AgentView {
    fn drop(&mut self) {
        // Closing the tab ends the session.
        if let Some(s) = &self.session {
            s.kill();
        }
    }
}

impl AgentView {
    pub fn new(root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| Editor::new_prompt(theme, cx));
        let prompt_events = cx.subscribe(&prompt, |this, _, event, cx| match event {
            EditorEvent::Submit => this.submit(cx),
            EditorEvent::Cancel if this.busy => this.stop(cx),
            EditorEvent::Cancel => {}
            EditorEvent::PasteImage(image) => this.attach_image(image, cx),
            EditorEvent::PasteFiles(paths) => this.attach_paths(paths, cx),
            // A prompt has no language server, nor blocks to fold.
            EditorEvent::OpenAt { .. } | EditorEvent::Folds(_) => {}
        });
        // Redraw only when the prompt empties or fills, not on every key.
        let prompt_watch = cx.observe(&prompt, |this, prompt, cx| {
            let text = prompt.read(cx).text(cx);
            let empty = text.trim().is_empty();
            // `/name` being typed: complete it from the session's commands.
            let query = text.strip_prefix('/').filter(|q| !q.contains(char::is_whitespace)).map(str::to_string);
            if query.is_some() && cx.try_global::<SlashCommands>().is_none_or(|c| c.0.is_empty()) {
                // The commands come with the session's start, before any prompt.
                let _ = this.start(cx);
            }
            if empty != this.prompt_empty || query != this.slash_query {
                this.prompt_empty = empty;
                this.slash_query = query;
                this.slash_selected = 0;
                cx.notify();
            }
        });
        let me = cx.entity().downgrade();
        cx.default_global::<AgentViews>().0.push(me);
        Self {
            root,
            backend: Backend::Claude,
            start_model: None,
            efforts: EFFORTS.iter().map(|e| e.to_string()).collect(),
            picker: model_picker::ModelPicker::new(cx),
            session: None,
            session_id: None,
            resume: None,
            replaying: false,
            model: None,
            // Only the cycled modes: a project's .yaat/settings.json, which a cloned
            // repo can ship, must not start an agent in bypassPermissions or dontAsk.
            mode: registry::settings::<AgentSettings>(cx, None).permission_mode.filter(|m| MODES.contains(&m.as_str())),
            effort: registry::settings::<AgentSettings>(cx, None).effort.filter(|e| EFFORTS.contains(&e.as_str())),
            entries: Vec::new(),
            next_entry: 0,
            tools: HashMap::new(),
            permissions: HashMap::new(),
            ask_focus: None,
            asking: None,
            background: Vec::new(),
            tasks: Vec::new(),
            turn: 0,
            modal: None,
            drill: None,
            modal_closing: false,
            modal_focus: cx.focus_handle(),
            graph_layout: None,
            graph_pending: None,
            busy: false,
            activity: THINKING.into(),
            busy_since: None,
            _clock: None,
            cost_usd: 0.,
            context_percent: None,
            last_usage: None,
            last_request: None,
            cache_ttl: CACHE_TTL_DEFAULT,
            _cache_clock: None,
            compactions: 0,
            prompt,
            attachments: Vec::new(),
            _prompt_events: prompt_events,
            prompt_empty: true,
            _prompt_watch: prompt_watch,
            slash_query: None,
            slash_selected: 0,
            recalled: None,
            morph: motion::Glide::new(0.),
            scroll: ScrollArea::new(20.),
            select: Selectable::new(cx),
            follow: true,
            streaming: HashMap::new(),
            expanded: Default::default(),
            measure: false,
            last_frame: None,
            theme,
        }
    }

    pub fn input_focus(&self, cx: &App) -> FocusHandle {
        self.prompt.read(cx).focus_handle()
    }

    /// The session this tab shows, running or reopened, as saved
    /// (`Backend::key`).
    pub fn session_id(&self) -> Option<String> {
        self.session_id.as_deref().or(self.resume.as_deref()).map(|id| self.backend.key(id))
    }

    /// Shows stored session `key`'s transcript; the next prompt resumes it.
    pub fn reopen(&mut self, key: String, cx: &mut Context<Self>) {
        cx.emit(AgentViewEvent::Session(key.clone()));
        let (backend, id) = Backend::from_key(&key);
        let id = id.to_string();
        self.set_backend(backend, cx);
        self.resume = Some(id.clone());
        // OpenCode replays the history itself, over a session reopened now;
        // it is done when the session reports itself.
        if backend != Backend::Claude {
            self.replaying = true;
            if let Err(e) = self.start(cx) {
                self.replaying = false;
                self.push(None, EntryKind::Notice(format!("Could not reopen the session: {e}").into()));
            }
            return;
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (replay, modified) = cx.background_spawn(async move { history::replay(&root, &id) }).await;
            this.update(cx, |this, cx| {
                for r in replay {
                    match r {
                        Replay::Prompt(text) => this.replayed_prompt(text, cx),
                        Replay::Event(e) => this.on_event(e, cx),
                    }
                }
                // The cache dates from the session's last write, not from now.
                let age = SystemTime::now().duration_since(modified).unwrap_or_default();
                this.last_request = this.last_request.and(Instant::now().checked_sub(age));
                this.finish_replay(cx);
            })
            .ok();
        })
        .detach();
    }

    /// A prompt of a reopened session's history.
    fn replayed_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if !self.entries.iter().any(|e| matches!(e.kind, EntryKind::User(..))) {
            cx.emit(AgentViewEvent::Titled(text.clone().into()));
        }
        self.push(None, EntryKind::User(text.into(), Vec::new()));
        self.turn += 1;
    }

    /// A reopened session's history is in. Replayed, not live: nothing runs
    /// and every reply shows whole.
    fn finish_replay(&mut self, cx: &mut Context<Self>) {
        self.replaying = false;
        self.busy = false;
        self.busy_since = None;
        self._clock = None;
        self.streaming.clear();
        for e in &mut self.entries {
            match &mut e.kind {
                EntryKind::Assistant { text, reveal, .. } => reveal.finish(text.len()),
                EntryKind::Tool { state: state @ ToolState::Running, .. } => *state = ToolState::Done,
                _ => {}
            }
        }
        self.follow = true;
        self.measure = true;
        cx.notify();
    }

    fn push(&mut self, parent: Option<String>, kind: EntryKind) -> usize {
        self.entries.push(Entry { id: self.next_entry, parent, kind });
        self.next_entry += 1;
        self.entries.len() - 1
    }

    fn near_bottom(&self) -> bool {
        self.scroll.scroll.target() >= self.scroll.max() - 48.
    }

    /// Which agent the tab runs. Its mode and effort lists differ, so a
    /// choice made for the other one is dropped.
    fn set_backend(&mut self, backend: Backend, cx: &mut Context<Self>) {
        if backend == self.backend {
            return;
        }
        self.backend = backend;
        self.prompt.update(cx, |p, cx| p.set_placeholder(format!("Ask {}", backend.name()), cx));
        self.mode = None;
        self.effort = None;
        self.model = None;
        self.efforts = match backend {
            Backend::Claude => EFFORTS.iter().map(|e| e.to_string()).collect(),
            Backend::OpenCode => Vec::new(),
        };
    }

    fn start(&mut self, cx: &mut Context<Self>) -> anyhow::Result<Arc<dyn AgentSession>> {
        if let Some(s) = &self.session {
            return Ok(s.clone());
        }
        let (session, events): (Arc<dyn AgentSession>, _) = match self.backend {
            Backend::Claude => {
                let mut config = ClaudeConfig::new(self.root.clone());
                config.model = self.start_model.clone();
                config.permission_mode = self.mode.clone();
                config.effort = self.effort.clone();
                config.resume = self.resume.take();
                let (s, events) = ClaudeSession::spawn(config)?;
                (Arc::new(s), events)
            }
            Backend::OpenCode => {
                let mut config = AcpConfig::opencode(self.root.clone());
                config.model = self.start_model.clone();
                config.mode = self.mode.clone();
                config.effort = self.effort.clone();
                config.load = self.resume.take();
                let (s, events) = AcpSession::spawn(config)?;
                (Arc::new(s), events)
            }
        };
        // A session the tab let go of (a model of another backend was picked)
        // still reports its end: only the tab's own session is heard.
        let mine = Arc::downgrade(&session);
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let heard = this.update(cx, |this, cx| {
                    let current = this.session.as_ref().is_some_and(|s| std::ptr::addr_eq(Arc::as_ptr(s), mine.as_ptr()));
                    if current {
                        this.on_event(event, cx);
                    }
                    current
                });
                if !matches!(heard, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        self.session = Some(session.clone());
        Ok(session)
    }

    /// Attaches files pasted or dropped on the prompt. What can't be sent as a
    /// file (a folder, a binary) goes in the text as its path, for the agent to read.
    fn attach_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            match load_attachment(path) {
                Some(a) => self.attachments.push(a),
                None => {
                    let text = format!("{} ", path.display());
                    self.prompt.update(cx, |p, cx| p.insert(&text, cx));
                }
            }
        }
        cx.notify();
    }

    fn attach_image(&mut self, image: &gpui::Image, cx: &mut Context<Self>) {
        self.attachments.push(Attachment {
            name: "Pasted image".into(),
            content: AttachmentContent::Image { media_type: image.format.mime_type().into(), data: image.bytes.clone() },
        });
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = self.prompt.read(cx).text(cx).trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        let attachments = std::mem::take(&mut self.attachments);
        self.prompt.update(cx, |p, cx| p.clear(cx));
        if !self.entries.iter().any(|e| matches!(e.kind, EntryKind::User(..))) {
            let title = if text.is_empty() { attachments[0].name.clone() } else { text.clone() };
            cx.emit(AgentViewEvent::Titled(title.into()));
        }
        let files = attachments.iter().map(|a| SharedString::from(a.name.clone())).collect();
        self.push(None, EntryKind::User(text.clone().into(), files));
        match self.start(cx).and_then(|s| s.prompt(&text, &attachments)) {
            Ok(()) => {
                self.activity = THINKING.into();
                self.turn += 1;
                self.set_busy(cx);
            }
            Err(e) => {
                self.push(None, EntryKind::Notice(format!("Could not start Claude Code: {e}").into()));
            }
        }
        self.follow = true;
        self.measure = true;
        cx.notify();
    }

    /// How long the prompt cache stays warm, if it is.
    fn cache_left(&self) -> Option<Duration> {
        let left = self.cache_ttl.checked_sub(self.last_request?.elapsed())?;
        (!left.is_zero()).then_some(left)
    }

    /// Redraws once a minute until the cache goes cold.
    fn watch_cache(&mut self, cx: &mut Context<Self>) {
        self._cache_clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(60)).await;
                let warm = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.cache_left().is_some()
                    })
                    .unwrap_or(false);
                if !warm {
                    break;
                }
            }
        }));
    }

    /// A turn started: time it, redrawing once a second for the elapsed time
    /// until it ends (not every frame).
    fn set_busy(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.busy_since = Some(Instant::now());
        self._clock = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let ticking = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.busy
                    })
                    .unwrap_or(false);
                if !ticking {
                    break;
                }
            }
        }));
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            let _ = s.interrupt();
        }
        cx.notify();
    }

    /// `answer` is `Allowed`, `AlwaysAllowed` or `Denied`.
    fn answer(&mut self, request_id: String, answer: PermState, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let decision = match answer {
            PermState::Denied => PermissionDecision::Deny { message: "The user declined this in Yaat.".into() },
            a => PermissionDecision::Allow { updated_input: None, always: a == PermState::AlwaysAllowed },
        };
        if session.respond_permission(&request_id, decision).is_ok()
            && let Some(&ix) = self.permissions.get(&request_id)
            && let EntryKind::Permission { state, .. } = &mut self.entries[ix].kind
        {
            *state = answer;
        }
        cx.notify();
    }

    /// A key in a focused AskUserQuestion card.
    fn question_key(&mut self, ix: usize, key: QuestionKey, window: &mut Window, cx: &mut Context<Self>) {
        let EntryKind::Questions { questions, cursor, state: PermState::Pending, .. } = &mut self.entries[ix].kind else { return };
        let at = *cursor;
        match key {
            QuestionKey::Step(delta) => *cursor = at.step(questions, delta),
            QuestionKey::Question(back) => *cursor = at.next_question(questions, back),
            QuestionKey::Select => self.select(ix, at, window, cx),
            QuestionKey::Row(row) => self.select(ix, ask::Cursor { row, ..at }, window, cx),
            QuestionKey::Leave => window.focus(&self.prompt.read(cx).focus_handle(), cx),
        }
        cx.notify();
    }

    /// A pending AskUserQuestion: its questions and their "Other" fields.
    fn questions_mut(&mut self, ix: usize) -> Option<(&mut Vec<ask::Question>, &mut Vec<Option<OtherField>>)> {
        match &mut self.entries[ix].kind {
            EntryKind::Questions { questions, others, state: PermState::Pending, .. } => Some((questions, others)),
            _ => None,
        }
    }

    /// Selects a question's row (see `ask::Question::select`) and puts the cursor
    /// there. "Other" opens a text field for a free answer, focused.
    fn select(&mut self, ix: usize, at: ask::Cursor, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self.theme;
        let EntryKind::Questions { questions, others, cursor, state: PermState::Pending, .. } = &mut self.entries[ix].kind else { return };
        let Some(question) = questions.get_mut(at.question) else { return };
        if at.row >= question.rows() {
            return;
        }
        *cursor = at;
        let q = at.question;
        if !question.select(at.row) {
            if question.other.is_none() {
                others[q] = None;
            }
            cx.notify();
            return;
        }
        // TODO(#40): a single-line field, once the editor has that mode.
        let editor = cx.new(|cx| Editor::new_prompt(theme, cx).with_placeholder("Type your answer"));
        // Enter sends, Escape goes back to the choices.
        let submit = cx.subscribe_in(&editor, window, move |this, _, event, window, cx| match event {
            EditorEvent::Submit => this.send_answers(ix, cx),
            EditorEvent::Cancel => {
                if let EntryKind::Questions { focus, .. } = &this.entries[ix].kind {
                    window.focus(focus, cx);
                }
            }
            _ => {}
        });
        // The text goes into the question as it is typed, so the card knows when it is complete.
        let typed = cx.observe(&editor, move |this, editor, cx| {
            let text = editor.read(cx).text(cx);
            if let Some(other) = this.questions_mut(ix).and_then(|(qs, _)| qs.get_mut(q)).and_then(|q| q.other.as_mut())
                && *other != text
            {
                *other = text;
                cx.notify();
            }
        });
        window.focus(&editor.read(cx).focus_handle(), cx);
        if let Some((_, others)) = self.questions_mut(ix) {
            others[q] = Some(OtherField { editor, _subs: [submit, typed] });
        }
        cx.notify();
    }

    /// Sends the answers once every question has one.
    fn send_answers(&mut self, ix: usize, cx: &mut Context<Self>) {
        let EntryKind::Questions { request_id, input, questions, state: PermState::Pending, .. } = &self.entries[ix].kind else { return };
        let Some(input) = ask::answered(input, questions) else { return };
        let request_id = request_id.clone();
        let Some(session) = &self.session else { return };
        if session.respond_permission(&request_id, PermissionDecision::Allow { updated_input: Some(input), always: false }).is_ok()
            && let EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
        {
            *state = PermState::Allowed;
        }
        cx.notify();
    }

    fn decline_questions(&mut self, ix: usize, cx: &mut Context<Self>) {
        let EntryKind::Questions { request_id, state: PermState::Pending, .. } = &self.entries[ix].kind else { return };
        let request_id = request_id.clone();
        let Some(session) = &self.session else { return };
        let decision = PermissionDecision::Deny { message: "The user declined to answer.".into() };
        if session.respond_permission(&request_id, decision).is_ok()
            && let EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
        {
            *state = PermState::Denied;
        }
        cx.notify();
    }

    /// Answers the waiting request when it is the only one: with several (subagents
    /// asking at once) a key could answer one scrolled out of sight, so they take
    /// a click. "Always" falls back to a plain allow when the request offers no rule.
    fn answer_only(&mut self, answer: PermState, cx: &mut Context<Self>) {
        let mut pending = self.entries.iter().filter_map(|e| match &e.kind {
            EntryKind::Permission { request_id, always, state: PermState::Pending, .. } => {
                Some((request_id.clone(), always.is_empty()))
            }
            _ => None,
        });
        if let (Some((request_id, no_rule)), None) = (pending.next(), pending.next()) {
            let answer = if answer == PermState::AlwaysAllowed && no_rule { PermState::Allowed } else { answer };
            self.answer(request_id, answer, cx);
        }
    }

    fn open_modal(&mut self, modal: Modal, picked: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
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
            |item: usize| item.checked_sub(1).is_some_and(|ti| agent_tasks::stacked(&self.tasks, self.turn).contains(&ti));
        let path = match picked {
            Some(item) if modal == Modal::Graph && stacked(item) => vec![STACK_ITEM, item],
            picked => picked.into_iter().collect(),
        };
        self.drill = Some(agent_graph::Drill::new(modal == Modal::Graph, &path, cx.entity_id()));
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
    fn node_of(&self, task: usize) -> Option<usize> {
        self.tasks.get(task).filter(|t| !t.is_command()).map(|_| task + 1)
    }

    /// The task a tool-call entry started, when it is a subagent.
    fn subagent_at(&self, ix: usize) -> Option<usize> {
        self.tasks.iter().position(|t| {
            t.info.task_type == "local_agent" && t.started_by().and_then(|id| self.tools.get(id)) == Some(&ix)
        })
    }

    /// Shown in the main transcript: the main thread, and every request that
    /// waits for the user, whoever asked (a hidden one would block its subagent).
    fn in_main(&self, ix: usize) -> bool {
        let e = &self.entries[ix];
        e.parent.is_none() || matches!(e.kind, EntryKind::Permission { .. } | EntryKind::Questions { .. })
    }

    /// Plays the modal out, then drops it (unless it was reopened meanwhile).
    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn render_node_transcript(&self, node: usize, cx: &mut Context<Self>) -> AnyElement {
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
    fn render_stack(&self, drill: &agent_graph::Drill) -> AnyElement {
        let cards: Vec<AnyElement> = agent_tasks::stacked(&self.tasks, self.turn)
            .into_iter()
            .map(|ti| agent_graph::Node { item: ti + 1, ..self.task_node(&self.tasks[ti]) })
            .map(|node| agent_graph::page_card(&node, drill, self.theme))
            .collect();
        let grid = (!cards.is_empty()).then(|| div().flex().flex_wrap().gap(px(space::S16)).children(cards).into_any_element());
        self.page(ElementId::Name("graph-stack".into()), grid.into_iter().collect())
    }

    /// A background command's output, the page its row drills into.
    fn render_command_output(&self, ti: usize) -> AnyElement {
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
    fn graph_nodes(&self) -> Vec<agent_graph::Node> {
        use agent_graph::{Node, NodeState};
        let title = self.entries.iter().find_map(|e| match &e.kind {
            EntryKind::User(text, _) => Some(SharedString::from(truncate(text, 60))),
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
        let stacked = agent_tasks::stacked(&self.tasks, self.turn);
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
    fn stack_node(&self, stacked: &[usize]) -> agent_graph::Node {
        use agent_graph::NodeState;
        let failed = agent_tasks::failed(&self.tasks, stacked);
        let titles: Vec<&str> = stacked.iter().take(STACK_TITLES).map(|&ti| self.tasks[ti].info.description.as_str()).collect();
        agent_graph::Node {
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
    fn task_node(&self, task: &Task) -> agent_graph::Node {
        use agent_graph::NodeState;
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
        agent_graph::Node {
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
            async move { agent_graph::layout(&parents) }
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
    fn render_commands(&self, drill: &agent_graph::Drill, cx: &mut Context<Self>) -> AnyElement {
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
                .rounded(px(t.style.row_radius))
                .bg(t.card)
                .border_1()
                .border_color(t.hairline)
                .cursor_pointer()
                .hover(|d| d.bg(t.card_hover))
                .on_click(cx.listener(move |_, _, _, cx| {
                    open.open(ti);
                    cx.notify();
                }))
                .child(drill.card(ti))
                .child(agent_graph::status_dot(self.task_node(task).state.color(t), running, ti as u64))
                .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(task.info.description.clone()))
                .child(div().flex_none().text_color(t.text_faint).child(state))
                .when(running, |d| {
                    d.child(
                        div()
                            .id(ElementId::NamedInteger("stop-command".into(), ti as u64))
                            .px(px(space::S6))
                            .rounded(px(t.style.small_radius))
                            .text_color(t.text_faint)
                            .hover(|d| d.bg(t.card_hover).text_color(t.text))
                            .font_family(t.style.font_label)
                            .child(t.style.label("Stop").into_owned())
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
    fn render_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        use agent_graph::{Root, View};
        let which = self.modal?;
        let drill = self.drill.clone()?;
        let t = self.theme;
        let this = cx.entity().downgrade();
        let close: agent_graph::OnClose = Rc::new(move |window, cx| {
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
                // A stacked subagent is not in the graph.
                let crumb = match view {
                    View::Item(item) => nodes.iter().find(|n| n.item == item).map(|n| n.title.clone()).or_else(|| {
                        item.checked_sub(1).and_then(|ti| self.tasks.get(ti)).map(|t| t.info.description.clone().into())
                    }),
                    View::Root => None,
                };
                let root = Root::Graph { nodes: &nodes, layout, note };
                Some(agent_graph::modal("agent-graph", "Agents", crumb, &drill, root, pages, closing, &focus, t, close, window))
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
                    View::Item(ti) => self.tasks.get(ti).map(|task| SharedString::from(task.info.description.clone())),
                    View::Root => None,
                };
                let root = Root::Page(self.render_commands(&drill, cx));
                Some(agent_graph::modal("commands-modal", "Commands", crumb, &drill, root, pages, closing, &focus, t, close, window))
            }
        }
    }

    /// Ask → Auto → Plan → Ask. Before the session starts, the choice is what it starts in.
    fn cycle_mode(&mut self, cx: &mut Context<Self>) {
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
    fn cycle_effort(&mut self, cx: &mut Context<Self>) {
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

    fn stop_task(&mut self, task_id: String, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            let _ = s.stop_task(&task_id);
        }
        cx.notify();
    }

    fn on_event(&mut self, event: AgentEvent, cx: &mut Context<Self>) {
        // What the main thread is up to; a subagent's work shows in its own entries.
        let doing: Option<SharedString> = match &event {
            AgentEvent::TextDelta { parent: None, .. } => Some("Writing".into()),
            AgentEvent::ToolCall { name, parent: None, .. } if name != "ToolSearch" => {
                Some(format!("Running {}", tool_label(name)).into())
            }
            AgentEvent::Text { parent: None, .. }
            | AgentEvent::Thinking { parent: None }
            | AgentEvent::ToolResult { parent: None, .. }
            | AgentEvent::Status(None) => Some(THINKING.into()),
            AgentEvent::Status(Some(s)) => Some(capitalize(s).into()),
            _ => None,
        };
        if let Some(doing) = doing {
            self.activity = doing;
            // Background work can start a turn on its own; a status can come between turns.
            if !self.busy && !matches!(event, AgentEvent::Status(_)) {
                self.set_busy(cx);
            }
        }
        match event {
            AgentEvent::SessionInfo(info) => {
                let first = self.session_id.is_none();
                if first {
                    cx.emit(AgentViewEvent::Session(self.backend.key(&info.session_id)));
                }
                self.session_id = Some(info.session_id);
                self.model = Some(info.model.into());
                if self.replaying {
                    self.finish_replay(cx);
                }
                self.sync_efforts(cx);
                if !info.permission_mode.is_empty() {
                    self.mode = Some(info.permission_mode);
                }
                if first && let Some(s) = &self.session {
                    let _ = s.request_usage();
                }
            }
            AgentEvent::Text { text, parent } => {
                let full = text.trim().to_string();
                match self.streaming.remove(&parent) {
                    // The whole block, as streamed: keep the reveal going.
                    Some(ix) => {
                        if let EntryKind::Assistant { text, doc, .. } = &mut self.entries[ix].kind {
                            *doc = md::parse(&full);
                            *text = full;
                        }
                    }
                    None => {
                        self.push(parent, reply(full));
                    }
                }
            }
            AgentEvent::TextDelta { text, parent } => match self.streaming.get(&parent) {
                Some(&ix) => {
                    if let EntryKind::Assistant { text: shown, doc, .. } = &mut self.entries[ix].kind {
                        shown.push_str(&text);
                        *doc = md::parse(shown);
                    }
                }
                None => {
                    let text = text.trim_start().to_string();
                    if !text.is_empty() {
                        let ix = self.push(parent.clone(), reply(text));
                        self.streaming.insert(parent, ix);
                    }
                }
            },
            AgentEvent::Thinking { .. } => {}
            // Claude loading Yaat's tools: plumbing, not work.
            AgentEvent::ToolCall { name, .. } if name == "ToolSearch" => {}
            AgentEvent::ToolCall { id, name, input, parent } => {
                let summary = tool_summary(&name, &input, &self.root);
                let ix = self.push(
                    parent,
                    EntryKind::Tool { name: tool_label(&name).into(), summary: summary.into(), state: ToolState::Running, output: None },
                );
                self.tools.insert(id, ix);
            }
            AgentEvent::ToolResult { tool_use_id, output, is_error, .. } => {
                if let Some(&ix) = self.tools.get(&tool_use_id)
                    && let EntryKind::Tool { state, output: out, .. } = &mut self.entries[ix].kind
                {
                    *state = if is_error { ToolState::Failed } else { ToolState::Done };
                    let root = format!("{}/", self.root.display());
                    let first = output.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().replace(&root, "");
                    *out = (!first.is_empty()).then(|| truncate(&first, 160).into());
                }
            }
            AgentEvent::PermissionRequest(p) if p.tool_name == "AskUserQuestion" => {
                let questions = ask::parse(&p.input);
                let others = questions.iter().map(|_| None).collect();
                let focus = cx.focus_handle();
                self.ask_focus = Some(focus.clone());
                let ix = self.push(
                    p.agent_id.clone(),
                    EntryKind::Questions {
                        request_id: p.request_id.clone(),
                        input: p.input,
                        questions,
                        others,
                        cursor: ask::Cursor::default(),
                        focus,
                        state: PermState::Pending,
                    },
                );
                self.permissions.insert(p.request_id, ix);
            }
            AgentEvent::PermissionRequest(p) => {
                let summary = tool_summary(&p.tool_name, &p.input, &self.root);
                let ix = self.push(
                    p.agent_id.clone(),
                    EntryKind::Permission {
                        request_id: p.request_id.clone(),
                        tool: tool_label(&p.tool_name).into(),
                        summary: summary.into(),
                        always: p.always.join(", ").into(),
                        state: PermState::Pending,
                    },
                );
                self.permissions.insert(p.request_id, ix);
            }
            AgentEvent::PermissionCancelled { request_id } => {
                if let Some(&ix) = self.permissions.get(&request_id)
                    && let EntryKind::Permission { state, .. } | EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
                    && *state == PermState::Pending
                {
                    *state = PermState::Withdrawn;
                }
            }
            AgentEvent::FileEdited(edit) => {
                let (added, removed) = line_delta(edit.before.as_deref().unwrap_or(""), &edit.after);
                let path = edit.path.strip_prefix(&self.root).unwrap_or(&edit.path).display().to_string();
                self.push(None, EntryKind::Edit { path: path.into(), added, removed });
                if let Some(id) = &self.session_id {
                    cx.emit(AgentViewEvent::FileEdited { session: self.backend.key(id), edit });
                }
            }
            AgentEvent::TurnFinished(r) => {
                self.busy = false;
                self.streaming.clear();
                self.cost_usd = r.total_cost_usd;
                if r.is_error {
                    self.push(None, EntryKind::Notice(format!("The turn ended with {}", r.subtype).into()));
                }
                if let Some(s) = &self.session {
                    let _ = s.request_context_usage();
                }
            }
            // A finished subagent resumed (SendMessage) starts again under its task id.
            AgentEvent::TaskStarted(s) => {
                agent_tasks::started(&mut self.tasks, s, self.turn);
            }
            AgentEvent::TaskProgress(p) => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.info.task_id == p.task_id) {
                    t.progress(p);
                }
            }
            AgentEvent::TaskFinished(f) => {
                if f.status != "completed" {
                    self.push(None, EntryKind::Notice(format!("A background task {}", f.status).into()));
                }
                if let Some(t) = self.tasks.iter_mut().find(|t| t.info.task_id == f.task_id) {
                    t.finish(&f);
                    // A subagent's output file is its transcript, already shown from its messages.
                    if t.is_command() {
                        t.output = f.output_file.map(|path| match std::fs::read_to_string(&path) {
                            // The last lines: a long build log stays cheap to draw.
                            Ok(s) => {
                                let lines: Vec<&str> = s.lines().collect();
                                lines[lines.len().saturating_sub(400)..].join("\n")
                            }
                            Err(e) => format!("Cannot read {}: {e}", path.display()),
                        });
                    }
                }
            }
            AgentEvent::BackgroundTasks(tasks) => self.background = tasks,
            AgentEvent::RateLimits(l) => cx.set_global(AccountLimits(l)),
            AgentEvent::PlanUsage(u) => {
                // Fill the gauges before the first push arrives.
                let mut limits = cx.try_global::<AccountLimits>().map(|l| l.0.clone()).unwrap_or_default();
                for l in u.limits {
                    let w = Some(yaat_agent::LimitWindow { utilization: l.percent / 100., resets_at: None, status: l.severity });
                    match l.kind.as_str() {
                        "session" if limits.five_hour.is_none() => limits.five_hour = w,
                        "weekly_all" if limits.seven_day.is_none() => limits.seven_day = w,
                        _ => {}
                    }
                }
                cx.set_global(AccountLimits(limits));
            }
            AgentEvent::Usage { usage, parent: None } => {
                if let Some(ttl_1h) = usage.ttl_1h {
                    self.cache_ttl = if ttl_1h { Duration::from_secs(3600) } else { CACHE_TTL_DEFAULT };
                }
                self.last_usage = Some(usage);
                self.last_request = Some(Instant::now());
                self.watch_cache(cx);
            }
            AgentEvent::Usage { .. } => {}
            AgentEvent::Compacted { trigger, pre_tokens } => {
                self.compactions += 1;
                let how = if trigger == "manual" { "Compacted" } else { "Auto-compacted" };
                self.push(None, EntryKind::Notice(format!("{how} the conversation ({}k tokens before)", pre_tokens / 1000).into()));
            }
            AgentEvent::Commands(c) => cx.set_global(SlashCommands(c)),
            AgentEvent::ContextUsage { percent, .. } => self.context_percent = Some(percent),
            AgentEvent::PermissionMode(m) => self.mode = Some(m),
            AgentEvent::Effort(e) => self.effort = Some(e),
            AgentEvent::UserPrompt(text) => self.replayed_prompt(text, cx),
            AgentEvent::Model(m) => {
                self.model = Some(m.into());
                self.sync_efforts(cx);
            }
            AgentEvent::Status(_) | AgentEvent::Log(_) | AgentEvent::Other(_) => {}
            AgentEvent::Exited { code } => {
                self.busy = false;
                self.streaming.clear();
                self.background.clear();
                self.session = None;
                self.session_id = None;
                let msg = match code {
                    Some(0) | None => "The session ended. A new prompt starts a new one.".to_string(),
                    Some(c) => format!(
                        "{} exited with code {c}. A new prompt starts a new session.",
                        if self.backend == Backend::Claude { "Claude Code" } else { self.backend.name() }
                    ),
                };
                self.push(None, EntryKind::Notice(msg.into()));
            }
        }
        self.measure = true;
        cx.notify();
    }

    /// The send/stop button stops: a turn runs and there is nothing to send
    /// (with something typed, it sends, and the prompt queues).
    fn stops(&self) -> bool {
        self.busy && self.prompt_empty && self.attachments.is_empty()
    }

    /// Advances replies' reveals and glides the transcript toward its end.
    fn animate(&mut self, window: &mut Window, cx: &App) {
        let now = Instant::now();
        let dt = self.last_frame.map_or(1. / 60., |t| (now - t).as_secs_f32().min(0.05));
        let reduce = cx.reduce_motion();
        let mut moving = false;
        self.morph.target = if self.stops() { 1. } else { 0. };
        if reduce {
            self.morph.snap();
        } else {
            moving |= self.morph.tick(dt, MORPH_TAU);
        }
        for e in &mut self.entries {
            if let EntryKind::Assistant { text, reveal, .. } = &mut e.kind {
                if reduce {
                    reveal.finish(text.len());
                } else {
                    moving |= reveal.advance(text.len(), dt);
                }
            }
        }
        // A selection dragged past the top or bottom scrolls toward it.
        let dragged = self.select.edge_scroll(&mut self.scroll, window);
        if dragged < 0. {
            self.follow = false;
        } else if dragged > 0. && self.near_bottom() {
            self.follow = true;
        }
        // The same glide as every other view; following keeps its target at the end.
        self.scroll.scroll.set_max(self.scroll.max());
        // Dragging the bar leaves the end; letting go at it follows it again.
        if self.scroll.dragging() {
            self.follow = false;
        } else if !self.follow && self.near_bottom() && self.scroll.max() > 0. && self.busy {
            self.follow = true;
        }
        if self.follow && self.scroll.scroll.target() != self.scroll.max() {
            self.scroll.scroll.glide_to(self.scroll.max(), now);
        }
        self.scroll.tick(window, cx);
        if moving || std::mem::take(&mut self.measure) {
            self.last_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.last_frame = None;
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mode = div()
            .id("permission-mode")
            .px(px(space::S6))
            .rounded(px(t.style.small_radius))
            .cursor_pointer()
            .bg(t.card)
            .hover(|d| d.bg(t.card_hover))
            .text_color(if self.mode.as_deref() == Some("default") { t.text_muted } else { t.text })
            .child(self.mode.as_deref().map_or_else(|| format!("{}'s default", self.backend.name()), mode_label))
            .on_click(cx.listener(|this, _, _, cx| this.cycle_mode(cx)));
        // A slider of the five levels: filled up to the one in use; click or drag along it.
        let at = self.effort.as_deref().and_then(|e| self.efforts.iter().position(|x| x == e));
        let stops = self.efforts.iter().cloned().enumerate().map(|(i, level)| {
            let fill = if at.is_some_and(|a| i <= a) { t.accent } else { t.card };
            div()
                .id(("effort-stop", i))
                .py(px(space::S4))
                .cursor_pointer()
                .child(div().w(px(EFFORT_STOP_W)).h(px(GAUGE_H)).rounded_full().bg(fill))
                .on_mouse_down(gpui::MouseButton::Left, {
                    let level = level.clone();
                    cx.listener(move |this, _, _, cx| this.set_effort(&level, cx))
                })
                .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                    if e.pressed_button == Some(gpui::MouseButton::Left) {
                        this.set_effort(&level, cx);
                    }
                }))
        });
        let effort = div()
            .id("thinking-effort")
            .flex()
            .items_center()
            .gap(px(space::S4))
            .child(div().text_color(t.text_faint).child("Effort"))
            .child(div().flex().items_center().gap(px(EFFORT_STOP_GAP)).children(stops))
            // Unknown until the session starts and reports the level its settings chose.
            .child(div().text_color(t.text_muted).child(self.effort.as_deref().map_or("Default".into(), effort_label)));
        // "Agents · 1/3 running": subagents and background commands, each opening its modal.
        let button = |id: &'static str, name: &str, commands: bool, modal: Modal| {
            let tasks = self.tasks.iter().filter(|t| t.is_command() == commands);
            let (n, running) = tasks.fold((0, 0), |(n, r), t| (n + 1, r + usize::from(t.status == TaskStatus::Running)));
            div()
                .id(id)
                .px(px(space::S6))
                .rounded(px(t.style.small_radius))
                .cursor_pointer()
                .bg(t.card)
                .hover(|d| d.bg(t.card_hover))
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
                        div()
                            .id("model")
                            .px(px(space::S6))
                            .rounded(px(t.style.small_radius))
                            .cursor_pointer()
                            .hover(|d| d.bg(t.card_hover))
                            .text_color(t.text_muted)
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
            .child(gauge(t, "Context", self.context_percent))
    }

    /// A run of tool calls between replies, as one quiet line: what runs now,
    /// or how many steps ran. Clicking it lists them. The replies are the
    /// conversation; the steps are how the agent got there.
    /// Shown in full, each step's name, summary and output are selectable `pieces`.
    fn render_steps(&self, steps: &[usize], pieces: Option<&Pieces>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = self.entries[steps[0]].id;
        let open = self.expanded.contains(&id);
        let tools: Vec<_> = steps
            .iter()
            .filter_map(|&ix| match &self.entries[ix].kind {
                EntryKind::Tool { name, summary, state, output } => Some((name, summary, *state, output)),
                _ => None,
            })
            .collect();
        let dot = |state: ToolState| {
            div().flex_none().size(px(metrics::DOT)).rounded_full().bg(match state {
                ToolState::Running => t.accent,
                ToolState::Done => t.text_faint,
                ToolState::Failed => t.warning,
            })
        };
        let running = tools.iter().rev().find(|x| x.2 == ToolState::Running);
        let failed = tools.iter().any(|x| x.2 == ToolState::Failed);
        let (state, label, detail): (ToolState, String, String) = match running {
            Some((name, summary, ..)) => (ToolState::Running, name.to_string(), summary.to_string()),
            None => {
                let mut names: Vec<&str> = Vec::new();
                for (name, ..) in &tools {
                    if !names.contains(&name.as_ref()) {
                        names.push(name);
                    }
                }
                let n = tools.len();
                let state = if failed { ToolState::Failed } else { ToolState::Done };
                (state, format!("{n} step{}", if n == 1 { "" } else { "s" }), names.join(", "))
            }
        };
        // `pieces`: the row's text selects (the steps shown in full; the run's own row is a button).
        let row = |state, name: String, summary: String, pieces: Option<&Pieces>| {
            div()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .min_w_0()
                .child(dot(state))
                .child(div().flex_none().text_color(t.text_muted).child(selectable_text(pieces, name, Break::Block)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(t.style.font_code)
                        .text_color(t.text_faint)
                        .child(selectable_text(pieces, summary, Break::Cell)),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(space::S4))
            .text_size(px(fonts::SECONDARY))
            .child(
                row(state, label, detail, None)
                    .id(ElementId::NamedInteger("steps".into(), id))
                    .px(px(space::S6))
                    .py(px(space::S4))
                    .mx(px(-space::S6))
                    .rounded(px((t.style.row_radius - 2.).max(0.)))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card))
                    .child(div().flex_1())
                    .child(div().flex_none().text_color(t.text_faint).child(if open { "Hide" } else { "Show" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&id) {
                            this.expanded.insert(id);
                        }
                        this.measure = true;
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(div().flex().flex_col().gap(px(space::S4)).pl(px(metrics::DOT + space::S6)).children(tools.iter().map(|(name, summary, state, output)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(row(*state, name.to_string(), summary.to_string(), pieces))
                        .when_some((*output).clone(), |d, out| {
                            d.child(
                                div()
                                    .pl(px(metrics::DOT + space::S6))
                                    .truncate()
                                    .font_family(t.style.font_code)
                                    .text_color(t.text_faint)
                                    .child(selectable_text(pieces, out, Break::Line)),
                            )
                        })
                })))
            })
            .into_any_element()
    }

    /// The entries `shown` (indices, in order); consecutive tool calls draw as one
    /// run of steps. A subagent's call is its own card (its steps live in its transcript).
    /// `selectable`: the tab's own transcript, whose text selects.
    fn render_transcript(&self, shown: Vec<usize>, selectable: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let step = |ix: usize| matches!(self.entries[ix].kind, EntryKind::Tool { .. }) && self.subagent_at(ix).is_none();
        let mut out = Vec::new();
        let mut i = 0;
        while i < shown.len() {
            let mut end = i + 1;
            if step(shown[i]) {
                while end < shown.len() && step(shown[end]) {
                    end += 1;
                }
            }
            out.push(self.render_entry(shown[i], &shown[i..end], selectable, cx));
            i = end;
        }
        out
    }

    /// One entry; a tool call stands for its run of `steps` (entry indices).
    fn render_entry(&self, ix: usize, steps: &[usize], selectable: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let e = &self.entries[ix];
        let pieces = selectable.then(|| self.select.group(e.id));
        let body: AnyElement = match &e.kind {
            EntryKind::User(text, files) => div()
                .ml(px(space::S24 + space::S8))
                .p(px(metrics::GAP))
                .flex()
                .flex_col()
                .gap(px(space::S6))
                .rounded(px(t.style.row_radius))
                .bg(t.card)
                .text_color(t.text)
                .when(!files.is_empty(), |d| d.child(self.render_files(files.iter().cloned(), None, cx)))
                .when(!text.is_empty(), |d| d.child(selectable_text(pieces.as_ref(), text.clone(), Break::Block)))
                .into_any_element(),
            // Laid out whole, unrevealed text hidden: lines don't reflow as words surface.
            EntryKind::Assistant { text, doc, reveal } => markdown::render(
                &Markdown {
                    src: text,
                    doc,
                    theme: t,
                    size: fonts::BODY,
                    reveal: Some(*reveal),
                    id: format!("reply-{}", e.id).into(),
                    select: pieces.as_ref(),
                },
                cx,
            ),
            EntryKind::Notice(text) => div()
                .text_size(px(fonts::SECONDARY))
                .text_color(t.text_faint)
                .child(selectable_text(pieces.as_ref(), text.clone(), Break::Block))
                .into_any_element(),
            // A subagent's call: one card for all its work, which lives in its transcript.
            EntryKind::Tool { .. } if let Some(ti) = self.subagent_at(ix) => {
                let node = self.task_node(&self.tasks[ti]);
                let dot = node.state.color(t);
                let at = self.node_of(ti);
                div()
                    .id(ElementId::NamedInteger("subagent-card".into(), e.id))
                    .flex()
                    .flex_col()
                    .gap(px(space::S4))
                    .px(px(space::S10))
                    .py(px(space::S8))
                    .rounded(px(t.style.row_radius))
                    .bg(t.card)
                    .border_1()
                    .border_color(t.hairline)
                    .text_size(px(fonts::SECONDARY))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Graph, at, window, cx)))
                    // In the graph's pages, its own page grows out of it.
                    .relative()
                    .children(
                        at.zip(self.drill.as_ref().filter(|_| self.modal == Some(Modal::Graph)))
                            .map(|(node, drill)| drill.card(node)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(dot))
                            .child(line(node.kind).text_color(t.text_faint))
                            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(t.text).child(node.title))
                            .child(div().flex_1())
                            .children(node.stats.map(|s| div().flex_none().text_color(t.text_faint).child(s)))
                            .child(div().flex_none().text_color(t.text_muted).child("Open")),
                    )
                    .children(node.detail.map(|d| {
                        let first = d.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                        div().pl(px(metrics::DOT + space::S6)).truncate().text_color(t.text_muted).child(first)
                    }))
                    .into_any_element()
            }
            EntryKind::Tool { .. } => self.render_steps(steps, pieces.as_ref(), cx),
            EntryKind::Edit { path, added, removed } => div()
                .flex()
                .items_center()
                .gap(px(space::S8))
                .px(px(space::S8))
                .py(px(space::S6))
                .rounded(px(t.style.row_radius))
                .bg(t.accent_fill)
                .text_size(px(fonts::SECONDARY))
                .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).child("Edited"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(t.style.font_code)
                        .text_color(t.text_muted)
                        .child(selectable_text(pieces.as_ref(), path.clone(), Break::Block)),
                )
                .child(div().flex_1())
                .child(div().text_color(t.text_muted).child(format!("+{added} −{removed}")))
                .into_any_element(),
            EntryKind::Questions { questions, others, cursor, focus, state, .. } => {
                let pending = *state == PermState::Pending;
                let complete = questions.iter().all(|q| q.answer().is_some());
                // The keys work, and the cursor shows, while the card has the focus.
                let keyed = pending && self.asking == Some(ix);
                let status = match state {
                    PermState::Pending => None,
                    PermState::Denied => Some("Declined"),
                    PermState::Withdrawn => Some("Withdrawn"),
                    _ => Some("Answered"),
                };
                div()
                    .key_context("AgentQuestions")
                    .track_focus(focus)
                    .flex()
                    .flex_col()
                    .gap(px(space::S16))
                    .p(px(metrics::GAP + space::S2))
                    .min_w_0()
                    .rounded(px(t.style.row_radius))
                    .bg(if pending { t.glass_raised } else { t.card })
                    .border(px(t.style.border_width))
                    .border_color(if keyed { t.accent } else if pending { t.accent_fill_strong } else { t.hairline })
                    .text_size(px(fonts::SECONDARY))
                    // One block per question: its chip, the question, then its options as rows.
                    .children(questions.iter().zip(others).enumerate().map(|(qi, (q, other))| {
                        let title = div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(space::S6))
                            .when(!q.header.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px(px(space::S6))
                                        .rounded(px(t.style.small_radius))
                                        .bg(t.card)
                                        .border(px(t.style.border_width))
                                        .border_color(t.hairline)
                                        .text_size(px(fonts::CAPTION))
                                        .font_family(t.style.font_label)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_muted)
                                        .child(t.style.label(&q.header).into_owned()),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(fonts::BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .child(q.question.clone()),
                            );
                        if !pending {
                            let answer = q.answer().unwrap_or_else(|| "–".into());
                            return div().flex().flex_col().gap(px(space::S4)).child(title).child(div().w_full().text_color(t.text_muted).child(answer));
                        }
                        // The options, then "Other"; with the keys, each numbered.
                        let rows = (0..q.rows()).map(|row| {
                            let (label, description, picked) = match q.options.get(row) {
                                Some((label, description)) => {
                                    let description = (!description.is_empty() && description != label).then(|| description.clone().into());
                                    (label.clone().into(), description, q.picked[row])
                                }
                                None => ("Other".into(), Some("Your own answer".into()), q.other.is_some()),
                            };
                            let at = ask::Cursor { question: qi, row };
                            let state = Choice { multi: q.multi, picked, cursor: keyed && *cursor == at, number: (keyed && row < 5).then_some(row + 1) };
                            let focus = focus.clone();
                            choice_row(&t, format!("q-{}-{qi}-{row}", e.id), state, label, description).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    window.focus(&focus, cx);
                                    this.select(ix, at, window, cx);
                                },
                            ))
                        });
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(space::S10))
                            .child(title)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(space::S4))
                                    .children(rows)
                                    // The free answer, under "Other" and in line with the labels.
                                    .when_some(other.as_ref(), |d, OtherField { editor, .. }| {
                                        d.child(
                                            div()
                                                .ml(px(space::S10 + CHOICE_MARK + space::S10))
                                                .px(px(metrics::GAP))
                                                .rounded(px((t.style.row_radius - 2.).max(0.)))
                                                .bg(t.card)
                                                .border(px(t.style.border_width))
                                                .border_color(t.accent_fill_strong)
                                                .child(editor.clone()),
                                        )
                                    }),
                            )
                    }))
                    .when_some(status, |d, s| d.child(div().text_color(t.text_faint).child(s)))
                    .when(pending, |d| {
                        let answered = questions.iter().filter(|q| q.answer().is_some()).count();
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(space::S6))
                                // Disabled until every question has an answer.
                                .child(
                                    div()
                                        .id(ElementId::NamedInteger("q-submit".into(), e.id))
                                        .flex()
                                        .gap(px(space::S6))
                                        .px(px(space::S12))
                                        .py(px(space::S4))
                                        .rounded(px((t.style.row_radius - 2.).max(0.)))
                                        .bg(if complete { t.accent_fill_strong } else { t.card })
                                        .text_color(if complete { t.text } else { t.text_faint })
                                        .when(complete, |d| {
                                            d.cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| this.send_answers(ix, cx)))
                                        })
                                        .font_family(t.style.font_label)
                                        .child(t.style.label("Submit").into_owned())
                                        .child(div().text_color(t.text_faint).child(registry::pretty_keys(SUBMIT_KEY))),
                                )
                                .child(
                                    div()
                                        .id(ElementId::NamedInteger("q-decline".into(), e.id))
                                        .px(px(space::S12))
                                        .py(px(space::S4))
                                        .rounded(px((t.style.row_radius - 2.).max(0.)))
                                        .cursor_pointer()
                                        .bg(t.card)
                                        .hover(|d| d.bg(t.card_hover))
                                        .text_color(t.text)
                                        .font_family(t.style.font_label)
                                        .child(t.style.label("Decline").into_owned())
                                        .on_click(cx.listener(move |this, _, _, cx| this.decline_questions(ix, cx))),
                                )
                                .when(!complete, |d| {
                                    d.child(
                                        div()
                                            .px(px(space::S6))
                                            .text_size(px(fonts::CAPTION))
                                            .text_color(t.text_faint)
                                            .child(format!("{answered} of {} answered", questions.len())),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            }
            EntryKind::Permission { request_id, tool, summary, always, state } => {
                let pending = *state == PermState::Pending;
                // `key`: its binding in AgentModule, shown as a hint.
                let button = |id: &'static str, label: &'static str, key: &str, primary: bool, answer: PermState| {
                    let request_id = request_id.clone();
                    div()
                        .id(ElementId::NamedInteger(id.into(), e.id))
                        .flex()
                        .gap(px(space::S6))
                        .px(px(space::S12))
                        .py(px(space::S4))
                        .rounded(px((t.style.row_radius - 2.).max(0.)))
                        .cursor_pointer()
                        .bg(if primary { t.accent_fill_strong } else { t.card })
                        .hover(|d| d.bg(if primary { t.accent_fill_strong } else { t.card_hover }))
                        .text_color(t.text)
                        .child(div().font_family(t.style.font_label).child(t.style.label(label).into_owned()))
                        .child(div().text_color(t.text_faint).child(registry::pretty_keys(key)))
                        .on_click(cx.listener(move |this, _, _, cx| this.answer(request_id.clone(), answer, cx)))
                };
                let status = match state {
                    PermState::Pending => None,
                    PermState::Allowed => Some("Allowed"),
                    PermState::AlwaysAllowed => Some("Always allowed"),
                    PermState::Denied => Some("Denied"),
                    PermState::Withdrawn => Some("Withdrawn"),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::S8))
                    .p(px(metrics::GAP))
                    .rounded(px(t.style.row_radius))
                    .bg(if pending { t.glass_raised } else { t.card })
                    .border_1()
                    .border_color(if pending { t.accent_fill_strong } else { t.hairline })
                    .text_size(px(fonts::SECONDARY))
                    .child(
                        div()
                            .flex()
                            .gap(px(space::S6))
                            .child(line(format!("Allow {tool}?")).text_color(t.text).font_weight(FontWeight::MEDIUM))
                            .when_some(status, |d, s| d.child(div().flex_1()).child(div().flex_none().text_color(t.text_faint).child(s))),
                    )
                    .child(
                        div()
                            .font_family(t.style.font_code)
                            .text_color(t.text_muted)
                            .child(selectable_text(pieces.as_ref(), summary.clone(), Break::Block)),
                    )
                    .when(pending, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space::S6))
                                .child(button("allow", "Allow", "alt-y", true, PermState::Allowed))
                                .when(!always.is_empty(), |d| d.child(button("always", "Always", "alt-a", false, PermState::AlwaysAllowed)))
                                .child(button("deny", "Deny", "alt-n", false, PermState::Denied))
                                // What "Always" saves.
                                .when(!always.is_empty(), |d| {
                                    d.child(div().min_w_0().truncate().font_family(t.style.font_code).text_color(t.text_faint).child(always.clone()))
                                }),
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .when(e.parent.is_some(), |d| d.ml(px(space::S10)).pl(px(space::S10)).border_l_1().border_color(t.hairline))
            .child(body)
            .with_animation(
                ElementId::NamedInteger("entry-in".into(), e.id),
                Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()),
                |d, p| d.opacity(p).mt(px(space::S4 * (1. - p))),
            )
            .into_any_element()
    }

    /// While a turn runs: what the agent is doing and for how long, under the last entry.
    fn render_activity(&self) -> Option<impl IntoElement> {
        if !self.busy {
            return None;
        }
        let t = self.theme;
        let waiting = self.entries.iter().any(|e| matches!(e.kind, EntryKind::Permission { state: PermState::Pending, .. }));
        let label = if waiting { "Waiting for you".into() } else { self.activity.clone() };
        let secs = self.busy_since.map_or(0, |s| s.elapsed().as_secs());
        let elapsed = if secs < 60 { format!("{secs}s") } else { format!("{}m {:02}s", secs / 60, secs % 60) };
        const DOT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 6 6"><circle cx="3" cy="3" r="3"/></svg>"#;
        let dot = gpui::svg().data(DOT).flex_none().size(px(metrics::DOT)).text_color(if waiting { t.warning } else { t.accent });
        // Working breathes; waiting on the user holds still. The breath runs in the
        // GPU scene (drawn once, then only moved): no view re-renders for it.
        let dot = if waiting {
            dot
        } else {
            dot.with_timed_transformation(
                gpui::TimedTransformation::new(std::time::Duration::from_millis(1400))
                    .from(gpui::Transformation::alpha(0.3))
                    .to(gpui::Transformation::alpha(1.))
                    .with_alpha_easing(gpui::Easing::EaseInOut)
                    .alternate()
                    .with_max_fps(30.),
            )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .text_size(px(fonts::SECONDARY))
                .child(dot)
                .child(line(label).text_color(t.text_muted))
                .child(div().flex_none().text_color(t.text_faint).child(elapsed)),
        )
    }

    fn render_tasks(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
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
                            div()
                                .id(ElementId::NamedInteger("stop-task".into(), i as u64))
                                .px(px(space::S6))
                                .rounded(px(t.style.small_radius))
                                .cursor_pointer()
                                .text_color(t.text_faint)
                                .hover(|d| d.bg(t.card_hover).text_color(t.text))
                                .font_family(t.style.font_label)
                                .child(t.style.label("Stop").into_owned())
                                .on_click(cx.listener(move |this, _, _, cx| this.stop_task(id.clone(), cx))),
                        )
                })),
        )
    }

    /// File chips: a prompt's attachments (removable), or the files a sent one carried.
    fn render_files(&self, names: impl Iterator<Item = SharedString>, removable: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div().flex().flex_wrap().gap(px(space::S4)).text_size(px(fonts::SECONDARY)).children(names.enumerate().map(|(i, name)| {
            // A chip wider than the row shortens its name rather than spilling out.
            div()
                .flex()
                .items_center()
                .max_w_full()
                .min_w_0()
                .gap(px(space::S6))
                .px(px(space::S8))
                .py(px(space::S2))
                .rounded(px((t.style.row_radius - 2.).max(0.)))
                .bg(t.accent_fill)
                .text_color(t.text_muted)
                .child(line(name))
                .when_some(removable, |d, id| {
                    d.child(
                        div()
                            .id(ElementId::NamedInteger(SharedString::from(id.to_string()), i as u64))
                            .flex_none()
                            .cursor_pointer()
                            .text_color(t.text_faint)
                            .hover(|d| d.text_color(t.text))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.attachments.len() {
                                    this.attachments.remove(i);
                                }
                                cx.notify();
                            })),
                    )
                })
        }))
    }

    fn render_input(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let focused = self.prompt.read(cx).focus_handle().is_focused(window);
        let files: Vec<SharedString> = self.attachments.iter().map(|a| a.name.clone().into()).collect();
        div()
            .flex_none()
            .m(px(metrics::GAP))
            .flex()
            .flex_col()
            .children(self.render_completions(cx))
            .child(
                div()
                    .id("prompt-box")
                    .min_w_0()
                    .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                        let m = &e.keystroke.modifiers;
                        if !(m.control || m.alt || m.shift || m.platform) && this.on_prompt_key(&e.keystroke.key, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .px(px(metrics::GAP))
                    .rounded(px(t.style.row_radius))
                    .bg(t.card)
                    .border(px(t.style.border_width))
                    .border_color(if focused { t.accent_fill_strong } else { t.hairline })
                    // Files dropped from a file manager attach like pasted ones.
                    .drag_over::<ExternalPaths>(move |d, _, _, _| d.border_color(t.accent))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths(), cx)))
                    .when(!files.is_empty(), |d| d.child(div().pt(px(space::S8)).child(self.render_files(files.into_iter(), Some("unattach"), cx))))
                    .child(self.prompt.clone())
                    // Attach on the left; stop (while a turn runs) and send on the right.
                    // Sending during a turn queues the prompt; stop interrupts the turn.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space::S4))
                            .pb(px(space::S6))
                            .child(
                                icon_button("attach", ATTACH, t.text_muted, t.style.row_h)
                                    .hover(|d| d.bg(t.card_hover))
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .id("send-stop")
                                    .flex_none()
                                    .size(px(t.style.row_h))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .bg(t.accent_fill_strong)
                                    .child(send_stop_icon(self.morph.value, 15., t.text))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.stops() { this.stop(cx) } else { this.submit(cx) }
                                    })),
                            ),
                    ),
            )
    }

    /// The completions for the slash command being typed.
    fn completions<'a>(&self, cx: &'a App) -> Vec<&'a SlashCommand> {
        match (&self.slash_query, cx.try_global::<SlashCommands>()) {
            (Some(q), Some(c)) => matching(&c.0, q),
            _ => Vec::new(),
        }
    }

    /// Replaces the prompt's text, the caret at its end.
    fn set_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        self.prompt.update(cx, |p, cx| {
            p.clear(cx);
            p.insert(text, cx);
        });
    }

    fn accept_completion(&mut self, name: &str, cx: &mut Context<Self>) {
        self.set_prompt(&format!("/{name} "), cx);
    }

    /// The prompts this tab sent, oldest first.
    fn sent_prompts(&self) -> Vec<SharedString> {
        self.entries
            .iter()
            .filter_map(|e| match &e.kind {
                EntryKind::User(text, _) if e.parent.is_none() && !text.is_empty() => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Keys the prompt box takes before its text field: the completion list's
    /// Up, Down, Tab, Enter and Escape; else Up and Down through the prompts
    /// sent, while the field is empty or shows one of them unchanged.
    fn on_prompt_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let names: Vec<String> = self.completions(cx).iter().map(|c| c.name.clone()).collect();
        if !names.is_empty() {
            match key {
                "up" => self.slash_selected = self.slash_selected.checked_sub(1).unwrap_or(names.len() - 1),
                "down" => self.slash_selected = (self.slash_selected + 1) % names.len(),
                "tab" | "enter" => {
                    let name = names[self.slash_selected.min(names.len() - 1)].clone();
                    self.accept_completion(&name, cx);
                }
                "escape" => self.slash_query = None,
                _ => return false,
            }
            cx.notify();
            return true;
        }
        if key != "up" && key != "down" {
            return false;
        }
        let prompts = self.sent_prompts();
        let text = self.prompt.read(cx).text(cx);
        // Edited since recalled: the arrows move the caret again.
        let at = self.recalled.filter(|&i| prompts.get(i).is_some_and(|p| **p == text));
        if at.is_none() && !text.trim().is_empty() {
            return false;
        }
        let Some(next) = recall_step(prompts.len(), at, key == "up") else { return at.is_some() };
        self.recalled = next;
        let shown = next.map_or(SharedString::default(), |i| prompts[i].clone());
        self.set_prompt(&shown, cx);
        true
    }

    /// The completion list, above the prompt box.
    fn render_completions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.theme;
        let commands = self.completions(cx);
        if commands.is_empty() {
            return None;
        }
        let selected = self.slash_selected.min(commands.len() - 1);
        let rows: Vec<_> = commands
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let name = c.name.clone();
                div()
                    .id(ElementId::NamedInteger("slash".into(), i as u64))
                    .flex()
                    .items_center()
                    .gap(px(t.style.row_inset * 2.))
                    .h(px(t.style.row_h))
                    .px(px(t.style.row_inset * 2.))
                    .rounded(px((t.style.raised_radius - t.style.row_inset).max(0.)))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover))
                    .when(i == selected, |d| d.bg(t.accent_fill))
                    .child(div().flex_none().text_color(t.text).child(format!("/{}", c.name)))
                    .when(!c.argument_hint.is_empty(), |d| {
                        d.child(line(c.argument_hint.clone()).text_color(t.text_faint))
                    })
                    .child(div().flex_1().min_w_0().truncate().text_color(t.text_muted).child(c.description.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.accept_completion(&name, cx)))
            })
            .collect();
        Some(
            div()
                // Apart from the prompt box even where panels lie flush.
                .mb(px(t.style.panel_gap.max(space::S6)))
                .p(px(t.style.row_inset))
                .flex()
                .flex_col()
                .rounded(px(t.style.raised_radius))
                .bg(t.glass_raised)
                .border(px(t.style.border_width))
                .border_color(t.hairline)
                .shadow(shadows(&t, t.style.raised_shadow, ShadowSize::Raised))
                .text_size(px(fonts::SECONDARY))
                .children(rows),
        )
    }

    /// The attach button: files from a picker, attached like dropped ones.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.attach_paths(&paths, cx)).ok();
            }
        })
        .detach();
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        self.animate(window, cx);
        if let Some(focus) = self.ask_focus.take() {
            let prompt = self.prompt.read(cx);
            if prompt.focus_handle().is_focused(window) && prompt.text(cx).is_empty() {
                window.focus(&focus, cx);
            }
        }
        self.asking = self.entries.iter().position(|e| matches!(&e.kind, EntryKind::Questions { focus, .. } if focus.is_focused(window)));
        // An answered (declined, withdrawn) card hands the keys back to the prompt.
        if let Some(ix) = self.asking
            && !matches!(self.entries[ix].kind, EntryKind::Questions { state: PermState::Pending, .. })
        {
            window.focus(&self.prompt.read(cx).focus_handle(), cx);
            self.asking = None;
        }
        let t = self.theme;
        self.select.begin_frame(self.scroll.scroll.offset(), self.scroll.view_height(), window, cx);
        let shown = (0..self.entries.len()).filter(|&ix| self.in_main(ix)).collect();
        let entries = self.render_transcript(shown, true, cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            .key_context("Agent")
            .child(self.render_header(cx))
            .child(
                self.scroll
                    .render(
                        "transcript",
                        window,
                        div()
                            .px(px(metrics::GAP * 1.5))
                            .py(px(metrics::GAP))
                            .flex()
                            .flex_col()
                            .gap(px(space::S10))
                            .when(entries.is_empty(), |d| {
                                d.child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child(
                                    format!(
                                        "{} works in this project. Its edits show in the editor as changes to keep or revert.",
                                        if self.backend == Backend::Claude { "Claude Code" } else { self.backend.name() }
                                    ),
                                ))
                            })
                            .children(entries)
                            .children(self.render_activity()),
                    )
                    .child(self.select.mouse_layer(cx.entity_id()))
                    .key_context(self.select.key_context())
                    .track_focus(&self.select.focus_handle())
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                        // Up leaves the end; reaching it again follows it.
                        if this.scroll.wheel(e) < 0. {
                            this.follow = false;
                        } else if this.near_bottom() {
                            this.follow = true;
                        }
                        cx.notify();
                    }))
                    .flex_1()
                    .min_h_0(),
            )
            .children(self.render_tasks(cx))
            .child(self.render_input(window, cx))
            .children(self.render_modal(window, cx))
            .child(self.picker.menu.clone())
    }
}

/// `text` as a selectable piece when the transcript selects, else as it is.
fn selectable_text(pieces: Option<&Pieces>, text: impl Into<SharedString>, brk: Break) -> AnyElement {
    match pieces {
        Some(p) => p.text(text, brk),
        None => text.into().into_any_element(),
    }
}

fn tool_label(name: &str) -> String {
    match name {
        "mcp__yaat__edit_file" => "Edit".into(),
        "mcp__yaat__write_file" => "Write".into(),
        n => n.strip_prefix("mcp__").map(|r| r.replace("__", " ")).unwrap_or_else(|| n.to_string()),
    }
}

/// The one line that says what a tool call does.
fn tool_summary(name: &str, input: &Value, root: &std::path::Path) -> String {
    let field = |k: &str| input[k].as_str().map(str::to_string);
    let rel = |p: String| p.strip_prefix(&format!("{}/", root.display())).map(str::to_string).unwrap_or(p);
    let s = match name {
        "Bash" => field("command"),
        "Agent" | "Task" => field("description"),
        "Grep" | "Glob" => field("pattern"),
        "WebFetch" => field("url"),
        "WebSearch" => field("query"),
        _ => field("file_path").map(rel),
    }
    .or_else(|| input.as_object().and_then(|o| o.values().find_map(|v| v.as_str().map(str::to_string))))
    .unwrap_or_default();
    truncate(s.lines().next().unwrap_or(""), 200)
}

const THINKING: &str = "Thinking";

/// A file as an attachment: images and PDFs as themselves, text as text.
/// None for folders, other binaries and files past the API's sizes: those go
/// in the prompt as a path the agent can read.
fn load_attachment(path: &std::path::Path) -> Option<Attachment> {
    const MB: u64 = 1 << 20;
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let image = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    };
    let limit = if image.is_some() { 5 * MB } else if ext == "pdf" { 32 * MB } else { MB / 2 };
    if meta.len() > limit {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let content = match image {
        Some(media_type) => AttachmentContent::Image { media_type: media_type.into(), data },
        None if ext == "pdf" => AttachmentContent::Pdf(data),
        None => AttachmentContent::Text(String::from_utf8(data).ok()?),
    };
    Some(Attachment { name: path.file_name()?.to_string_lossy().into_owned(), content })
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() }
}

fn line_delta(before: &str, after: &str) -> (usize, usize) {
    let diff = similar::TextDiff::from_lines(before, after);
    let (mut added, mut removed) = (0, 0);
    for c in diff.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_prefix_first() {
        let cmd = |n: &str| SlashCommand { name: n.into(), ..Default::default() };
        let all = [cmd("review"), cmd("code-review:code-review"), cmd("compact"), cmd("Context")];
        let names = |q| matching(&all, q).iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("co"), ["Context", "code-review:code-review", "compact"]);
        assert_eq!(names("review"), ["review", "code-review:code-review"]);
        assert_eq!(names("").len(), 4);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn question_keys_leave_text_fields_alone() {
        use gpui::{KeyBindingContextPredicate, KeyContext};
        let p = KeyBindingContextPredicate::parse("AgentQuestions && !TextEdit").unwrap();
        let cx = |s: &str| KeyContext::parse(s).unwrap();
        assert!(p.depth_of(&[cx("Agent"), cx("AgentQuestions")]).is_some());
        assert!(p.depth_of(&[cx("Agent"), cx("AgentQuestions"), cx("TextEdit")]).is_none(), "an Other field");
    }

    #[test]
    fn recall_walks_like_a_shell() {
        assert_eq!(recall_step(0, None, true), None, "nothing sent");
        assert_eq!(recall_step(3, None, true), Some(Some(2)), "newest first");
        assert_eq!(recall_step(3, Some(2), true), Some(Some(1)));
        assert_eq!(recall_step(3, Some(0), true), None, "stops at the oldest");
        assert_eq!(recall_step(3, Some(1), false), Some(Some(2)));
        assert_eq!(recall_step(3, Some(2), false), Some(None), "back to the draft");
        assert_eq!(recall_step(3, None, false), None);
    }
}
