//! One agent tab: a Claude Code session, its transcript, permission prompts,
//! usage gauges and background tasks (Stele: project/scroll/architecture/
//! agent-sessions-are-tabs, agents-over-acp). The session starts with the
//! first prompt and ends when the tab closes.

use std::{collections::HashMap, path::PathBuf, time::Instant};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, Entity, EventEmitter, ExternalPaths,
    FocusHandle, FontWeight, Hsla, ScrollEvent, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use scroll_agent::{
    AgentEvent, AgentSession, Attachment, AttachmentContent, FileEdit, PermissionDecision, RateLimits, TaskInfo,
    claude::{ClaudeConfig, ClaudeSession},
};
use scroll_ui::{
    Theme,
    components::ScrollArea,
    motion::{self, Reveal},
    theme::{fonts, metrics},
};
use serde_json::Value;

use crate::{
    editor::{Editor, EditorEvent},
    markdown::{self, Markdown},
};
use scroll_core::markdown::{self as md, Doc};

/// What the workspace needs to hear from an agent tab.
pub enum AgentViewEvent {
    /// The agent wrote a file; it is on disk already.
    FileEdited { session: String, edit: FileEdit },
    /// The tab's title: the session's first prompt.
    Titled(SharedString),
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
    Permission { request_id: String, tool: SharedString, summary: SharedString, state: PermState },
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
    session: Option<ClaudeSession>,
    session_id: Option<String>,
    model: Option<SharedString>,
    entries: Vec<Entry>,
    next_entry: u64,
    /// Entry index of each tool call, by tool-use id.
    tools: HashMap<String, usize>,
    /// Entry index of each permission request, by request id.
    permissions: HashMap<String, usize>,
    background: Vec<TaskInfo>,
    busy: bool,
    /// What the main thread is doing while busy: "Thinking", "Writing", "Running Bash"…
    activity: SharedString,
    /// When the current turn started, for the elapsed time.
    busy_since: Option<Instant>,
    /// Redraws once a second while busy; replaced (so cancelled) each turn.
    _clock: Option<gpui::Task<()>>,
    cost_usd: f64,
    context_percent: Option<f64>,
    limits: RateLimits,
    /// The prompt: the same text field as a file tab, in prompt mode.
    prompt: Entity<Editor>,
    /// Files pasted or dropped on the prompt, sent with it.
    attachments: Vec<Attachment>,
    _prompt_events: Subscription,
    scroll: ScrollArea,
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
        });
        Self {
            root,
            session: None,
            session_id: None,
            model: None,
            entries: Vec::new(),
            next_entry: 0,
            tools: HashMap::new(),
            permissions: HashMap::new(),
            background: Vec::new(),
            busy: false,
            activity: THINKING.into(),
            busy_since: None,
            _clock: None,
            cost_usd: 0.,
            context_percent: None,
            limits: RateLimits::default(),
            prompt,
            attachments: Vec::new(),
            _prompt_events: prompt_events,
            scroll: ScrollArea::new(20.),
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

    fn push(&mut self, parent: Option<String>, kind: EntryKind) -> usize {
        self.entries.push(Entry { id: self.next_entry, parent, kind });
        self.next_entry += 1;
        self.entries.len() - 1
    }

    fn near_bottom(&self) -> bool {
        self.scroll.scroll.target() >= self.scroll.max() - 48.
    }

    fn start(&mut self, cx: &mut Context<Self>) -> anyhow::Result<ClaudeSession> {
        if let Some(s) = &self.session {
            return Ok(s.clone());
        }
        let (session, events) = ClaudeSession::spawn(ClaudeConfig::new(self.root.clone()))?;
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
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

    fn answer(&mut self, request_id: String, allow: bool, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let decision = if allow {
            PermissionDecision::Allow { updated_input: None }
        } else {
            PermissionDecision::Deny { message: "The user declined this in Scroll.".into() }
        };
        if session.respond_permission(&request_id, decision).is_ok()
            && let Some(&ix) = self.permissions.get(&request_id)
            && let EntryKind::Permission { state, .. } = &mut self.entries[ix].kind
        {
            *state = if allow { PermState::Allowed } else { PermState::Denied };
        }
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
                self.session_id = Some(info.session_id);
                self.model = Some(info.model.into());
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
            // Claude loading Scroll's tools: plumbing, not work.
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
            AgentEvent::PermissionRequest(p) => {
                let summary = tool_summary(&p.tool_name, &p.input, &self.root);
                let ix = self.push(
                    p.agent_id.clone(),
                    EntryKind::Permission {
                        request_id: p.request_id.clone(),
                        tool: tool_label(&p.tool_name).into(),
                        summary: summary.into(),
                        state: PermState::Pending,
                    },
                );
                self.permissions.insert(p.request_id, ix);
            }
            AgentEvent::PermissionCancelled { request_id } => {
                if let Some(&ix) = self.permissions.get(&request_id)
                    && let EntryKind::Permission { state, .. } = &mut self.entries[ix].kind
                    && *state == PermState::Pending
                {
                    *state = PermState::Withdrawn;
                }
            }
            AgentEvent::FileEdited(edit) => {
                let (added, removed) = line_delta(edit.before.as_deref().unwrap_or(""), &edit.after);
                let path = edit.path.strip_prefix(&self.root).unwrap_or(&edit.path).display().to_string();
                self.push(None, EntryKind::Edit { path: path.into(), added, removed });
                if let Some(session) = self.session_id.clone() {
                    cx.emit(AgentViewEvent::FileEdited { session, edit });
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
            AgentEvent::TaskStarted(_) | AgentEvent::TaskProgress(_) => {}
            AgentEvent::TaskFinished(t) => {
                if t.status != "completed" {
                    self.push(None, EntryKind::Notice(format!("A background task {}", t.status).into()));
                }
            }
            AgentEvent::BackgroundTasks(tasks) => self.background = tasks,
            AgentEvent::RateLimits(l) => self.limits = l,
            AgentEvent::PlanUsage(u) => {
                // Fill the gauges before the first push arrives.
                for l in u.limits {
                    let w = Some(scroll_agent::LimitWindow { utilization: l.percent / 100., resets_at: None, status: l.severity });
                    match l.kind.as_str() {
                        "session" if self.limits.five_hour.is_none() => self.limits.five_hour = w,
                        "weekly_all" if self.limits.seven_day.is_none() => self.limits.seven_day = w,
                        _ => {}
                    }
                }
            }
            AgentEvent::ContextUsage { percent, .. } => self.context_percent = Some(percent),
            AgentEvent::Status(_) | AgentEvent::Log(_) | AgentEvent::Other(_) => {}
            AgentEvent::Exited { code } => {
                self.busy = false;
                self.streaming.clear();
                self.background.clear();
                self.session = None;
                self.session_id = None;
                let msg = match code {
                    Some(0) | None => "The session ended. A new prompt starts a new one.".to_string(),
                    Some(c) => format!("Claude Code exited with code {c}. A new prompt starts a new session."),
                };
                self.push(None, EntryKind::Notice(msg.into()));
            }
        }
        self.measure = true;
        cx.notify();
    }

    /// Advances replies' reveals and glides the transcript toward its end.
    fn animate(&mut self, window: &mut Window, cx: &App) {
        let now = Instant::now();
        let dt = self.last_frame.map_or(1. / 60., |t| (now - t).as_secs_f32().min(0.05));
        let reduce = cx.reduce_motion();
        let mut moving = false;
        for e in &mut self.entries {
            if let EntryKind::Assistant { text, reveal, .. } = &mut e.kind {
                if reduce {
                    reveal.finish(text.len());
                } else {
                    moving |= reveal.advance(text.len(), dt);
                }
            }
        }
        // The same glide as every other view; following keeps its target at the end.
        self.scroll.scroll.set_max(self.scroll.max());
        if self.follow && self.scroll.scroll.target() != self.scroll.max() {
            self.scroll.scroll.glide_to(self.scroll.max(), now);
        }
        self.scroll.tick(window, reduce);
        if moving || std::mem::take(&mut self.measure) {
            self.last_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.last_frame = None;
        }
    }

    fn render_header(&self) -> impl IntoElement {
        let t = self.theme;
        let gauge = |label: &'static str, value: Option<f64>| {
            let v = value.unwrap_or(0.).clamp(0., 100.);
            let color: Hsla = if v >= 80. { t.warning } else { t.text_muted };
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(div().text_color(t.text_faint).child(label))
                .child(
                    div()
                        .w(px(30.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(t.card)
                        .child(div().h_full().rounded_full().w(px(30. * v as f32 / 100.)).bg(color)),
                )
                .child(div().text_color(t.text_muted).child(match value {
                    Some(v) => format!("{v:.0}\u{202f}%"),
                    None => "–".into(),
                }))
        };
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(px(12.))
            .gap_y(px(4.))
            .px(px(metrics::GAP * 1.5))
            .py(px(8.))
            .text_size(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(7.)).rounded_full().bg(if self.busy { t.accent } else { t.text_faint }))
                    .child(div().text_color(t.text_muted).child(self.model.clone().unwrap_or_else(|| "Claude".into()))),
            )
            .child(div().flex_1())
            .child(gauge("Context", self.context_percent))
            .child(gauge("5h", self.limits.five_hour.as_ref().map(|w| w.utilization * 100.)))
            .child(gauge("Week", self.limits.seven_day.as_ref().map(|w| w.utilization * 100.)))
    }

    /// A run of tool calls between replies, as one quiet line: what runs now,
    /// or how many steps ran. Clicking it lists them. The replies are the
    /// conversation; the steps are how the agent got there.
    fn render_steps(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = self.entries[range.start].id;
        let open = self.expanded.contains(&id);
        let tools: Vec<_> = self.entries[range]
            .iter()
            .filter_map(|e| match &e.kind {
                EntryKind::Tool { name, summary, state, output } => Some((name, summary, *state, output)),
                _ => None,
            })
            .collect();
        let dot = |state: ToolState| {
            div().flex_none().size(px(6.)).rounded_full().bg(match state {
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
        let row = |state, name: String, summary: String| {
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .min_w_0()
                .child(dot(state))
                .child(div().flex_none().text_color(t.text_muted).child(name))
                .child(div().min_w_0().truncate().font_family(fonts::CODE).text_color(t.text_faint).child(summary))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .text_size(px(fonts::SECONDARY))
            .child(
                row(state, label, detail)
                    .id(ElementId::NamedInteger("steps".into(), id))
                    .px(px(6.))
                    .py(px(3.))
                    .mx(px(-6.))
                    .rounded(px(metrics::ROW_RADIUS - 2.))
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
                d.child(div().flex().flex_col().gap(px(4.)).pl(px(13.)).children(tools.iter().map(|(name, summary, state, output)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(row(*state, name.to_string(), summary.to_string()))
                        .when_some((*output).clone(), |d, out| {
                            d.child(div().pl(px(13.)).truncate().font_family(fonts::CODE).text_color(t.text_faint).child(out))
                        })
                })))
            })
            .into_any_element()
    }

    /// One entry; a tool call stands for the run of them up to `steps_end`.
    fn render_entry(&self, ix: usize, steps_end: usize, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let e = &self.entries[ix];
        let body: AnyElement = match &e.kind {
            EntryKind::User(text, files) => div()
                .ml(px(32.))
                .p(px(metrics::GAP))
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(metrics::ROW_RADIUS))
                .bg(t.card)
                .text_color(t.text)
                .when(!files.is_empty(), |d| d.child(self.render_files(files.iter().cloned(), None, cx)))
                .when(!text.is_empty(), |d| d.child(text.clone()))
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
                },
                cx,
            ),
            EntryKind::Notice(text) => {
                div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child(text.clone()).into_any_element()
            }
            EntryKind::Tool { .. } => self.render_steps(ix..steps_end, cx),
            EntryKind::Edit { path, added, removed } => div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .rounded(px(metrics::ROW_RADIUS))
                .bg(t.accent_fill)
                .text_size(px(fonts::SECONDARY))
                .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).child("Edited"))
                .child(div().min_w_0().truncate().font_family(fonts::CODE).text_color(t.text_muted).child(path.clone()))
                .child(div().flex_1())
                .child(div().text_color(t.text_muted).child(format!("+{added} −{removed}")))
                .into_any_element(),
            EntryKind::Permission { request_id, tool, summary, state } => {
                let pending = *state == PermState::Pending;
                let button = |id: &'static str, label: &'static str, primary: bool, allow: bool| {
                    let request_id = request_id.clone();
                    div()
                        .id(ElementId::NamedInteger(id.into(), e.id))
                        .px(px(12.))
                        .py(px(4.))
                        .rounded(px(metrics::ROW_RADIUS - 2.))
                        .cursor_pointer()
                        .bg(if primary { t.accent_fill_strong } else { t.card })
                        .hover(|d| d.bg(if primary { t.accent_fill_strong } else { t.card_hover }))
                        .text_color(t.text)
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| this.answer(request_id.clone(), allow, cx)))
                };
                let status = match state {
                    PermState::Pending => None,
                    PermState::Allowed => Some("Allowed"),
                    PermState::Denied => Some("Denied"),
                    PermState::Withdrawn => Some("Withdrawn"),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(metrics::GAP))
                    .rounded(px(metrics::ROW_RADIUS))
                    .bg(if pending { t.glass_raised } else { t.card })
                    .border_1()
                    .border_color(if pending { t.accent_fill_strong } else { t.hairline })
                    .text_size(px(fonts::SECONDARY))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).child(format!("Allow {tool}?")))
                            .when_some(status, |d, s| d.child(div().flex_1()).child(div().text_color(t.text_faint).child(s))),
                    )
                    .child(div().font_family(fonts::CODE).text_color(t.text_muted).child(summary.clone()))
                    .when(pending, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(button("allow", "Allow", true, true))
                                .child(button("deny", "Deny", false, false)),
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .when(e.parent.is_some(), |d| d.ml(px(10.)).pl(px(10.)).border_l_1().border_color(t.hairline))
            .child(body)
            .with_animation(
                ElementId::NamedInteger("entry-in".into(), e.id),
                Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()),
                |d, p| d.opacity(p).mt(px(4. * (1. - p))),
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
        let dot = gpui::svg().data(DOT).flex_none().size(px(6.)).text_color(if waiting { t.warning } else { t.accent });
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
                .gap(px(7.))
                .text_size(px(fonts::SECONDARY))
                .child(dot)
                .child(div().text_color(t.text_muted).child(label))
                .child(div().text_color(t.text_faint).child(elapsed)),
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
                .gap(px(4.))
                .mx(px(metrics::GAP))
                .text_size(px(12.))
                .children(self.background.iter().enumerate().map(|(i, task)| {
                    let id = task.task_id.clone();
                    let kind = if task.task_type == "local_agent" { "Subagent" } else { "Background" };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(metrics::ROW_RADIUS))
                        .bg(t.card)
                        .child(div().size(px(6.)).rounded_full().bg(t.accent))
                        .child(div().text_color(t.text_muted).child(kind))
                        .child(div().flex_1().min_w_0().truncate().text_color(t.text_faint).child(task.description.clone()))
                        .child(
                            div()
                                .id(ElementId::NamedInteger("stop-task".into(), i as u64))
                                .px(px(6.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .text_color(t.text_faint)
                                .hover(|d| d.bg(t.card_hover).text_color(t.text))
                                .child("Stop")
                                .on_click(cx.listener(move |this, _, _, cx| this.stop_task(id.clone(), cx))),
                        )
                })),
        )
    }

    /// File chips: a prompt's attachments (removable), or the files a sent one carried.
    fn render_files(&self, names: impl Iterator<Item = SharedString>, removable: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div().flex().flex_wrap().gap(px(4.)).text_size(px(fonts::SECONDARY)).children(names.enumerate().map(|(i, name)| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .py(px(2.))
                .rounded(px(metrics::ROW_RADIUS - 2.))
                .bg(t.accent_fill)
                .text_color(t.text_muted)
                .child(name)
                .when_some(removable, |d, id| {
                    d.child(
                        div()
                            .id(ElementId::NamedInteger(SharedString::from(id.to_string()), i as u64))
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
            .items_end()
            .gap(px(8.))
            .child(
                div()
                    .id("prompt-box")
                    .flex_1()
                    .min_w_0()
                    .px(px(metrics::GAP))
                    .rounded(px(metrics::ROW_RADIUS))
                    .bg(t.card)
                    .border_1()
                    .border_color(if focused { t.accent_fill_strong } else { t.hairline })
                    // Files dropped from a file manager attach like pasted ones.
                    .drag_over::<ExternalPaths>(move |d, _, _, _| d.border_color(t.accent))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths(), cx)))
                    .when(!files.is_empty(), |d| d.child(div().pt(px(8.)).child(self.render_files(files.into_iter(), Some("unattach"), cx))))
                    .child(self.prompt.clone()),
            )
            .when(self.busy, |d| {
                d.child(
                    div()
                        .id("stop")
                        .flex_none()
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(metrics::ROW_RADIUS))
                        .cursor_pointer()
                        .bg(t.card)
                        .hover(|d| d.bg(t.card_hover))
                        .text_size(px(fonts::SECONDARY))
                        .text_color(t.text)
                        .child("Stop")
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
            })
    }
}

impl Render for AgentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        self.animate(window, cx);
        let t = self.theme;
        // Consecutive tool calls of one thread draw as one run of steps.
        let mut entries: Vec<AnyElement> = Vec::new();
        let mut ix = 0;
        while ix < self.entries.len() {
            let mut end = ix + 1;
            if matches!(self.entries[ix].kind, EntryKind::Tool { .. }) {
                while end < self.entries.len()
                    && matches!(self.entries[end].kind, EntryKind::Tool { .. })
                    && self.entries[end].parent == self.entries[ix].parent
                {
                    end += 1;
                }
            }
            entries.push(self.render_entry(ix, end, cx));
            ix = end;
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(fonts::UI)
            .text_size(px(fonts::BODY))
            .child(self.render_header())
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
                            .gap(px(10.))
                            .when(entries.is_empty(), |d| {
                                d.child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child(
                                    "Claude Code works in this project. Its edits show in the editor as changes to keep or revert.",
                                ))
                            })
                            .children(entries)
                            .children(self.render_activity()),
                    )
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
    }
}

fn tool_label(name: &str) -> String {
    match name {
        "mcp__scroll__edit_file" => "Edit".into(),
        "mcp__scroll__write_file" => "Write".into(),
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
