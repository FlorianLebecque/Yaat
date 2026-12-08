//! One open file: its lines, syntax colors and smooth scroll
//! (Stele: project/yaat/architecture/editor-scroll-glides-and-snaps-to-lines),
//! and the agent changes waiting for review, inline: changed lines tinted,
//! removed lines struck through, a bar with Keep / Revert above each hunk
//! (Stele: project/yaat/architecture/agent-edits-are-reviewed-proposals).
//!
//! It is also the text-editing widget (Stele: project/yaat/architecture/
//! one-text-edit-widget): selections from `core::editing`, a caret, mouse
//! selection.

mod code_actions;
mod commands;
mod completion;
mod folds;
mod git;
mod go_to_line;
mod inlay;
mod input;
mod language;
mod minimap;
mod render;
mod review;
mod settings;
mod text_motion;
pub mod buffers;
pub mod encoding;

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, Context, Entity, FocusHandle,
    Global, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    ScrollEvent, ShapedLine, SharedString, Subscription, TextRun, TouchPhase,
    WeakEntity, Window, font, prelude::*, px,
};
use yaat_core::{
    text::buffer::Author,
    text::editing::{Delete, EditState, Motion, Selection},
    text::fresh::Fresh,
    vcs::git::{self as core_git, Mark},
    text::review::Hunk,
    text::syntax::{self, Block, Language, LineSpans},
};
use yaat_ui::{
    Theme,
    motion::{self, Glide},
    scroll::SmoothScroll,
    scrollbar::ScrollBar,
    theme::{fonts, metrics},
};

use yaat_lsp::{Encoding, FileEdits, Position};

use crate::{
    editor::buffers::FileBuffer,
    git::Git,
    lang::lsp::Lsp,
    shell::registry,
};

pub use commands::{EditorModule, FILE};
pub(crate) use language::severity_color;
pub(crate) use render::highlight_style;
pub use settings::{EditorSettings, Guides, InlineBlame, LineHighlight, motion_scale};
use go_to_line::GoToLine;
use language::{HoverCard, RenameBox};

/// What a text field is for (Stele: project/yaat/architecture/one-text-edit-widget).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A file tab: gutter, code font, review hunks, Enter is a new line.
    File,
    /// The agent prompt: no gutter, UI font, grows up to `PROMPT_MAX_ROWS`,
    /// Enter sends (Shift Enter is a new line).
    Prompt,
    /// A one-line field (a setting): no gutter, UI font, one row that scrolls
    /// sideways; pasted line breaks become spaces, Enter commits, Escape
    /// puts the value back, Tab moves to the next field.
    Field,
}

const PROMPT_MAX_ROWS: usize = 8;
/// How long the text rests after a change before the caret's blame shows.
const BLAME_REST: Duration = Duration::from_millis(1000);
/// Room kept right of a prompt's wrapped text for the caret.
const CARET_ROOM: f32 = 4.;
/// Room kept beside a caret scrolled into view sideways, in font sizes
/// (about three characters).
const SIDE_MARGIN: f32 = 2.;
/// Width of the beam caret, shared with the terminal so both draw the same.
pub(crate) const CARET_W: f32 = 1.5;

/// What a prompt asks of whoever holds it.
pub enum EditorEvent {
    /// Enter: send the text (a field: commit it).
    Submit,
    /// Escape (a field: put the value back).
    Cancel,
    /// A prompt was pasted an image, for its owner to attach.
    PasteImage(gpui::Image),
    /// A prompt was pasted files (copied in a file manager).
    PasteFiles(Vec<std::path::PathBuf>),
    /// Go to definition landed in another file: open it there.
    OpenAt { path: std::path::PathBuf, at: Position, encoding: Encoding },
    /// The folded blocks changed (their opening lines), for the layout.
    Folds(Vec<usize>),
    /// Find references found more than one place: list them.
    References { symbol: String, found: Vec<yaat_lsp::Location>, encoding: Encoding },
    /// A language server's edits (a rename), for the workspace to apply.
    ApplyEdits { files: Vec<FileEdits>, encoding: Encoding },
}

impl gpui::EventEmitter<EditorEvent> for Editor {}

impl crate::shell::tab::Tab for Editor {
    fn focus_handle(&self, _cx: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(Editor::focus_handle(self))
    }
}

/// Every live text field, so commands find the focused one.
#[derive(Default)]
struct TextEdits(Vec<WeakEntity<Editor>>);

impl Global for TextEdits {}

/// The file tab shown in the editor area's active pane, for status items;
/// the workspace sets it as it draws.
#[derive(Default)]
pub struct ActiveEditor(pub Option<WeakEntity<Editor>>);

impl Global for ActiveEditor {}

/// The file tab in the editor area's active pane.
pub fn active(cx: &App) -> Option<Entity<Editor>> {
    cx.try_global::<ActiveEditor>()?.0.as_ref()?.upgrade()
}

/// The text field holding focus, if any.
pub fn focused(window: &Window, cx: &mut App) -> Option<Entity<Editor>> {
    let all = &mut cx.default_global::<TextEdits>().0;
    all.retain(|e| e.upgrade().is_some());
    let live: Vec<Entity<Editor>> = all.iter().filter_map(WeakEntity::upgrade).collect();
    live.into_iter().find(|e| e.read(cx).focus.is_focused(window))
}

/// The path of a `file://` URI, percent-decoded (`%20` is a space).
fn file_uri_path(uri: &str) -> Option<std::path::PathBuf> {
    let s = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let hex = (s[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(s[i]);
                i += 1;
            }
        }
    }
    Some(String::from_utf8(out).ok()?.into())
}

