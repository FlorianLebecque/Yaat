//! One agent tab: a Claude Code session, its transcript, permission prompts,
//! usage gauges and background tasks (Stele: project/yaat/architecture/
//! agent-sessions-are-tabs, agents-over-acp). The session starts with the
//! first prompt and ends when the tab closes.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, ScrollEvent, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use yaat_agent::{
    AttachmentContent,
    AgentSession, Attachment, FileEdit, TaskInfo, TokenUsage,
    acp::{AcpConfig, AcpSession, McpServer},
    claude::{
        ClaudeConfig, ClaudeSession, ask,
        history,
    },
    tasks::Task,
};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    motion::{self, Reveal},
    theme::{fonts, metrics, space},
};
use serde_json::Value;

use crate::{
    agent::{
        graph,
        sounds::{self, Tune},
    },
    editor::{Editor, EditorEvent},
    shell::registry,
    render::text_select::Selectable,
};
use yaat_core::rendered::markdown::Doc;

mod commands;
mod events;
mod graph_modal;
mod header;
mod images;
mod model_picker;
mod prompt;
mod questions;
mod settings;
mod task_tab;
mod transcript;

pub use commands::{AGENT, AGENTS, AccountLimits, AgentModule, SlashCommands};
pub use settings::{AgentSettings, OpenIn};
use commands::AgentViews;
use graph_modal::{GraphLayout, Modal};
use questions::OtherField;
use settings::SOUND_VOLUME;

/// The prompt cache's default lifetime; requests can ask for an hour.
const CACHE_TTL_DEFAULT: Duration = Duration::from_secs(300);

/// The morph's time constant: done in about 3 TAU (~150 ms).
const MORPH_TAU: f32 = 0.05;

/// The modes `shift-tab` cycles through, in order. Accept-edits is left out:
/// Yaat's edit tools are always allowed, and reviewed afterwards.
const MODES: [&str; 3] = ["default", "auto", "plan"];

/// The effort levels `alt-e` cycles through, lowest first.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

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


/// What the workspace needs to hear from an agent tab.
pub enum AgentViewEvent {
    /// The agent wrote a file; it is on disk already.
    FileEdited { session: String, edit: FileEdit },
    /// The tab's title: the session's first prompt.
    Titled(SharedString),
    /// The Claude Code session the tab shows: started or reopened.
    Session(String),
    /// The agent finished or needs the user.
    Alert(Tune),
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
    /// A prompt, the names of the files sent with it and its images.
    User(SharedString, Vec<SharedString>, Vec<Arc<gpui::Image>>),
    /// A reply, shown at an even pace as it streams.
    /// Rendered as Markdown; `doc` is parsed from `text` whenever it grows.
    Assistant { text: String, doc: Doc, reveal: Reveal },
    /// `images`: those its result returned.
    Tool { name: SharedString, summary: SharedString, state: ToolState, output: Option<SharedString>, images: Vec<Arc<gpui::Image>> },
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


struct Entry {
    id: u64,
    /// Tool-use id of the subagent that produced it.
    parent: Option<String>,
    kind: EntryKind,
}

pub struct AgentView {
    root: PathBuf,
    /// The pitch its tunes play at, its own among the open agents.
    voice: sounds::Voice,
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
    drill: Option<graph::Drill>,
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
impl crate::shell::tab::Tab for AgentView {}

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
        let prompt = cx.new(|cx| Editor::new_prompt(theme, cx).with_placeholder(format!("Ask {}", Backend::Claude.name())));
        let prompt_events = cx.subscribe(&prompt, |this, _, event, cx| match event {
            EditorEvent::Submit => this.submit(cx),
            EditorEvent::Cancel if this.busy => this.stop(cx),
            EditorEvent::Cancel => {}
            EditorEvent::PasteImage(image) => this.attach_image(image, cx),
            EditorEvent::PasteFiles(paths) => this.attach_paths(paths, cx),
            // A prompt has no language server, nor blocks to fold.
            EditorEvent::OpenAt { .. } | EditorEvent::Folds(_) | EditorEvent::References { .. } | EditorEvent::ApplyEdits { .. } => {}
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
            voice: sounds::Voice::take(),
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
                for e in replay {
                    this.on_event(e, cx);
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
    fn replayed_prompt(&mut self, text: String, images: &[yaat_agent::Image], cx: &mut Context<Self>) {
        if !self.entries.iter().any(|e| matches!(e.kind, EntryKind::User(..))) {
            let title = if text.is_empty() { "Image".to_string() } else { text.clone() };
            cx.emit(AgentViewEvent::Titled(title.into()));
        }
        self.push(None, EntryKind::User(text.into(), Vec::new(), images.iter().filter_map(images::image).collect()));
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
                config.tools = cx.global::<crate::shell::registry::Registry>().agent_tools();
                config.token = crate::shell::registry::session_token(cx.entity_id());
                let (s, events) = ClaudeSession::spawn(config)?;
                (Arc::new(s), events)
            }
            Backend::OpenCode => {
                let mut config = AcpConfig::opencode(self.root.clone());
                config.model = self.start_model.clone();
                config.mode = self.mode.clone();
                config.effort = self.effort.clone();
                config.load = self.resume.take();
                // Yaat's tools, through `yaat mcp` on this process's socket.
                let socket = cx.global::<crate::shell::registry::Registry>().mcp_socket().map(|p| p.display().to_string());
                if let (Some(socket), Ok(yaat)) = (socket, std::env::current_exe()) {
                    let token = crate::shell::registry::session_token(cx.entity_id());
                    let root = self.root.display().to_string();
                    config.mcp_servers.push(McpServer {
                        name: yaat_mcp::SERVER.into(),
                        command: yaat,
                        args: ["mcp", "--socket", &socket, "--session", &token, "--root", &root].map(String::from).into(),
                    });
                }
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
        let (mut files, mut shown) = (Vec::new(), Vec::new());
        for a in &attachments {
            match &a.content {
                AttachmentContent::Image(i) if let Some(image) = images::image(i) => shown.push(image),
                _ => files.push(SharedString::from(a.name.clone())),
            }
        }
        self.push(None, EntryKind::User(text.clone().into(), files, shown));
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


    /// Tells the user the agent finished or needs them.
    fn alert(&mut self, tune: Tune, cx: &mut Context<Self>) {
        // A reopened session replays its past: it played then.
        if self.replaying {
            return;
        }
        let volume = registry::settings::<AgentSettings>(cx, None).sound_volume.unwrap_or(SOUND_VOLUME);
        self.voice.play(tune, volume);
        cx.emit(AgentViewEvent::Alert(tune));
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


const THINKING: &str = "Thinking";


fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() > n { format!("{}…", s.chars().take(n).collect::<String>()) } else { s.to_string() }
}