#[test]
fn file_uris_decode() {
    assert_eq!(file_uri_path("file:///tmp/a%20b.png"), Some("/tmp/a b.png".into()));
    assert_eq!(file_uri_path("/tmp/x"), None);
}

/// Text for a one-line field: each line break becomes a space.
fn one_line(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['\n', '\r']) {
        return text.into();
    }
    text.replace("\r\n", " ").replace(['\n', '\r'], " ").into()
}

#[test]
fn line_breaks_become_spaces_in_a_field() {
    assert_eq!(one_line("a\nb\r\nc\rd"), "a b c d");
    assert!(matches!(one_line("plain"), std::borrow::Cow::Borrowed("plain")));
}

/// Now, in seconds since the epoch.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// One drawn row.
enum Row {
    /// A line of the file, by index; `changed` when an agent hunk covers it.
    /// `start..end`: the bytes of the line on this row: all of it, or one
    /// piece of a prompt line wrapped to the field's width.
    Line { ix: usize, changed: bool, start: usize, end: usize },
    /// A baseline line the agent removed or replaced.
    Removed(SharedString),
    /// The Keep / Revert bar above a hunk, by index into `hunks`.
    Bar(usize),
    /// The Revert / Stage bar above the peeked git hunk.
    GitBar,
    /// The Accept bar above a merge conflict, by index into `conflicts`.
    ConflictBar(usize),
}

pub struct Editor {
    mode: Mode,
    /// What an empty prompt shows.
    placeholder: SharedString,
    buffer: Entity<FileBuffer>,
    /// Lines as the buffer splits them (on `\n`), without line breaks.
    lines: Vec<SharedString>,
    rows: Vec<Row>,
    /// The row each line is drawn on (its first, when wrapped).
    line_rows: Vec<usize>,
    /// The width a prompt's rows were wrapped to.
    wrap_w: f32,
    edit: EditState,
    /// Text inserted a moment ago; it fades in.
    fresh: Fresh,
    /// One per selection head while focused: x within its line's text and
    /// y from the first row, gliding to where the head is.
    carets: Vec<[Glide; 2]>,
    /// The last frame a caret moved on; None once they all rest.
    caret_frame: Option<Instant>,
    /// `editor.motion` at the last render, 0 under reduce-motion.
    motion_scale: f32,
    focus: FocusHandle,
    /// The lines area's bounds at the last paint, for mouse hit tests.
    area: Rc<Cell<Bounds<Pixels>>>,
    /// A left-button drag is selecting.
    dragging: bool,
    /// Text an input method is composing (bytes), shown until committed.
    marked: Option<std::ops::Range<usize>>,
    /// Code font, from settings at the last render.
    font_family: SharedString,
    font_size: f32,
    hunks: Vec<Hunk>,
    /// The file as the index has it (what is staged), decoded as the buffer
    /// is; None outside a repo or for a file git does not track. Gutter
    /// marks show what is not staged yet, as VS Code's do.
    base: Option<String>,
    /// The repo holding the file, and the file's path from its top folder.
    repo_file: Option<(std::path::PathBuf, std::path::PathBuf)>,
    /// `base` with the working text's line endings, its hunks against the
    /// text, and the marks they give, by line.
    base_text: String,
    git_hunks: Vec<core_git::Hunk>,
    git_marks: std::collections::BTreeMap<usize, Mark>,
    /// The git hunk shown inline under its bar, by its first line.
    peek: Option<usize>,
    /// Conflicts a merge left in the text.
    conflicts: Vec<core_git::Conflict>,
    /// Who last changed each line at HEAD, the commit it was read at, and
    /// each line's commit in the text as it is now (None: changed since).
    blame: Option<core_git::Blame>,
    blame_oid: Option<String>,
    line_blame: Vec<Option<usize>>,
    /// Colored spans per line; empty until the background parse lands.
    spans: Vec<LineSpans>,
    /// Blocks of code by opening line, from the same parse as `spans`.
    blocks: Vec<Block>,
    /// Where each block opens and closes (line starts), mapped through edits
    /// made since the parse, and how much of the buffer's history they saw.
    block_anchors: Vec<(usize, usize)>,
    blocks_seen: usize,
    /// Folded blocks, by opening line.
    folds: std::collections::BTreeSet<usize>,
    /// The folds last told to the owner.
    told_folds: std::collections::BTreeSet<usize>,
    /// Go to line's field, while open (Ctrl G).
    go_to: Option<GoToLine>,
    /// The buffer version the spans were parsed from.
    parsed_version: Option<u64>,
    scroll: SmoothScroll,
    /// Sideways, across lines longer than the view; never in a wrapped prompt.
    hscroll: SmoothScroll,
    /// The widest line drawn since the text last changed; bounds `hscroll`.
    widest: f32,
    /// The text changed: `widest` is taken from the next frame alone.
    remeasure: bool,
    /// A buffer offset to scroll into view sideways at the next render.
    reveal_x: Option<usize>,
    /// The scroll bars (yaat_ui::scrollbar), down and sideways.
    vbar: ScrollBar,
    hbar: ScrollBar,
    minimap: minimap::Minimap,
    /// `editor.minimap`, as last read.
    minimap_on: bool,
    /// Row height, from settings.
    line_h: f32,
    /// The file's language id, for per-language settings.
    language: Option<&'static str>,
    theme: Theme,
    /// The hover card shown, and which pointer rest it answers.
    hover: Option<HoverCard>,
    hover_gen: u64,
    /// A pointer rest in the hover card's safe zone, waiting for AIM_DELAY.
    aim_gen: u64,
    /// The line under the pointer, whose blame shows after its text.
    pointer_line: Option<usize>,
    /// The text has not changed for `BLAME_REST`: the caret's blame shows.
    blame_resting: bool,
    blame_gen: u64,
    /// The focus of the last hover card, to give back to the editor when
    /// the card goes while holding it.
    hover_focus: Option<FocusHandle>,
    rename: Option<RenameBox>,
    /// The completion list, and which request it answers.
    completion: Option<completion::Popup>,
    completion_gen: u64,
    /// The code actions menu, once asked for.
    actions: Option<code_actions::Actions>,
    inlay: inlay::Hints,
    _observe: Subscription,
}

impl Editor {
    /// An empty prompt on a scratch buffer.
    pub fn new_prompt(theme: Theme, cx: &mut Context<Self>) -> Self {
        let buffer = cx.new(|_| FileBuffer::scratch());
        let mut editor = Self::new(buffer, theme, cx);
        editor.mode = Mode::Prompt;
        editor.line_h = 20.;
        editor.scroll.set_line_height(20.);
        editor.font_family = theme.style.font_ui.into();
        editor.font_size = fonts::BODY;
        editor
    }

    /// An empty one-line field on a scratch buffer, a stop for Tab.
    pub fn new_field(theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new_prompt(theme, cx);
        editor.mode = Mode::Field;
        editor.focus = cx.focus_handle().tab_stop(true);
        editor
    }

    /// What it shows while empty (nothing by default).
    pub fn with_placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// What it shows while empty. Owners may call it every frame: it redraws
    /// only on a change.
    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        if text != self.placeholder {
            self.placeholder = text;
            cx.notify();
        }
    }

    pub fn buffer(&self) -> &Entity<FileBuffer> {
        &self.buffer
    }

    pub fn text(&self, cx: &App) -> String {
        self.buffer.read(cx).buffer.text()
    }

    /// Empties the field (after a prompt is sent).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.edit.select_all(&self.buffer.read(cx).buffer);
        self.delete(Delete::Back, cx);
    }

    /// Enter: a prompt sends, a field commits, a file gets a new line.
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        if self.completion_key("enter", cx) {
            return;
        }
        match self.mode {
            Mode::Prompt | Mode::Field => cx.emit(EditorEvent::Submit),
            Mode::File => self.newline(cx),
        }
    }

    /// Escape: collapses a selection, else tells a prompt's owner. A field's
    /// owner is told at once, to put its value back.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.completion_key("escape", cx) {
            return;
        }
        if self.mode == Mode::Field {
            cx.emit(EditorEvent::Cancel);
        } else if self.edit.selections().len() > 1 || !self.edit.primary().is_empty() {
            let head = self.edit.primary().head;
            self.edit.set_selections(&self.buffer.read(cx).buffer, vec![Selection::caret(head)]);
            cx.notify();
        } else if self.mode == Mode::Prompt {
            cx.emit(EditorEvent::Cancel);
        }
    }

    pub fn new(buffer: Entity<FileBuffer>, theme: Theme, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&buffer, |this, _, cx| this.refresh(cx));
        let edit = EditState::new(&buffer.read(cx).buffer);
        let fresh = Fresh::new(&buffer.read(cx).buffer);
        let defaults = EditorSettings::default();
        let mut editor = Self {
            mode: Mode::File,
            placeholder: SharedString::default(),
            buffer,
            lines: Vec::new(),
            rows: Vec::new(),
            line_rows: Vec::new(),
            wrap_w: 0.,
            edit,
            fresh,
            carets: Vec::new(),
            caret_frame: None,
            motion_scale: 1.,
            focus: cx.focus_handle(),
            area: Rc::new(Cell::new(Bounds::default())),
            dragging: false,
            marked: None,
            font_family: defaults.font(&theme).into(),
            font_size: defaults.font_size,
            hunks: Vec::new(),
            base: None,
            repo_file: None,
            base_text: String::new(),
            git_hunks: Vec::new(),
            git_marks: Default::default(),
            peek: None,
            conflicts: Vec::new(),
            blame: None,
            blame_oid: None,
            line_blame: Vec::new(),
            spans: Vec::new(),
            blocks: Vec::new(),
            block_anchors: Vec::new(),
            blocks_seen: 0,
            folds: Default::default(),
            told_folds: Default::default(),
            go_to: None,
            parsed_version: None,
            scroll: SmoothScroll::new(EditorSettings::default().line_height),
            hscroll: SmoothScroll::free(defaults.font_size),
            widest: 0.,
            remeasure: false,
            reveal_x: None,
            vbar: ScrollBar::vertical(),
            hbar: ScrollBar::horizontal(),
            minimap: Default::default(),
            minimap_on: false,
            line_h: EditorSettings::default().line_height,
            language: None,
            theme,
            hover: None,
            hover_gen: 0,
            aim_gen: 0,
            pointer_line: None,
            blame_resting: false,
            blame_gen: 0,
            hover_focus: None,
            rename: None,
            completion: None,
            completion_gen: 0,
            actions: None,
            inlay: Default::default(),
            _observe: observe,
        };
        // New diagnostics redraw the file; a server ready gives its hints.
        if let Some(lsp) = Lsp::global(cx) {
            cx.observe(&lsp, |this, _, cx| {
                this.inlay_servers_changed(cx);
                cx.notify();
            })
            .detach();
        }
        // A commit, a checkout or a staging may change what HEAD holds.
        if let Some(git) = Git::global(cx) {
            cx.observe(&git, |this, _, cx| this.read_base(cx)).detach();
        }
        // A file type association changed: colors in the new language.
        cx.observe_global::<registry::Registry>(|this, cx| {
            let language = buffers::language_of(&this.buffer.read(cx).path, cx).map(Language::id);
            if this.mode == Mode::File && language != this.language {
                this.refresh(cx);
            }
        })
        .detach();
        editor.refresh(cx);
        editor.read_base(cx);
        let me = cx.entity().downgrade();
        cx.default_global::<TextEdits>().0.push(me);
        editor
    }

    /// Lines a page moves: what fits in the view, less one for context.
    fn page_lines(&self) -> usize {
        ((self.area.get().size.height.as_f32() / self.line_h) as usize).saturating_sub(1).max(1)
    }

    pub fn motion(&mut self, m: Motion, extend: bool, cx: &mut Context<Self>) {
        if !extend && matches!(m, Motion::Up | Motion::Down) && self.completion_key(if m == Motion::Up { "up" } else { "down" }, cx) {
            return;
        }
        let m = match m {
            Motion::PageUp(_) => Motion::PageUp(self.page_lines()),
            Motion::PageDown(_) => Motion::PageDown(self.page_lines()),
            m => m,
        };
        self.edit.motion(&self.buffer.read(cx).buffer, m, extend);
        self.close_completion(cx);
        self.marked = None;
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Why the file is read-only, when it could not be read as text.
    fn unreadable<'a>(&self, cx: &'a App) -> Option<&'a str> {
        self.buffer.read(cx).unreadable.as_deref()
    }

    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.unreadable(cx).is_some() {
            return;
        }
        let text = if self.mode == Mode::Field { one_line(text) } else { text.into() };
        let text = text.as_ref();
        let buffer = self.buffer.clone();
        buffer.update(cx, |f, cx| {
            if let Err(e) = self.edit.insert(&mut f.buffer, Author::User, text) {
                eprintln!("scroll: edit failed: {e}");
            }
            cx.notify();
        });
        self.refilter(cx);
        self.reveal_caret(cx);
        cx.notify();
    }

    pub fn delete(&mut self, d: Delete, cx: &mut Context<Self>) {
        if self.unreadable(cx).is_some() {
            return;
        }
        let buffer = self.buffer.clone();
        buffer.update(cx, |f, cx| {
            if let Err(e) = self.edit.delete(&mut f.buffer, Author::User, d) {
                eprintln!("scroll: edit failed: {e}");
            }
            cx.notify();
        });
        self.refilter(cx);
        self.marked = None;
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Copies the selections (Cut also deletes them). Nothing selected: the
    /// whole line, with its line break, as most editors do.
    pub fn copy(&mut self, cut: bool, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        if self.edit.selections().iter().all(|s| s.is_empty()) {
            let line = b.line_of(self.edit.primary().head);
            let range = b.line_start(line)..b.line_start(line + 1);
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(b.slice(range.clone())));
            if cut {
                self.edit.set_selections(b, vec![Selection::new(range.start, range.end)]);
                self.delete(Delete::Back, cx);
            }
            return;
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(self.edit.selected_text(b)));
        if cut {
            self.delete(Delete::Back, cx);
        }
    }

    /// With as many lines as carets, each caret gets one line.
    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        // A prompt takes images and files as attachments; a file takes text only.
        if self.mode == Mode::Prompt {
            for entry in item.entries() {
                match entry {
                    gpui::ClipboardEntry::Image(image) => return cx.emit(EditorEvent::PasteImage(image.clone())),
                    gpui::ClipboardEntry::ExternalPaths(paths) => return cx.emit(EditorEvent::PasteFiles(paths.paths().to_vec())),
                    gpui::ClipboardEntry::String(_) => {}
                }
            }
            // File managers put copied files on the clipboard as `file://` lines.
            if let Some(text) = item.text() {
                let paths: Option<Vec<_>> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| file_uri_path(l.trim())).collect();
                if let Some(paths) = paths.filter(|p| !p.is_empty()) {
                    return cx.emit(EditorEvent::PasteFiles(paths));
                }
            }
        }
        let Some(text) = item.text() else { return };
        let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
        let carets = self.edit.selections().len();
        if carets > 1 && lines.len() == carets && self.unreadable(cx).is_none() {
            let buffer = self.buffer.clone();
            buffer.update(cx, |f, cx| {
                if let Err(e) = self.edit.insert_each(&mut f.buffer, Author::User, &lines) {
                    eprintln!("scroll: edit failed: {e}");
                }
                cx.notify();
            });
            self.reveal_caret(cx);
            cx.notify();
        } else {
            self.insert(&text, cx);
        }
    }

    /// Runs a selection command that may add a caret, and brings what it
    /// returns into view.
    fn add_carets(&mut self, add: impl FnOnce(&mut EditState, &yaat_core::text::buffer::Buffer) -> Option<usize>, cx: &mut Context<Self>) {
        let at = add(&mut self.edit, &self.buffer.read(cx).buffer);
        self.open_folds_at_carets(cx);
        self.marked = None;
        self.reveal_offset(at.unwrap_or(self.edit.primary().head), cx);
        cx.notify();
    }

    /// Selects `range` (byte offsets, clamped to the text).
    pub fn select_range(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let (start, end) = (range.start.min(b.len()), range.end.min(b.len()));
        self.edit.set_selections(b, vec![Selection::new(start, end)]);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.edit.select_all(&self.buffer.read(cx).buffer);
        cx.notify();
    }

    /// Undo (or redo) the user's last step in this buffer. Agents' changes
    /// are not touched: they are kept or reverted through review.
    pub fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        let buffer = self.buffer.clone();
        buffer.update(cx, |f, cx| {
            let result = if redo {
                self.edit.redo(&mut f.buffer, &Author::User)
            } else {
                self.edit.undo(&mut f.buffer, &Author::User)
            };
            if let Err(e) = result {
                eprintln!("scroll: cannot {}: {e}", if redo { "redo" } else { "undo" });
            }
            cx.notify();
        });
        self.close_completion(cx);
        self.marked = None;
        self.reveal_caret(cx);
        cx.notify();
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            if let Err(e) = f.save() {
                eprintln!("scroll: cannot save {}: {e}", f.path.display());
            }
            cx.notify();
        });
    }

    /// Formats the file as its language server would, as one undo step,
    /// then saves when `save`. No server, or one that cannot format: just
    /// the save. Typing before the answer comes drops it.
    pub fn format(&mut self, save: bool, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let client = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path));
        let (Some(client), Mode::File, None) = (client, self.mode, self.unreadable(cx)) else {
            if save {
                self.save(cx);
            }
            return;
        };
        let b = &self.buffer.read(cx).buffer;
        let (text, version) = (b.text(), b.version());
        let spaces = !text.lines().any(|l| l.starts_with('\t'));
        let width = registry::settings::<EditorSettings>(cx, self.language).tab_width() as u32;
        cx.spawn(async move |this, cx| {
            let edits = client.formatting(&path, width, spaces).await;
            this.update(cx, |e, cx| {
                match edits {
                    Ok(edits) if !edits.is_empty() && e.buffer.read(cx).buffer.version() == version => {
                        let formatted = yaat_lsp::apply_edits(&text, &edits, client.encoding());
                        // The smallest change, so carets and review hunks stay put.
                        let changes = yaat_core::text::buffer::diff_changes(&text, &formatted);
                        let buffer = e.buffer.clone();
                        buffer.update(cx, |f, cx| {
                            if let Err(err) = f.buffer.edit(Author::User, changes) {
                                eprintln!("scroll: format failed: {err}");
                            }
                            cx.notify();
                        });
                        e.edit.sync(&e.buffer.read(cx).buffer);
                    }
                    Ok(_) => {}
                    Err(err) => eprintln!("scroll: cannot format {}: {err:#}", path.display()),
                }
                if save {
                    e.save(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Enter: a new line indented like the current one.
    pub fn newline(&mut self, cx: &mut Context<Self>) {
        if self.mode == Mode::Field {
            return;
        }
        let b = &self.buffer.read(cx).buffer;
        let start = b.line_start(b.line_of(self.edit.primary().head));
        let indent: String = b
            .slice(start..b.line_end(b.line_of(start)))
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        self.insert(&format!("\n{indent}"), cx);
    }

    /// Tab: indents with what the line already uses (a tab, else four
    /// spaces). In a field it moves to the next field.
    pub fn tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion_key("tab", cx) {
            return;
        }
        if self.mode == Mode::Field {
            return window.focus_next(cx);
        }
        let width = registry::settings::<EditorSettings>(cx, self.language).tab_width();
        let b = &self.buffer.read(cx).buffer;
        let start = b.line_start(b.line_of(self.edit.primary().head));
        // A file indented with tabs keeps getting tabs.
        let tabs = b.char_at(start) == Some('\t');
        if self.edit.spans_lines(b) {
            let unit = if tabs { "\t".to_string() } else { " ".repeat(width) };
            return self.edit_lines(cx, move |e, b| e.indent(b, Author::User, &unit));
        }
        if self.unreadable(cx).is_some() {
            return;
        }
        let buffer = self.buffer.clone();
        buffer.update(cx, |f, cx| {
            if let Err(e) = self.edit.tab_to_stop(&mut f.buffer, Author::User, width, tabs) {
                eprintln!("yaat: edit failed: {e}");
            }
            cx.notify();
        });
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Shift Tab: the selected lines one level out. In a field, the previous field.
    pub fn tab_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Field {
            return window.focus_prev(cx);
        }
        let width = registry::settings::<EditorSettings>(cx, self.language).tab_width();
        self.edit_lines(cx, move |e, b| e.outdent(b, Author::User, width));
    }

    /// Ctrl /: the selected lines commented out, or back in.
    pub fn toggle_comment(&mut self, cx: &mut Context<Self>) {
        let Some(prefix) = buffers::language_of(&self.buffer.read(cx).path, cx).and_then(Language::line_comment) else {
            return;
        };
        self.edit_lines(cx, |e, b| e.toggle_comment(b, Author::User, prefix));
    }

    /// Runs a whole-line edit of the selections as the user.
    fn edit_lines(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut EditState, &mut yaat_core::text::buffer::Buffer) -> Result<Option<yaat_core::text::buffer::TxId>, yaat_core::text::buffer::EditError>,
    ) {
        if self.mode == Mode::Field || self.unreadable(cx).is_some() {
            return;
        }
        let buffer = self.buffer.clone();
        buffer.update(cx, |f, cx| {
            if let Err(e) = run(&mut self.edit, &mut f.buffer) {
                eprintln!("scroll: edit failed: {e}");
            }
            cx.notify();
        });
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Rebuilds lines, hunks and rows from the buffer; re-parses colors when
    /// the text changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        // An edit moves the text from under a hover card.
        if self.hover.take().is_some() {
            self.hover_gen += 1;
        }
        // New text gets its inlay hints a moment later.
        self.request_inlay_hints(cx);
        let file = self.buffer.read(cx);
        let b = &file.buffer;
        let text = b.text();
        let version = b.version();
        // Selections follow changes made by others (agents, other views).
        self.edit.sync(b);
        self.fresh.sync(b, Instant::now(), (motion::TEXT_IN + motion::TEXT_STAGGER_MAX).mul_f32(self.motion_scale));
        self.lines = (0..b.line_count()).map(|i| SharedString::from(b.slice(b.line_start(i)..b.line_end(i)))).collect();
        // Blocks, and the folds on them, follow edits until the next parse lands.
        let history = b.history();
        if self.blocks_seen < history.len() && !self.blocks.is_empty() {
            let mut folds = std::collections::BTreeSet::new();
            for (k, (open, close)) in self.blocks.iter_mut().zip(&mut self.block_anchors) {
                for tx in &history[self.blocks_seen..] {
                    (*open, *close) = (tx.map(*open, false), tx.map(*close, false));
                }
                let closes = k.hidden.end == k.last;
                let line = b.line_of(*open);
                if self.folds.contains(&k.line) {
                    folds.insert(line);
                }
                k.line = line;
                k.last = b.line_of(*close).max(line);
                k.hidden = line + 1..if closes { k.last } else { k.last + 1 };
            }
            self.folds = folds;
        }
        self.blocks_seen = history.len();
        let mut hunks: Vec<Hunk> = b.sessions_in_review().flat_map(|s| b.hunks(s)).collect();
        hunks.sort_by_key(|h| (h.current_lines.start, h.session.clone()));
        // Git marks, but not on an agent's change in review: review shows it.
        let in_review: Vec<_> = hunks.iter().map(|h| h.current_lines.clone()).collect();
        self.base_text = self.base.clone().map(|b| core_git::as_checked_out(b, &text)).unwrap_or_default();
        self.git_hunks = if self.base.is_some() { core_git::hunks(&self.base_text, &text) } else { Vec::new() };
        self.git_marks = core_git::marks(&self.git_hunks, &text, &in_review);
        if self.peeked().is_none() {
            self.peek = None;
        }
        self.line_blame = self.blame.as_ref().map(|b| b.map(&text)).unwrap_or_default();

        // A fold over an agent's change opens: the change is to be seen.
        let blocks = &self.blocks;
        self.folds.retain(|&l| {
            let Some(k) = blocks.iter().find(|k| k.line == l) else { return true };
            !hunks.iter().any(|h| k.hidden.start <= h.current_lines.end && h.current_lines.start < k.hidden.end)
        });
        let folded = if self.mode == Mode::File { self.folded() } else { Vec::new() };
        self.edit.set_folded(folded.clone());
        let lines = &self.lines;
        let shown = |ix: &usize| !folded.iter().any(|r| r.contains(ix));
        let line = |ix: usize, changed| Row::Line { ix, changed, start: 0, end: lines[ix].len() };
        let mut rows = Vec::with_capacity(lines.len() + hunks.len() * 3);
        let mut next_line = 0;
        for (hi, h) in hunks.iter().enumerate() {
            let start = h.current_lines.start.min(lines.len());
            rows.extend((next_line..start.max(next_line)).filter(shown).map(|ix| line(ix, false)));
            next_line = next_line.max(start);
            rows.push(Row::Bar(hi));
            if let Some(base) = b.baseline(&h.session) {
                rows.extend(base[h.base.clone()].lines().map(|l| Row::Removed(l.to_string().into())));
            }
            let end = h.current_lines.end.min(lines.len());
            rows.extend((next_line..end).map(|ix| line(ix, true)));
            next_line = next_line.max(end);
        }
        rows.extend((next_line..lines.len()).filter(shown).map(|ix| line(ix, false)));
        // Each conflict's Accept bar, above its first marker.
        self.conflicts = if self.mode == Mode::File && text.contains("<<<<<<<") {
            core_git::conflicts(&text)
        } else {
            Vec::new()
        };
        for (k, c) in self.conflicts.iter().enumerate().rev() {
            if let Some(at) = rows.iter().position(|r| matches!(r, Row::Line { ix, .. } if *ix == c.start)) {
                rows.insert(at, Row::ConflictBar(k));
            }
        }
        // The peeked git hunk: its bar, then the index's lines, above its own.
        if let Some(h) = self.peeked() {
            let at = rows
                .iter()
                .position(|r| matches!(r, Row::Line { ix, .. } if *ix >= h.current_lines.start))
                .unwrap_or(rows.len());
            let old = self.base_text[h.head.clone()].lines().map(|l| Row::Removed(l.to_string().into()));
            rows.splice(at..at, std::iter::once(Row::GitBar).chain(old));
        }
        self.hunks = hunks;
        // Measured again from what the next frame draws.
        self.remeasure = true;
        // A file type association changed in the settings: parse again.
        let language = buffers::language_of(&file.path, cx);
        let retyped = self.language != language.map(Language::id);
        self.language = language.map(Language::id);
        if retyped && language.is_none() {
            self.spans.clear();
        }
        self.set_rows(rows, cx);

        if self.parsed_version != Some(version) {
            // Typing hides the caret's blame until the text rests.
            self.blame_resting = false;
            self.blame_gen += 1;
            let generation = self.blame_gen;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BLAME_REST).await;
                this.update(cx, |e, cx| {
                    if e.blame_gen == generation {
                        e.blame_resting = true;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        if self.parsed_version != Some(version) || retyped {
            self.parsed_version = Some(version);
            if let Some(language) = language {
                // Parse off the main thread; old colors stay until it lands.
                cx.spawn(async move |this, cx| {
                    let (spans, blocks) = cx
                        .background_executor()
                        .spawn(async move { (syntax::highlight(language, &text), syntax::blocks(language, &text)) })
                        .await;
                    this.update(cx, |this, cx| {
                        if this.parsed_version == Some(version) {
                            this.spans = spans.unwrap_or(std::mem::take(&mut this.spans));
                            if let Some(blocks) = blocks {
                                let b = &this.buffer.read(cx).buffer;
                                this.block_anchors = blocks.iter().map(|k| (b.line_start(k.line), b.line_start(k.last))).collect();
                                this.blocks_seen = b.history().len();
                                this.blocks = blocks;
                                // A fold whose block is gone goes too.
                                let lines = &this.blocks;
                                this.folds.retain(|l| lines.binary_search_by_key(l, |k| k.line).is_ok());
                            }
                            if !this.folds.is_empty() || this.folds != this.told_folds {
                                this.refresh(cx);
                            }
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        if self.folds != self.told_folds {
            self.told_folds = self.folds.clone();
            cx.emit(EditorEvent::Folds(self.folds.iter().copied().collect()));
        }
        cx.notify();
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Takes the rows `refresh` built, a row per line. A prompt wraps its
    /// lines to the field's width; a file keeps a row per line.
    fn set_rows(&mut self, rows: Vec<Row>, cx: &App) {
        let width = self.area.get().size.width.as_f32() - self.gutter_w() - CARET_ROOM;
        self.wrap_w = width;
        self.rows = if self.mode == Mode::Prompt && width > 0. {
            let mut wrapper = cx.text_system().line_wrapper(font(self.font_family.clone()), px(self.font_size));
            let mut wrapped = Vec::with_capacity(rows.len());
            for row in rows {
                let Row::Line { ix, changed, .. } = row else {
                    wrapped.push(row);
                    continue;
                };
                let text = &self.lines[ix];
                let mut start = 0;
                for b in wrapper.wrap_line(&[gpui::LineFragment::text(text)], px(width), gpui::IndentAdjustment::NoIndent) {
                    wrapped.push(Row::Line { ix, changed, start, end: b.ix });
                    start = b.ix;
                }
                wrapped.push(Row::Line { ix, changed, start, end: text.len() });
            }
            wrapped
        } else {
            rows
        };
        let mut line_rows = vec![None; self.lines.len()];
        for (r, row) in self.rows.iter().enumerate().rev() {
            if let Row::Line { ix, .. } = row {
                line_rows[*ix] = Some(r);
            }
        }
        // A folded line is drawn as the row of the line it hangs from.
        self.line_rows = line_rows
            .into_iter()
            .scan(0, |last, r| {
                *last = r.unwrap_or(*last);
                Some(*last)
            })
            .collect();
        // A file scrolls its last line to the top; a prompt only what overflows
        // its rows, or a second line scrolls the first out of a box that shows both.
        let hidden = match self.mode {
            Mode::File => self.rows.len().saturating_sub(1),
            Mode::Prompt => self.rows.len().saturating_sub(PROMPT_MAX_ROWS),
            Mode::Field => 0,
        };
        self.scroll.set_max(hidden as f32 * self.line_h);
    }

    /// The row a column of a line is drawn on, and where that row starts in the line.
    /// At a wrap, the caret sits at the start of the next row.
    fn row_of(&self, line: usize, col: usize) -> (usize, usize) {
        let Some(&first) = self.line_rows.get(line) else { return (0, 0) };
        let mut r = first;
        while let Some(Row::Line { ix, start, .. }) = self.rows.get(r + 1)
            && *ix == line
            && *start <= col
        {
            r += 1;
        }
        match self.rows.get(r) {
            Some(Row::Line { start, .. }) => (r, *start),
            _ => (r, 0),
        }
    }

    /// The line takes more than one row.
    fn wrapped(&self, line: usize) -> bool {
        matches!(self.line_rows.get(line).and_then(|&r| self.rows.get(r)), Some(Row::Line { end, .. }) if *end < self.lines[line].len())
    }

    /// Where a column of a line is drawn: its row and x, before motion.
    fn place(&self, line: usize, col: usize, window: &Window) -> (usize, f32) {
        let (row, start) = self.row_of(line, col);
        let end = match self.rows.get(row) {
            Some(Row::Line { end, .. }) => *end,
            _ => start,
        };
        let Some(text) = self.lines.get(line) else { return (row, 0.) };
        let piece = if start == 0 && end == text.len() { text.clone() } else { SharedString::from(text[start..end].to_string()) };
        let x = if piece.is_empty() { 0. } else { self.shape(&piece, window).x_for_index(col.saturating_sub(start).min(piece.len())).as_f32() };
        (row, x)
    }

    /// Long lines run past the edge and scroll sideways; a prompt wraps them.
    fn scrolls_x(&self) -> bool {
        self.mode != Mode::Prompt
    }

    /// How far the text is scrolled sideways.
    fn x_offset(&self) -> f32 {
        if self.scrolls_x() { self.hscroll.offset() } else { 0. }
    }

    /// How wide the text shows, right of the gutter.
    fn text_w(&self) -> f32 {
        let minimap = if self.minimap_shown() { minimap::WIDTH } else { 0. };
        self.area.get().size.width.as_f32() - self.gutter_w() - minimap
    }

    fn gutter_w(&self) -> f32 {
        match self.mode {
            Mode::File => 9. * (self.lines.len().max(1).ilog10() as f32 + 1.) + 28.,
            Mode::Prompt | Mode::Field => 0.,
        }
    }

    /// Space above the first row.
    fn pad(&self) -> f32 {
        match self.mode {
            Mode::File => metrics::GAP,
            Mode::Prompt => 8.,
            // Its owner pads the box.
            Mode::Field => 0.,
        }
    }

    /// Lays out one line in the code font, for caret and hit positions.
    fn shape(&self, text: &SharedString, window: &Window) -> ShapedLine {
        let run = TextRun {
            len: text.len(),
            font: font(self.font_family.clone()),
            color: self.theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(text.clone(), px(self.font_size), &[run], None)
    }

    /// The buffer offset under a window position: the nearest character
    /// boundary on the nearest line.
    fn offset_at(&self, position: gpui::Point<Pixels>, window: &Window, cx: &Context<Self>) -> usize {
        let area = self.area.get();
        let y = (position.y - area.origin.y).as_f32() - self.pad() + self.scroll.offset();
        let row = ((y / self.line_h).floor().max(0.) as usize).min(self.rows.len().saturating_sub(1));
        // A review row (removed lines, bar) resolves to the next line, else the one before.
        let (line, start, end) = (row..self.rows.len())
            .chain((0..row).rev())
            .find_map(|r| match self.rows[r] {
                Row::Line { ix, start, end, .. } => Some((ix, start, end)),
                _ => None,
            })
            .unwrap_or((0, 0, 0));
        let b = &self.buffer.read(cx).buffer;
        let Some(text) = self.lines.get(line) else { return 0 };
        let piece = SharedString::from(text[start..end.min(text.len())].to_string());
        let x = (position.x - area.origin.x).as_f32() - self.gutter_w() + self.x_offset();
        let column_at = |x: f32| if piece.is_empty() { 0 } else { self.shape(&piece, window).closest_index_for_x(px(x.max(0.))) };
        // Hints sit between characters in a whole line (a file's never wrap).
        let column = if start == 0 && end >= text.len() { self.column_past_hints(line, x, column_at, window) } else { column_at(x) };
        // A click past a wrapped row's end lands before the wrap, not on the next row.
        let wrapped = end < text.len();
        let column = if wrapped && column >= piece.len() { piece.char_indices().last().map_or(0, |(i, _)| i) } else { column };
        b.line_start(line) + start + column.min(piece.len())
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.hide_hover(cx);
        self.close_completion(cx);
        let at = self.offset_at(e.position, window, cx);
        // Ctrl click goes to the definition of what is clicked.
        if e.modifiers.control && self.mode == Mode::File && e.click_count == 1 {
            let b = &self.buffer.read(cx).buffer;
            self.edit.set_selections(b, vec![Selection::caret(at)]);
            self.definition_at(at, cx);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let b = &self.buffer.read(cx).buffer;
        match e.click_count {
            2 => self.edit.select_word(b, at),
            n if n >= 3 => self.edit.select_line(b, at),
            // Alt click adds a caret, or takes one away.
            _ if e.modifiers.alt => {
                self.edit.toggle_caret(b, at);
                cx.stop_propagation();
                cx.notify();
                return;
            }
            _ if e.modifiers.shift => {
                let anchor = self.edit.primary().anchor;
                self.edit.set_selections(b, vec![Selection::new(anchor, at)]);
            }
            _ => self.edit.set_selections(b, vec![Selection::caret(at)]),
        }
        self.dragging = true;
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            if e.pressed_button.is_none() {
                self.hover_move(e.position, window, cx);
            }
            return;
        }
        let at = self.offset_at(e.position, window, cx);
        let anchor = self.edit.primary().anchor;
        self.edit.set_selections(&self.buffer.read(cx).buffer, vec![Selection::new(anchor, at)]);
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Scrolls so the caret stays in view, with a line of margin.
    pub fn reveal_caret(&mut self, cx: &gpui::App) {
        self.reveal_offset(self.edit.primary().head, cx);
    }

    fn reveal_offset(&mut self, at: usize, cx: &gpui::App) {
        let b = &self.buffer.read(cx).buffer;
        let line = b.line_of(at);
        if line >= self.line_rows.len() {
            return;
        }
        if self.scrolls_x() {
            self.reveal_x = Some(at);
        }
        let (row, _) = self.row_of(line, at - b.line_start(line));
        let height = self.area.get().size.height.as_f32() - 2. * self.pad();
        if height > 0. {
            self.scroll.reveal(row as f32 * self.line_h, height, self.line_h, Instant::now());
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(self.line_h));
        let (dx, dy) = (-delta.x.as_f32(), -delta.y.as_f32());
        if dy != 0. {
            self.scroll.scroll_by(dy, event.delta.precise(), Instant::now());
        }
        // Sideways: a touchpad's horizontal swipe, or Shift with a wheel
        // (the platform turns it into horizontal deltas).
        if dx != 0. && self.scrolls_x() {
            self.hscroll.scroll_by(dx, event.delta.precise(), Instant::now());
        }
        if event.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
            self.hscroll.settle();
        }
        cx.notify();
    }
}
