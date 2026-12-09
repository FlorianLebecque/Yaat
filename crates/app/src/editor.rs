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
mod completion;
mod inlay;
mod minimap;
pub mod buffers;
pub mod encoding;

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnimationExt as _,
    App, Bounds, Context, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, FontStyle,
    Global, HighlightStyle, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    ContentMask, ScrollEvent, ShapedGlyph, ShapedLine, SharedString, Subscription, TextRun, TouchPhase,
    UTF16Selection, WeakEntity, Window, canvas, div, font, point, prelude::*, px, size,
};
use yaat_core::{
    text::buffer::Author,
    text::editing::{Delete, EditState, Motion, Selection},
    text::fresh::Fresh,
    vcs::git::{self as core_git, Mark},
    text::review::Hunk,
    text::text_file,
    text::syntax::{self, Block, Kind, Language, LineSpans},
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, Surfaces, button, line},
    menu::{AIM_DELAY, in_safe_zone},
    motion::{self, Enter, Glide},
    scroll::SmoothScroll,
    scrollbar::{BarMark, ScrollBar},
    theme::{Syntax, fonts, metrics, space},
};

use serde::{Deserialize, Serialize};

use yaat_lsp::{Encoding, FileEdits, Position, Renamable, Severity};

use crate::{
    editor::buffers::FileBuffer,
    git::Git,
    lang::lsp::Lsp,
    render::markdown::{self as md_view, Markdown},
    shell::registry::{self, Module, Registry, StatusSide},
    render::text_select::Selectable,
};

/// How long the pointer rests on code before its hover card shows.
const HOVER_DELAY: Duration = Duration::from_millis(450);
/// The hover card's widest, and its gap below the pointer.
const HOVER_W: f32 = 520.;
/// Go to line's field, over the file's top right.
const GO_TO_W: f32 = 280.;
const HOVER_GAP: f32 = 14.;
/// The rename box's width.
const RENAME_W: f32 = 280.;
/// A problem's underline: its thickness, and how far above the row's bottom.
const UNDERLINE_H: f32 = 1.5;
const UNDERLINE_INSET: f32 = 2.;
/// A git mark's bar width, and the height of the notch where lines were removed.
const GIT_MARK_W: f32 = 3.;
const GIT_NOTCH_H: f32 = 3.;
/// How strongly a conflict's sides are tinted.
const CONFLICT_TINT: f32 = 0.14;
/// Spaces between a line's end and its blame.
const BLAME_GAP: f32 = 4.;
/// How wide a git mark takes clicks.
const GIT_MARK_HIT: f32 = 10.;

/// What the pointer rests on: the problems there and what the language
/// server says of the word.
struct HoverCard {
    /// The word it is about (byte range in the text), and where the pointer was.
    word: std::ops::Range<usize>,
    at: gpui::Point<Pixels>,
    /// Each problem's severity and readable message (Markdown, parsed).
    problems: Vec<(Severity, String, yaat_core::rendered::markdown::Doc)>,
    doc: Option<(String, yaat_core::rendered::markdown::Doc)>,
    /// Its text, selectable to copy.
    select: Selectable,
    /// Where it was drawn last frame: the target of menu aim.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Menu aim: where the pointer last was on the word, the corner of the
    /// safe zone toward the card. None once the pointer reached the card.
    aim_from: Option<gpui::Point<Pixels>>,
}

/// The rename box: a field under the symbol, filled with its name.
struct RenameBox {
    field: Entity<Editor>,
    /// The symbol, as the server counts, and its name when the box opened.
    at: Position,
    name: String,
    /// Its top left corner in the window.
    anchor: gpui::Point<Pixels>,
    /// The server would not rename: why.
    error: Option<SharedString>,
    _subscriptions: [Subscription; 2],
}

/// Per line: its worst problem, and each problem's byte range in it.
type LineProblems = std::collections::HashMap<usize, (Severity, Vec<(std::ops::Range<usize>, Severity)>)>;

/// A problem's colour: errors in the theme's red, warnings in its warning
/// hue, the rest faint.
pub(crate) fn severity_color(t: &Theme, s: Severity) -> Hsla {
    match s {
        Severity::Error => t.ansi[1],
        Severity::Warning => t.warning,
        Severity::Info | Severity::Hint => t.text_faint,
    }
}

/// `"editor"` settings; per-language sections apply (`"[rust]": { "editor": … }`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    /// Unset: the theme's code font.
    pub font_family: Option<String>,
    pub font_size: f32,
    /// Row height in pixels; scrolling snaps to it.
    pub line_height: f32,
    /// How long text motion takes (fades, gaps, slides, the caret's glide):
    /// 1 as designed, 2 twice as long, 0 off.
    pub motion: f32,
    /// The band behind each line holding a caret.
    pub line_highlight: LineHighlight,
    /// Vertical guides down each block of code.
    pub guides: Guides,
    /// The file's outline down the right edge of a file tab.
    pub minimap: bool,
    /// Ctrl S formats the file with its language server first.
    pub format_on_save: bool,
    /// The language server's labels inside the code: types, parameter names.
    pub inlay_hints: bool,
    /// Columns between tab stops: Tab goes to the next, Shift Tab takes
    /// back as many spaces, the formatter indents by it.
    pub tab_size: f64,
}

impl EditorSettings {
    pub fn tab_width(&self) -> usize {
        self.tab_size.round().clamp(1., 16.) as usize
    }
}

/// Which blocks `editor.guides` draws a guide down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Guides {
    None,
    /// Only the block around the caret.
    Active,
    #[default]
    All,
}

/// Where `editor.line_highlight` draws the caret line's band.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineHighlight {
    None,
    Gutter,
    Line,
    #[default]
    All,
}

/// How long text motion takes, from `editor.motion`: 0 with reduced motion.
pub fn motion_scale(settings: &EditorSettings, cx: &App) -> f32 {
    if cx.reduce_motion() { 0. } else { settings.motion.clamp(0., 4.) }
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { font_family: None, font_size: fonts::CODE_SIZE, line_height: 22., motion: 1., line_highlight: LineHighlight::All, guides: Guides::All, minimap: true, format_on_save: false, inlay_hints: true, tab_size: 4. }
    }
}

impl EditorSettings {
    /// The code font: the one set, else the theme's.
    pub fn font(&self, theme: &Theme) -> String {
        self.font_family.clone().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| theme.style.font_code.into())
    }
}

impl yaat_core::settings::Settings for EditorSettings {
    const NAMESPACE: &'static str = "editor";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field { key: "font_family", title: "Font", help: "", kind: Kind::Text { placeholder: "The theme's code font" } },
            Field {
                key: "font_size",
                title: "Font size",
                help: "",
                kind: Kind::Number { min: 6., max: 72., step: 1., from: fonts::CODE_SIZE as f64 },
            },
            Field {
                key: "line_height",
                title: "Line height",
                help: "Row height in pixels; scrolling snaps to it.",
                kind: Kind::Number { min: 10., max: 60., step: 1., from: 22. },
            },
            Field {
                key: "motion",
                title: "Text motion",
                help: "How long text motion takes: 1 as designed, 2 twice as long, 0 off.",
                kind: Kind::Number { min: 0., max: 4., step: 0.25, from: 1. },
            },
            Field {
                key: "line_highlight",
                title: "Caret line",
                help: "The band behind each line holding a caret: across the line numbers, the text, both, or none.",
                kind: Kind::Choice(&["all", "line", "gutter", "none"]),
            },
            Field {
                key: "guides",
                title: "Block guides",
                help: "A line down each block of code, from where it opens to where it closes; the one around the caret in the accent.",
                kind: Kind::Choice(&["all", "active", "none"]),
            },
            Field {
                key: "minimap",
                title: "Minimap",
                help: "The file's outline down the right edge of a file tab, the part on screen as a band; click or drag it to scroll.",
                kind: Kind::Toggle,
            },
            Field {
                key: "format_on_save",
                title: "Format on save",
                help: "Saving formats the file first, as its language server would (Format Document, Ctrl Shift I).",
                kind: Kind::Toggle,
            },
            Field {
                key: "tab_size",
                title: "Tab size",
                help: "Columns between tab stops: Tab lines text up on them, from anywhere in a line.",
                kind: Kind::Number { min: 1., max: 16., step: 1., from: 4. },
            },
            Field {
                key: "inlay_hints",
                title: "Inlay hints",
                help: "Types and parameter names from the language server, faint inside the code.",
                kind: Kind::Toggle,
            },
        ]
    };
}

pub struct EditorModule;

impl Module for EditorModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<EditorSettings>();
        r.settings::<crate::editor::buffers::FilesSettings>();
        // Where the caret is, in the file shown: "Ln 12, Col 5", with what is selected.
        r.status_item("editor.position", StatusSide::Right, |_, cx| {
            let editor = active(cx)?;
            let e = editor.read(cx);
            let b = &e.buffer.read(cx).buffer;
            let head = e.edit.primary().head;
            let line = b.line_of(head);
            let col = b.slice(b.line_start(line)..head).chars().count();
            let selected: usize = e.edit.selections().iter().map(|s| b.slice(s.range()).chars().count()).sum();
            let n = e.edit.selections().len();
            let mut label = if n > 1 { format!("{n} selections") } else { format!("Ln {}, Col {}", line + 1, col + 1) };
            if selected > 0 {
                label.push_str(&format!(" ({selected} selected)"));
            }
            Some(div().child(label).into_any_element())
        })
        .order(30)
        .command("edit.go_to_line");
        // Editing commands act on the focused text field; their keys are
        // bound in its `TextEdit` key context only.
        let motions: [(&str, &str, &str, Motion); 12] = [
            ("left", "Left", "left", Motion::Left),
            ("right", "Right", "right", Motion::Right),
            ("up", "Up", "up", Motion::Up),
            ("down", "Down", "down", Motion::Down),
            ("word_left", "Word Left", "ctrl-left", Motion::WordLeft),
            ("word_right", "Word Right", "ctrl-right", Motion::WordRight),
            ("line_start", "Line Start", "home", Motion::LineStart),
            ("line_end", "Line End", "end", Motion::LineEnd),
            ("doc_start", "Document Start", "ctrl-home", Motion::DocStart),
            ("doc_end", "Document End", "ctrl-end", Motion::DocEnd),
            ("page_up", "Page Up", "pageup", Motion::PageUp(0)),
            ("page_down", "Page Down", "pagedown", Motion::PageDown(0)),
        ];
        for (id, title, key, m) in motions {
            edit_command(r, &format!("edit.move_{id}"), &format!("Move {title}"), key, move |e, _, cx| e.motion(m, false, cx));
            edit_command(r, &format!("edit.select_{id}"), &format!("Select {title}"), &format!("shift-{key}"), move |e, _, cx| {
                e.motion(m, true, cx)
            });
        }
        let deletes: [(&str, &str, &str, Delete); 4] = [
            ("backspace", "Delete Back", "backspace", Delete::Back),
            ("delete", "Delete Forward", "delete", Delete::Forward),
            ("delete_word_back", "Delete Word Back", "ctrl-backspace", Delete::WordBack),
            ("delete_word_forward", "Delete Word Forward", "ctrl-delete", Delete::WordForward),
        ];
        for (id, title, key, d) in deletes {
            edit_command(r, &format!("edit.{id}"), title, key, move |e, _, cx| e.delete(d, cx));
        }
        edit_command(r, "edit.newline", "New Line", "enter", |e, _, cx| e.enter(cx));
        edit_command(r, "edit.newline_always", "New Line", "shift-enter", |e, _, cx| e.newline(cx));
        edit_command(r, "edit.cancel", "Cancel", "escape", |e, _, cx| e.escape(cx));
        edit_command(r, "edit.tab", "Indent", "tab", |e, window, cx| e.tab(window, cx));
        edit_command(r, "edit.tab_back", "Outdent", "shift-tab", |e, window, cx| e.tab_back(window, cx));
        edit_command(r, "edit.toggle_comment", "Toggle Line Comment", "ctrl-/", |e, _, cx| e.toggle_comment(cx));
        edit_command(r, "edit.copy", "Copy", "ctrl-c", |e, _, cx| e.copy(false, cx));
        edit_command(r, "edit.cut", "Cut", "ctrl-x", |e, _, cx| e.copy(true, cx));
        edit_command(r, "edit.paste", "Paste", "ctrl-v", |e, _, cx| e.paste(cx));
        edit_command(r, "edit.select_all", "Select All", "ctrl-a", |e, _, cx| e.select_all(cx));
        // More carets: each edits like the first.
        edit_command(r, "edit.add_caret_above", "Add Caret Above", "ctrl-alt-up", |e, _, cx| e.add_carets(|s, b| s.add_caret_vertical(b, false), cx));
        edit_command(r, "edit.add_caret_below", "Add Caret Below", "ctrl-alt-down", |e, _, cx| e.add_carets(|s, b| s.add_caret_vertical(b, true), cx));
        edit_command(r, "edit.select_next_occurrence", "Select Next Occurrence", "ctrl-d", |e, _, cx| {
            e.add_carets(|s, b| s.select_next_occurrence(b), cx)
        });
        edit_command(r, "edit.select_all_occurrences", "Select All Occurrences", "ctrl-shift-l", |e, _, cx| {
            e.add_carets(|s, b| {
                s.select_all_occurrences(b);
                None
            }, cx)
        });
        edit_command(r, "edit.undo", "Undo", "ctrl-z", |e, _, cx| e.undo(false, cx));
        edit_command(r, "edit.redo", "Redo", "ctrl-shift-z", |e, _, cx| e.undo(true, cx));
        edit_command(r, "edit.redo_alt", "Redo", "ctrl-y", |e, _, cx| e.undo(true, cx));
        edit_command(r, "file.save", "Save", "ctrl-s", |e, _, cx| {
            let settings: EditorSettings = registry::settings(cx, e.language);
            if settings.format_on_save { e.format(true, cx) } else { e.save(cx) }
        });
        edit_command(r, "edit.format", "Format Document", "ctrl-shift-i", |e, _, cx| e.format(false, cx));
        // From the keyboard in a file, or a click on the caret's position in the status bar.
        r.command("edit.go_to_line", "Go to Line", |_, window, cx| {
            let editor = focused(window, cx).filter(|e| e.read(cx).mode == Mode::File).or_else(|| active(cx));
            if let Some(editor) = editor {
                editor.update(cx, |e, cx| e.open_go_to_line(window, cx));
            }
        })
        .key("ctrl-g");
        edit_command(r, "edit.fold", "Fold", "ctrl-{", |e, _, cx| e.fold(cx));
        edit_command(r, "edit.unfold", "Unfold", "ctrl-}", |e, _, cx| e.unfold(cx));
        edit_command(r, "edit.fold_all", "Fold All", "ctrl-k ctrl-0", |e, _, cx| e.fold_all(true, cx));
        edit_command(r, "edit.unfold_all", "Unfold All", "ctrl-k ctrl-j", |e, _, cx| e.fold_all(false, cx));
        edit_command(r, "edit.go_to_definition", "Go to Definition", "f12", |e, _, cx| {
            let at = e.edit.primary().head;
            e.definition_at(at, cx)
        });
        edit_command(r, "edit.rename", "Rename Symbol", "f2", |e, window, cx| {
            let at = e.edit.primary().head;
            e.rename_at(at, window, cx)
        });
        edit_command(r, "edit.complete", "Suggest Completions", "ctrl-space", |e, _, cx| e.request_completion(None, cx));
        edit_command(r, "edit.code_actions", "Code Actions…", "ctrl-.", |e, window, cx| {
            if e.mode == Mode::File {
                e.code_actions(window, cx)
            }
        });
        edit_command(r, "edit.find_references", "Find References", "shift-f12", |e, _, cx| {
            let at = e.edit.primary().head;
            e.references_at(at, cx)
        });
    }
}

/// Registers a command run on the focused text field.
fn edit_command(
    r: &mut Registry,
    id: &str,
    title: &str,
    key: &str,
    run: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) {
    r.command(id, title, move |_, window, cx| {
        if let Some(editor) = focused(window, cx) {
            editor.update(cx, |e, cx| run(e, window, cx));
        }
    })
    .key(key)
    .key_context("TextEdit");
}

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

/// Every live text field, so commands find the focused one.
#[derive(Default)]
struct TextEdits(Vec<WeakEntity<Editor>>);

impl Global for TextEdits {}

/// Go to line's field and what it listens to.
struct GoToLine {
    field: Entity<Editor>,
    _events: Subscription,
    _blur: Subscription,
}

/// A line, or `line:column`, both from 1; None when it is not one.
fn parse_line_column(text: &str) -> Option<(usize, usize)> {
    let mut parts = text.trim().splitn(2, [':', ',']);
    let line = parts.next()?.trim().parse::<usize>().ok()?;
    let column = match parts.next() {
        Some(c) => c.trim().parse::<usize>().ok()?,
        None => 1,
    };
    Some((line.max(1), column.max(1)))
}

#[test]
fn lines_and_columns_parse() {
    assert_eq!(parse_line_column("12"), Some((12, 1)));
    assert_eq!(parse_line_column(" 12:5 "), Some((12, 5)));
    assert_eq!(parse_line_column("0"), Some((1, 1)));
    assert_eq!(parse_line_column("x"), None);
}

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

/// Selected spans of a line (start, end, runs past its end) and its caret.
/// What a visible line draws over its text.
#[derive(Default)]
struct LineMarks {
    /// Selected byte spans, whether the selection runs past the line's end,
    /// and, while a caret glides along this line, its x and which edge it
    /// moves (true: the end), so the selection grows with it.
    selections: Vec<(usize, usize, bool, Option<(bool, f32)>)>,
    /// Text inserted a moment ago, by byte span, with how far faded in (0 to 1).
    fades: Vec<(std::ops::Range<usize>, f32)>,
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

fn to_utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

fn from_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (i, c) in text.char_indices() {
        if seen >= units {
            return i;
        }
        seen += c.len_utf16();
    }
    text.len()
}

/// A line's git mark, at the gutter's left edge where review's bar sits:
/// a bar for added (green) and changed (blue) lines, a red notch on the
/// line's top or bottom edge where lines were removed.
/// It opens the hunk inline on a click, over a wider strip than it shows.
fn git_mark(t: &Theme, mark: Mark, line_h: f32) -> gpui::Div {
    let bar = div().absolute().left(px(0.)).w(px(GIT_MARK_W));
    let bar = match mark {
        Mark::Added => bar.top(px(0.)).bottom(px(0.)).bg(t.ansi[2]),
        Mark::Changed => bar.top(px(0.)).bottom(px(0.)).bg(t.ansi[4]),
        Mark::DeletedAbove => bar.top(px(-GIT_NOTCH_H / 2.)).h(px(GIT_NOTCH_H)).w(px(line_h * 0.4)).bg(t.ansi[1]),
        Mark::DeletedBelow => bar.bottom(px(-GIT_NOTCH_H / 2.)).h(px(GIT_NOTCH_H)).w(px(line_h * 0.4)).bg(t.ansi[1]),
    };
    div().absolute().left(px(0.)).top(px(0.)).bottom(px(0.)).w(px(GIT_MARK_HIT)).cursor_pointer().child(bar)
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
        editor.refresh(cx);
        editor.read_base(cx);
        let me = cx.entity().downgrade();
        cx.default_global::<TextEdits>().0.push(me);
        editor
    }

    /// Reads the file as the index has it, off the UI thread; redraws its
    /// marks if that changed. Nothing for a scratch buffer or outside a repo.
    fn read_base(&mut self, cx: &mut Context<Self>) {
        let file = self.buffer.read(cx);
        if file.path.as_os_str().is_empty() {
            return;
        }
        let (path, format) = (file.path.clone(), file.format);
        let repo = Git::global(cx).and_then(|g| {
            let r = g.read(cx).repo_of(&path)?;
            Some((r.root.clone(), r.relative(&path)?, r.status.branch.oid.clone()))
        });
        let oid = repo.as_ref().and_then(|(_, _, oid)| oid.clone());
        self.repo_file = repo.map(|(root, rel, _)| (root, rel));
        // Blame again only when HEAD moved: edits are followed by mapping.
        if oid != self.blame_oid {
            self.blame_oid = oid.clone();
            self.read_blame(cx);
        }
        let Some((repo, rel)) = self.repo_file.clone() else {
            if self.base.take().is_some() {
                self.refresh(cx);
            }
            return;
        };
        cx.spawn(async move |this, cx| {
            let bytes = cx.background_executor().spawn(async move { core_git::index_bytes(&repo, &rel) }).await;
            let base = bytes.and_then(|b| text_file::decode_as(&b, format).ok()).map(|(text, _)| text);
            this.update(cx, |this, cx| {
                if this.base != base {
                    this.base = base;
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn read_blame(&mut self, cx: &mut Context<Self>) {
        let Some((repo, rel)) = self.repo_file.clone().filter(|_| self.blame_oid.is_some()) else {
            self.blame = None;
            return;
        };
        cx.spawn(async move |this, cx| {
            let blame = cx.background_executor().spawn(async move { core_git::blame(&repo, &rel).ok() }).await;
            this.update(cx, |this, cx| {
                this.blame = blame;
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Who last changed the line holding the caret: Some(None) when it
    /// changed since HEAD; None without a blame.
    pub fn caret_blame(&self, cx: &App) -> Option<Option<&core_git::Commit>> {
        self.blame_of(self.buffer.read(cx).buffer.line_of(self.edit.primary().head))
    }

    /// Who last changed `line` (None inside: not committed yet); None when
    /// the file has no blame.
    fn blame_of(&self, line: usize) -> Option<Option<&core_git::Commit>> {
        let blame = self.blame.as_ref()?;
        Some(self.line_blame.get(line).copied().flatten().map(|i| &blame.commits[i]))
    }

    /// Opens the git hunk marked on `line` inline (the index's lines, Revert,
    /// Stage), or closes it if open.
    fn toggle_peek(&mut self, line: usize, mark: Mark, cx: &mut Context<Self>) {
        let hit = |h: &&core_git::Hunk| {
            let r = &h.current_lines;
            r.contains(&line)
                || (r.is_empty() && (r.start == line || (mark == Mark::DeletedBelow && r.start > line)))
        };
        let start = self.git_hunks.iter().find(hit).map(|h| h.current_lines.start);
        self.peek = if self.peek == start { None } else { start };
        self.refresh(cx);
    }

    fn peeked(&self) -> Option<&core_git::Hunk> {
        self.git_hunks.iter().find(|h| Some(h.current_lines.start) == self.peek)
    }

    /// Puts the index's lines back over the peeked hunk, as one user edit.
    fn revert_git(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.peeked().cloned() else { return };
        let old = self.base_text[h.head.clone()].to_string();
        self.peek = None;
        self.buffer.update(cx, |f, cx| {
            if let Err(e) = f.buffer.edit(Author::User, [yaat_core::text::buffer::Change::new(h.current.clone(), old)]) {
                eprintln!("yaat: revert failed: {e}");
            }
            cx.notify();
        });
    }

    /// Stages the peeked hunk, off the UI thread; the repo model's refresh
    /// then takes its marks away.
    fn stage_git(&mut self, cx: &mut Context<Self>) {
        let (Some(h), Some((repo, rel))) = (self.peeked().cloned(), self.repo_file.clone()) else { return };
        let text = self.text(cx);
        self.peek = None;
        cx.spawn(async move |_, cx| {
            let staged =
                cx.background_executor().spawn(async move { core_git::stage_lines(&repo, &rel, &text, h.current_lines) }).await;
            if let Err(e) = staged {
                eprintln!("yaat: cannot stage: {e}");
                return;
            }
            cx.update(|cx| {
                if let Some(git) = Git::global(cx) {
                    git.update(cx, |g, cx| g.refresh(cx));
                }
            });
        })
        .detach();
        cx.notify();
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
        let Some(prefix) = Language::for_path(&self.buffer.read(cx).path).and_then(Language::line_comment) else {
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

    /// Ctrl G: a field over the file's top right takes a line (or
    /// `line:column`); Enter goes there, Escape or a click away closes it.
    pub fn open_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::File {
            return;
        }
        if let Some(g) = &self.go_to {
            return window.focus(&g.field.read(cx).focus_handle(), cx);
        }
        let field = cx.new(|cx| Editor::new_field(self.theme, cx).with_placeholder("Line, or line:column"));
        let events = cx.subscribe_in(&field, window, |this, field, event, window, cx| match event {
            EditorEvent::Submit => {
                if let Some((line, column)) = parse_line_column(&field.read(cx).text(cx)) {
                    this.go_to_line(line - 1, column - 1, cx);
                }
                this.close_go_to_line(window, cx);
            }
            EditorEvent::Cancel => this.close_go_to_line(window, cx),
            _ => {}
        });
        let blur = cx.on_blur(&field.read(cx).focus_handle(), window, |this, _, cx| {
            this.go_to = None;
            cx.notify();
        });
        window.focus(&field.read(cx).focus_handle(), cx);
        self.go_to = Some(GoToLine { field, _events: events, _blur: blur });
        cx.notify();
    }

    fn close_go_to_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.go_to = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// One caret on `line` at `column` (from 0, in characters), in sight.
    fn go_to_line(&mut self, line: usize, column: usize, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let line = line.min(b.line_count().saturating_sub(1));
        let (start, end) = (b.line_start(line), b.line_end(line));
        let at = b.slice(start..end).char_indices().nth(column).map_or(end, |(i, _)| start + i);
        self.edit.set_selections(b, vec![Selection::caret(at)]);
        self.open_folds_at_carets(cx);
        self.reveal_caret(cx);
        cx.notify();
    }

    /// Folds from a saved layout; they apply once the file is parsed.
    pub fn restore_folds(&mut self, lines: &[usize]) {
        self.folds = lines.iter().copied().collect();
        self.told_folds = self.folds.clone();
    }

    /// The lines folded away, sorted and apart: a fold inside another is
    /// part of it.
    fn folded(&self) -> Vec<std::ops::Range<usize>> {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for k in self.blocks.iter().filter(|k| self.folds.contains(&k.line)) {
            match out.last() {
                Some(last) if k.hidden.start < last.end => {}
                _ => out.push(k.hidden.clone()),
            }
        }
        out
    }

    /// The innermost block around a line, among those `keep` lets through.
    fn block_around(&self, line: usize, keep: impl Fn(&Block) -> bool) -> Option<&Block> {
        self.blocks.iter().filter(|k| (k.line..=k.last).contains(&line) && keep(k)).max_by_key(|k| k.line)
    }

    /// Ctrl Shift [: folds the innermost open block around the caret; again,
    /// the one around that.
    pub fn fold(&mut self, cx: &mut Context<Self>) {
        let line = self.buffer.read(cx).buffer.line_of(self.edit.primary().head);
        let Some(line) = self.block_around(line, |k| !self.folds.contains(&k.line)).map(|k| k.line) else { return };
        self.folds.insert(line);
        self.folds_changed(cx);
    }

    /// Ctrl Shift ]: opens the innermost fold around the caret.
    pub fn unfold(&mut self, cx: &mut Context<Self>) {
        let line = self.buffer.read(cx).buffer.line_of(self.edit.primary().head);
        if let Some(line) = self.block_around(line, |k| self.folds.contains(&k.line)).map(|k| k.line) {
            self.folds.remove(&line);
            self.folds_changed(cx);
        }
    }

    pub fn fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.folds = if fold { self.blocks.iter().map(|k| k.line).collect() } else { Default::default() };
        self.folds_changed(cx);
    }

    fn toggle_fold(&mut self, line: usize, cx: &mut Context<Self>) {
        if !self.folds.remove(&line) {
            self.folds.insert(line);
        }
        self.folds_changed(cx);
    }

    /// Carets inside a new fold move up to its line; the rows are rebuilt.
    fn folds_changed(&mut self, cx: &mut Context<Self>) {
        let folded = self.folded();
        let b = &self.buffer.read(cx).buffer;
        let moved: Vec<Selection> = self
            .edit
            .selections()
            .iter()
            .map(|s| match folded.iter().find(|r| r.contains(&b.line_of(s.head))) {
                Some(r) => Selection::caret(b.line_end(r.start - 1)),
                None => *s,
            })
            .collect();
        if moved != self.edit.selections() {
            self.edit.set_selections(b, moved);
        }
        self.refresh(cx);
    }

    /// A caret put inside a fold (go to definition, a new occurrence) opens it.
    fn open_folds_at_carets(&mut self, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let heads: Vec<usize> = self.edit.selections().iter().map(|s| b.line_of(s.head)).collect();
        let hiding: Vec<usize> = self
            .blocks
            .iter()
            .filter(|k| self.folds.contains(&k.line) && heads.iter().any(|h| k.hidden.contains(h)))
            .map(|k| k.line)
            .collect();
        if !hiding.is_empty() {
            for line in hiding {
                self.folds.remove(&line);
            }
            self.refresh(cx);
        }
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
        self.language = Language::for_path(&file.path).map(Language::id);
        self.set_rows(rows, cx);

        if self.parsed_version != Some(version) {
            self.parsed_version = Some(version);
            if let Some(language) = Language::for_path(&file.path) {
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

    fn keep(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.keep_hunk(&h).is_ok() {
                cx.notify();
            }
        });
    }

    fn revert(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.revert_hunk(&h).is_ok() {
                if let Err(e) = f.save() {
                    eprintln!("scroll: cannot save {}: {e}", f.path.display());
                }
                cx.notify();
            }
        });
    }

    fn keep_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                f.buffer.keep_all(&s);
            }
            cx.notify();
        });
    }

    fn revert_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                let _ = f.buffer.revert_all(&s);
            }
            if let Err(e) = f.save() {
                eprintln!("scroll: cannot save {}: {e}", f.path.display());
            }
            cx.notify();
        });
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

    /// The problems the language server reports in this file, as byte
    /// ranges in its text, with their severity and readable message (Markdown).
    fn problems(&self, cx: &App) -> Vec<(std::ops::Range<usize>, Severity, String)> {
        let Some(lsp) = Lsp::global(cx).filter(|_| self.mode == Mode::File) else { return Vec::new() };
        let lsp = lsp.read(cx);
        let file = self.buffer.read(cx);
        let diagnostics = lsp.diagnostics(&file.path);
        if diagnostics.is_empty() {
            return Vec::new();
        }
        let encoding = lsp.client(&file.path).map_or(Encoding::Utf16, |c| c.encoding());
        let b = &file.buffer;
        let offset = |p: Position| match self.lines.get(p.line as usize) {
            Some(line) => {
                b.line_start(p.line as usize)
                    + yaat_lsp::to_offset(line, Position { line: 0, character: p.character }, encoding)
            }
            None => b.len(),
        };
        diagnostics.iter().map(|d| (offset(d.range.start)..offset(d.range.end), d.severity, yaat_lsp::readable(d))).collect()
    }

    /// The problems cut per line: byte ranges within each line, an empty one
    /// widened to a character so it shows, and each line's worst severity.
    fn problems_by_line(&self, cx: &App) -> LineProblems {
        let mut out = LineProblems::default();
        let b = &self.buffer.read(cx).buffer;
        for (range, severity, _) in self.problems(cx) {
            for ix in b.line_of(range.start)..=b.line_of(range.end) {
                let Some(line) = self.lines.get(ix) else { break };
                let start = b.line_start(ix);
                let mut a = range.start.saturating_sub(start).min(line.len());
                let mut z = range.end.saturating_sub(start).min(line.len());
                if range.end < start {
                    continue;
                }
                if a == z {
                    match line[z..].chars().next() {
                        Some(c) => z += c.len_utf8(),
                        None => a = line[..a].char_indices().last().map_or(a, |(i, _)| i),
                    }
                }
                let entry = out.entry(ix).or_insert((severity, Vec::new()));
                entry.0 = entry.0.min(severity);
                entry.1.push((a..z, severity));
            }
        }
        out
    }

    /// The word (letters, digits, `_`, `$`) holding byte `at`, by byte range.
    fn word_at(&self, at: usize, cx: &App) -> std::ops::Range<usize> {
        let b = &self.buffer.read(cx).buffer;
        let ix = b.line_of(at);
        let Some(line) = self.lines.get(ix) else { return at..at };
        let start = b.line_start(ix);
        let col = (at - start).min(line.len());
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
        let from = line[..col].char_indices().rev().take_while(|&(_, c)| word(c)).last().map_or(col, |(i, _)| i);
        let to = line[col..].char_indices().find(|&(_, c)| !word(c)).map_or(line.len(), |(i, _)| col + i);
        start + from..start + to
    }

    /// The pointer moved to `p` with no button held: a card over another
    /// word goes, and one shows once the pointer rests.
    fn hover_move(&mut self, p: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode != Mode::File {
            return;
        }
        let at = self.offset_at(p, window, cx);
        let line = Some(self.buffer.read(cx).buffer.line_of(at));
        if self.pointer_line != line {
            self.pointer_line = line;
            cx.notify();
        }
        if let Some(h) = self.hover.as_mut() {
            if h.word.start <= at && at < h.word.end.max(h.word.start + 1) {
                h.aim_from = Some(p);
                self.aim_gen += 1;
                return;
            }
            // Menu aim, as toward a submenu: heading for the card keeps it,
            // unless the pointer rests short of it.
            if let (Some(from), Some(card)) = (h.aim_from, h.bounds.get())
                && in_safe_zone(from, card, p)
            {
                self.aim_gen += 1;
                let aim = self.aim_gen;
                cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(AIM_DELAY).await;
                    this.update_in(cx, |e, window, cx| {
                        if e.aim_gen == aim {
                            if let Some(h) = e.hover.as_mut() {
                                h.aim_from = None;
                            }
                            e.hover_move(window.mouse_position(), window, cx);
                        }
                    })
                    .ok();
                })
                .detach();
                return;
            }
        }
        self.hide_hover(cx);
        let generation = self.hover_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            this.update(cx, |e, cx| {
                if e.hover_gen == generation {
                    e.show_hover(at, p, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn hide_hover(&mut self, cx: &mut Context<Self>) {
        self.hover_gen += 1;
        self.aim_gen += 1;
        if self.hover.take().is_some() {
            cx.notify();
        }
    }

    /// Shows the problems at `at` at once, then what the server says of the
    /// word there when it answers.
    fn show_hover(&mut self, at: usize, p: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        let word = self.word_at(at, cx);
        let problems: Vec<(Severity, String, yaat_core::rendered::markdown::Doc)> = self
            .problems(cx)
            .into_iter()
            .filter(|(r, ..)| r.start <= at && at <= r.end.max(r.start + 1))
            .map(|(_, s, m)| {
                let doc = yaat_core::rendered::markdown::parse(&m);
                (s, m, doc)
            })
            .collect();
        if word.is_empty() && problems.is_empty() {
            return;
        }
        let select = Selectable::new(cx);
        self.hover_focus = Some(select.focus_handle());
        self.hover = Some(HoverCard {
            word: if word.is_empty() { at..at } else { word.clone() },
            at: p,
            problems,
            doc: None,
            select,
            bounds: Rc::new(Cell::new(None)),
            aim_from: Some(p),
        });
        cx.notify();
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        if word.is_empty() {
            return;
        }
        let position = yaat_lsp::to_position(&self.buffer.read(cx).buffer.text(), at, client.encoding());
        let generation = self.hover_gen;
        cx.spawn(async move |this, cx| {
            let Ok(Some(md)) = client.hover(&path, position).await else { return };
            this.update(cx, |e, cx| {
                if let Some(h) = e.hover.as_mut().filter(|_| e.hover_gen == generation) {
                    let doc = yaat_core::rendered::markdown::parse(&md);
                    h.doc = Some((md, doc));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks the language server where the symbol at `at` is defined and goes
    /// there: in this file, the caret moves; in another, it opens.
    fn definition_at(&mut self, at: usize, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let encoding = client.encoding();
        let position = yaat_lsp::to_position(&self.buffer.read(cx).buffer.text(), at, encoding);
        cx.spawn(async move |this, cx| {
            let Ok(found) = client.definition(&path, position).await else { return };
            let Some(target) = found.into_iter().next() else { return };
            this.update(cx, |e, cx| {
                if target.path == path {
                    e.go_to_position(target.range.start, encoding, cx);
                } else {
                    cx.emit(EditorEvent::OpenAt { path: target.path, at: target.range.start, encoding });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks the language server where the symbol at `at` is used: one place,
    /// it goes there; more (or none), they are listed in the References tab.
    fn references_at(&mut self, at: usize, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let encoding = client.encoding();
        let text = self.buffer.read(cx).buffer.text();
        let position = yaat_lsp::to_position(&text, at, encoding);
        let symbol = text[self.word_at(at, cx)].to_string();
        cx.spawn(async move |this, cx| {
            let Ok(found) = client.references(&path, position).await else { return };
            this.update(cx, |e, cx| match found.as_slice() {
                [only] if only.path == path => e.go_to_position(only.range.start, encoding, cx),
                [only] => cx.emit(EditorEvent::OpenAt { path: only.path.clone(), at: only.range.start, encoding }),
                _ => cx.emit(EditorEvent::References { symbol, found, encoding }),
            })
            .ok();
        })
        .detach();
    }

    /// Asks the language server whether the symbol at `at` can be renamed,
    /// then opens the rename box under it.
    fn rename_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let encoding = client.encoding();
        let position = yaat_lsp::to_position(&self.buffer.read(cx).buffer.text(), at, encoding);
        let word = self.word_at(at, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(renamable) = client.prepare_rename(&path, position).await else { return };
            this.update_in(cx, |e, window, cx| {
                let text = e.buffer.read(cx).buffer.text();
                let (start, name) = match renamable {
                    Renamable::No => return,
                    Renamable::Word => (word.start, text.get(word).unwrap_or_default().to_string()),
                    Renamable::Range { range, placeholder } => {
                        let r = yaat_lsp::to_offset(&text, range.start, encoding)
                            ..yaat_lsp::to_offset(&text, range.end, encoding);
                        (r.start, placeholder.unwrap_or_else(|| text[r].to_string()))
                    }
                };
                if !name.is_empty() {
                    e.open_rename(start, position, name, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn open_rename(&mut self, start: usize, at: Position, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bounds) = self.offset_bounds(start, window, cx) else { return };
        self.hide_hover(cx);
        let theme = self.theme;
        let field = cx.new(|cx| Editor::new_field(theme, cx));
        field.update(cx, |f, cx| {
            f.insert(&name, cx);
            f.select_all(cx);
        });
        let focus = field.read(cx).focus_handle();
        let subscriptions = [
            cx.subscribe_in(&field, window, |e, _, event, window, cx| match event {
                EditorEvent::Submit => e.commit_rename(window, cx),
                EditorEvent::Cancel => e.close_rename(window, cx),
                _ => {}
            }),
            // A click elsewhere closes it, leaving focus where it went.
            cx.on_blur(&focus, window, |e, _, cx| {
                if e.rename.take().is_some() {
                    cx.notify();
                }
            }),
        ];
        let anchor = bounds.bottom_left() + point(-px(space::S6), px(space::S4));
        self.rename = Some(RenameBox { field, at, name, anchor, error: None, _subscriptions: subscriptions });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Enter in the rename box: asks the server for the edits, which the
    /// workspace applies; a refusal stays in the box.
    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.rename.as_ref() else { return };
        let name = r.field.read(cx).text(cx).trim().to_string();
        if name.is_empty() || name == r.name {
            return self.close_rename(window, cx);
        }
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let (at, encoding) = (r.at, client.encoding());
        cx.spawn_in(window, async move |this, cx| {
            let result = client.rename(&path, at, &name).await;
            this.update_in(cx, |e, window, cx| match result {
                Ok(files) if !files.is_empty() => {
                    e.close_rename(window, cx);
                    cx.emit(EditorEvent::ApplyEdits { files, encoding });
                }
                Ok(_) => e.rename_error("Nothing to rename here".into(), cx),
                Err(err) => e.rename_error(err.to_string().into(), cx),
            })
            .ok();
        })
        .detach();
    }

    fn rename_error(&mut self, error: SharedString, cx: &mut Context<Self>) {
        if let Some(r) = self.rename.as_mut() {
            r.error = Some(error);
            cx.notify();
        }
    }

    /// Closes the rename box, giving focus back to the text.
    fn close_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rename.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The rename box, drawn over everything and kept inside the window.
    fn render_rename(&self) -> Option<impl IntoElement> {
        let r = self.rename.as_ref()?;
        let t = self.theme;
        let card = div()
            .w(px(RENAME_W))
            // Clicks in it stay out of the text beneath.
            .occlude()
            .p(px(space::S6))
            .flex()
            .flex_col()
            .gap(px(space::S4))
            .raised(&t)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .child(r.field.clone())
            .when_some(r.error.clone(), |d, error| d.child(div().text_color(t.ansi[1]).child(error)))
            .fade_in("rename-box");
        Some(gpui::deferred(gpui::anchored().position(r.anchor).snap_to_window().child(card)).with_priority(2))
    }

    /// A caret's bounds at byte `at`, in the window.
    fn offset_bounds(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let b = &self.buffer.read(cx).buffer;
        let line = b.line_of(at);
        let column = at - b.line_start(line);
        self.lines.get(line)?;
        let (row, x) = self.place(line, column, window);
        let x = x + self.hints_shift(line, column, false, window);
        let area = self.area.get();
        let y = self.pad() + row as f32 * self.line_h - self.scroll.offset();
        Some(Bounds::new(
            area.origin + point(px(self.gutter_w() + x - self.x_offset()), px(y)),
            size(px(CARET_W), px(self.line_h)),
        ))
    }

    /// Puts the caret at a language server's `at` and brings it into view.
    pub fn go_to_position(&mut self, at: Position, encoding: Encoding, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let offset = yaat_lsp::to_offset(&b.text(), at, encoding);
        self.edit.set_selections(b, vec![Selection::caret(offset)]);
        self.open_folds_at_carets(cx);
        self.reveal_caret(cx);
        cx.notify();
    }

    /// The hover card, drawn over everything and kept inside the window.
    /// The pointer can go into it (menu aim keeps it on the way) to select
    /// and copy its text.
    fn render_hover(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let h = self.hover.as_ref().filter(|h| !h.problems.is_empty() || h.doc.is_some())?;
        let t = self.theme;
        h.select.begin_frame(0., 0., window, cx);
        let pieces = h.select.group(0);
        let problems: Vec<_> = h
            .problems
            .iter()
            .enumerate()
            .map(|(i, (s, src, doc))| {
                let message = md_view::render(
                    &Markdown {
                        src,
                        doc,
                        theme: t,
                        size: fonts::CAPTION,
                        reveal: None,
                        id: format!("hover-problem-{i}").into(),
                        select: Some(&pieces),
                        base: None,
                    },
                    cx,
                );
                div()
                    .flex()
                    .gap(px(space::S6))
                    .child(div().flex_none().mt(px(space::S6)).size(px(metrics::DOT)).rounded_full().bg(severity_color(&t, *s)))
                    .child(div().min_w_0().text_color(t.text).child(message))
            })
            .collect();
        let doc = h.doc.as_ref().map(|(src, doc)| {
            md_view::render(
                &Markdown { src, doc, theme: t, size: fonts::CAPTION, reveal: None, id: "hover".into(), select: Some(&pieces), base: None },
                cx,
            )
        });
        let (bounds, area) = (h.bounds.clone(), self.area.clone());
        let me = cx.entity().downgrade();
        // Records where the card is, and lets it go when the pointer leaves
        // it for somewhere outside the code (over the code, the editor's
        // own pointer moves decide).
        let tracker = canvas(
            move |b, _, _| bounds.set(Some(b)),
            move |b, _, window, _| {
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != gpui::DispatchPhase::Bubble
                        || e.pressed_button.is_some()
                        || b.contains(&e.position)
                        || area.get().contains(&e.position)
                    {
                        return;
                    }
                    me.update(cx, |e, cx| e.hide_hover(cx)).ok();
                });
            },
        )
        .absolute()
        .size_full();
        let card = div()
            .id("hover-card")
            .relative()
            .max_w(px(HOVER_W))
            .p(px(space::S10))
            .flex()
            .flex_col()
            .gap(px(space::S8))
            .raised(&t)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .block_mouse_except_scroll()
            .cursor_text()
            .on_hover(cx.listener(|this, hovered: &bool, _, _| {
                // Reached: no more aiming, and leaving it lets it go.
                if *hovered && let Some(h) = this.hover.as_mut() {
                    h.aim_from = None;
                    this.aim_gen += 1;
                }
            }))
            .key_context(h.select.key_context())
            .track_focus(&h.select.focus_handle())
            .children(problems)
            .when(!h.problems.is_empty() && doc.is_some(), |d| d.child(div().h(px(1.)).bg(t.hairline)))
            .children(doc)
            .child(tracker)
            .child(h.select.mouse_layer(cx.entity_id()))
            .fade_in("hover-card");
        Some(gpui::deferred(gpui::anchored().position(h.at + point(px(0.), px(HOVER_GAP))).snap_to_window().child(card)).with_priority(1))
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

    fn render_bar(&self, hi: usize, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let h = &self.hunks[hi];
        let button = |id: &'static str, label: &'static str| button(&t, (id, hi), ButtonKind::Filled, ButtonSize::Small, label);
        let removed = h.base_lines.len();
        let added = h.current_lines.len();
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            // Buttons first: a narrow pane clips the end of the row.
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.origin.agent))
            .child(button("keep", "Keep").on_click(cx.listener(move |this, _, _, cx| this.keep(hi, cx))))
            .child(button("revert", "Revert").on_click(cx.listener(move |this, _, _, cx| this.revert(hi, cx))))
            .child(div().whitespace_nowrap().text_color(t.text_muted).child(format!("Agent change  +{added} −{removed}")))
    }
}

impl Editor {
    /// The bar over a peeked git hunk: Revert, Stage, and what it changes.
    fn render_git_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let button = |id: &'static str, label: &'static str| button(&t, id, ButtonKind::Filled, ButtonSize::Small, label);
        let (added, removed) = self.peeked().map_or((0, 0), |h| (h.current_lines.len(), h.head_lines.len()));
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.ansi[4]))
            .child(button("git-revert", "Revert").on_click(cx.listener(|this, _, _, cx| this.revert_git(cx))))
            .child(button("git-stage", "Stage").on_click(cx.listener(|this, _, _, cx| this.stage_git(cx))))
            .child(button("git-close", "Close").on_click(cx.listener(|this, _, _, cx| {
                this.peek = None;
                this.refresh(cx);
            })))
            .child(div().whitespace_nowrap().text_color(t.text_muted).child(format!("Unstaged change  +{added} −{removed}")))
    }
}

impl Editor {
    /// A line's tint in a conflict: ours green, theirs blue, as VS Code
    /// shows them; the markers and the base shaded.
    fn conflict_tint(&self, line: usize) -> Option<Hsla> {
        let t = &self.theme;
        let c = self.conflicts.iter().find(|c| (c.start..=c.end).contains(&line))?;
        Some(if c.current().contains(&line) {
            Hsla { a: CONFLICT_TINT, ..t.ansi[2] }
        } else if c.incoming().contains(&line) {
            Hsla { a: CONFLICT_TINT, ..t.ansi[4] }
        } else {
            t.hairline
        })
    }

    /// Keeps one side of conflict `k` (or both), as one step to undo.
    fn accept(&mut self, k: usize, take: core_git::Take, cx: &mut Context<Self>) {
        let Some(c) = self.conflicts.get(k).copied() else { return };
        self.buffer.update(cx, |f, cx| {
            let (range, kept) = core_git::resolve(&f.buffer.text(), &c, take);
            if let Err(e) = f.buffer.edit(Author::User, [yaat_core::text::buffer::Change::new(range, kept)]) {
                eprintln!("yaat: cannot resolve the conflict: {e}");
            }
            cx.notify();
        });
    }

    /// The bar over a conflict: which side to keep.
    fn render_conflict_bar(&self, k: usize, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let button = |id: &'static str, label: &'static str| button(&t, (id, k), ButtonKind::Filled, ButtonSize::Small, label);
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.ansi[5]))
            .child(button("accept-current", "Accept Current").on_click(
                cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Current, cx)),
            ))
            .child(button("accept-incoming", "Accept Incoming").on_click(
                cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Incoming, cx)),
            ))
            .child(
                button("accept-both", "Accept Both")
                    .on_click(cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Both, cx))),
            )
            .child(div().whitespace_nowrap().text_color(t.text_muted).child("Merge conflict"))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        // The hover card went while holding the keys: they come back here.
        if self.hover.is_none()
            && let Some(focus) = self.hover_focus.take()
            && focus.is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
        if !self.folds.is_empty() {
            self.open_folds_at_carets(cx);
        }
        let settings: EditorSettings = registry::settings(cx, self.language);
        if self.mode == Mode::File && settings.line_height != self.line_h && settings.line_height > 0. {
            // Keeps the same line at the top.
            self.line_h = settings.line_height;
            self.scroll.set_line_height(self.line_h);
            self.scroll.set_max(self.rows.len().saturating_sub(1) as f32 * self.line_h);
        }
        match self.mode {
            Mode::File => {
                self.font_family = settings.font(&self.theme).into();
                self.font_size = settings.font_size;
            }
            Mode::Prompt | Mode::Field => self.font_family = self.theme.style.font_ui.into(),
        }
        // A prompt rewraps when its width changes (first paint, resized pane).
        if self.mode == Mode::Prompt && self.area.get().size.width.as_f32() - self.gutter_w() - CARET_ROOM != self.wrap_w {
            let rows = self.lines.iter().enumerate().map(|(ix, l)| Row::Line { ix, changed: false, start: 0, end: l.len() }).collect();
            self.set_rows(rows, cx);
        }
        let line_h = self.line_h;
        // An empty prompt or field shows what it is for.
        let empty_prompt = self.mode != Mode::File && self.lines.iter().all(|l| l.is_empty());
        let unreadable: Option<SharedString> = self.unreadable(cx).map(|why| format!("{why} It is not shown, and Yaat will not save over it.").into());
        // The scroll bars' drags and clicks, before the glides move.
        if self.vbar.apply(&mut self.scroll) | self.hbar.apply(&mut self.hscroll) {
            window.request_animation_frame();
        }
        if self.scroll.tick(Instant::now()) {
            if cx.reduce_motion() {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        // New text fades in, whoever wrote it.
        let now = Instant::now();
        self.motion_scale = motion_scale(&settings, cx);
        self.minimap_on = settings.minimap;
        let (text_in, text_out) = (motion::TEXT_IN.mul_f32(self.motion_scale), motion::TEXT_OUT.mul_f32(self.motion_scale));
        self.fresh.expire(now, text_in + motion::TEXT_STAGGER_MAX.mul_f32(self.motion_scale));
        let fading = !self.fresh.is_empty() && self.motion_scale > 0.;
        if fading {
            window.request_animation_frame();
        }
        let t = self.theme;
        let gutter_w = px(self.gutter_w());
        // Draw on whole device pixels so glyphs stay crisp mid-glide.
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        // A caret asked to be shown sideways: its x needs the window, so here.
        let mut revealed_x = 0f32;
        if let Some(at) = self.reveal_x.filter(|_| self.text_w() > 0.) {
            self.reveal_x = None;
            let b = &self.buffer.read(cx).buffer;
            let at = at.min(b.len());
            let line = b.line_of(at).min(self.lines.len().saturating_sub(1));
            let (_, x) = self.place(line, at - b.line_start(line), window);
            let text_w = self.text_w();
            // Its line may not have been drawn yet (a jump to a far line).
            revealed_x = x;
            self.widest = self.widest.max(x);
            self.hscroll.set_max((self.widest + CARET_ROOM - text_w).max(0.));
            let margin = (self.font_size * SIDE_MARGIN).min(text_w / 4.);
            self.hscroll.reveal_range(x - margin, x + CARET_W + margin, text_w, now);
        }
        if self.hscroll.tick(now) {
            if cx.reduce_motion() {
                self.hscroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        let offset_x = if self.scrolls_x() { (self.hscroll.offset() * scale).round() / scale } else { 0. };
        let pad = self.pad();
        let changed_bg = Hsla { a: 0.10, ..t.origin.agent };
        let focused = self.focus.is_focused(window);
        let selection_bg = if focused { t.accent_fill_strong } else { t.accent_fill };
        let b = &self.buffer.read(cx).buffer;
        let mut fx = if fading { self.text_motion(b, now, text_in, text_out, window) } else { TextMotion::default() };
        // Rows sliding in from outside the view are drawn too.
        let reach = (fx.slides.iter().map(|s| s.dy.abs()).sum::<f32>() / line_h).ceil() as usize;
        let first = (((offset - pad) / line_h).floor().max(0.) as usize).saturating_sub(reach);
        let visible = (window.viewport_size().height.as_f32() / line_h).ceil() as usize + 2 + 2 * reach;
        let last = (first + visible).min(self.rows.len());
        let shown_lines = self.rows[first.min(last)..last].iter().filter_map(|r| match r {
            Row::Line { ix, .. } => Some(*ix),
            _ => None,
        });
        if self.mode == Mode::File {
            self.add_inlay_hints(&mut fx, shown_lines.collect::<Vec<_>>().into_iter(), window);
        }

        // Carets glide to their heads. A jump farther than the view snaps:
        // the scroll glide carries it.
        let targets: Vec<(f32, f32)> = if focused {
            self.edit
                .selections()
                .iter()
                .map(|s| {
                    let line = b.line_of(s.head).min(self.lines.len().saturating_sub(1));
                    let col = s.head - b.line_start(line);
                    let (row, x) = self.place(line, col, window);
                    // Wrapped lines don't slide text aside (see the rows below).
                    let shift = if self.wrapped(line) { 0. } else { fx.shift_x(line, col) };
                    (x + shift, row as f32 * line_h + fx.row_offset(row))
                })
                .collect()
        } else {
            Vec::new()
        };
        if self.carets.len() != targets.len() {
            self.carets = targets.iter().map(|&(x, y)| [Glide::new(x), Glide::new(y)]).collect();
        }
        let dt = self.caret_frame.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
        let far = self.area.get().size.height.as_f32().max(line_h * 4.);
        let snap = self.motion_scale == 0.;
        let caret_tau = motion::CARET_TAU * self.motion_scale;
        let mut moving = false;
        for (g, &to) in self.carets.iter_mut().zip(&targets) {
            moving |= motion::glide_caret(g, to, dt, caret_tau, far, snap);
        }
        if moving {
            self.caret_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.caret_frame = None;
        }
        let carets = &self.carets;
        // The caret lines: their numbers brighten, and a band runs behind
        // them, gliding with each caret (where its head is, unfocused).
        let caret_lines: std::collections::HashSet<usize> = if self.mode == Mode::File {
            self.edit.selections().iter().map(|s| b.line_of(s.head)).collect()
        } else {
            Default::default()
        };
        // Who last changed the line under the pointer, faint after its
        // text; nothing on a line not committed yet.
        let blame_line = self.pointer_line.filter(|_| self.mode == Mode::File);
        let blame_text = blame_line
            .and_then(|line| self.blame_of(line))
            .flatten()
            .map(|c| format!("{}, {} • {}", c.author, core_git::ago(c.time, now_secs()), c.summary));
        let band = (self.mode == Mode::File).then_some(settings.line_highlight).filter(|h| *h != LineHighlight::None);
        let mut band_ys: Vec<(usize, f32)> = if !carets.is_empty() {
            carets.iter().map(|g| ((g[1].target / line_h).round() as usize, g[1].value)).collect()
        } else {
            caret_lines
                .iter()
                .filter_map(|&l| self.line_rows.get(l).map(|&row| (row, row as f32 * line_h + fx.row_offset(row))))
                .collect()
        };
        band_ys.sort_by_key(|(row, _)| *row);
        band_ys.dedup_by_key(|(row, _)| *row);
        let band_bg = Hsla { a: if focused { 0.06 } else { 0.03 }, ..t.text };
        // Block guides: the innermost block around the main caret is active.
        let caret_line = b.line_of(self.edit.primary().head);
        let active_block = self.blocks.iter().filter(|k| (k.line..=k.last).contains(&caret_line)).max_by_key(|k| k.line).map(|k| k.line);
        let guides = if self.mode == Mode::File { settings.guides } else { Guides::None };
        let space_w = self.shape(&" ".into(), window).width.as_f32();
        let (guide_color, active_guide_color) = (Hsla { a: 0.16, ..t.text }, Hsla { a: 0.6, ..t.accent });

        // Per visible line: selected byte spans (and whether the selection
        // runs past the line's end) and text fading in.
        let decorate = |ix: usize| -> LineMarks {
            let (ls, le) = (b.line_start(ix), b.line_end(ix));
            let mut marks = LineMarks { fades: fx.fades.get(&ix).cloned().unwrap_or_default(), ..Default::default() };
            for (i, s) in self.edit.selections().iter().enumerate() {
                let r = s.range();
                if !s.is_empty() && r.start <= le && r.end > ls {
                    let (start, end, past) = (r.start.max(ls) - ls, r.end.min(le) - ls, r.end > le);
                    // The edge at the head follows its caret once the caret is on this line.
                    let glide = carets
                        .get(i)
                        .filter(|g| (ls..=le).contains(&s.head) && (g[1].value - g[1].target).abs() < 0.5)
                        .map(|g| (s.head == r.end, g[0].value));
                    if start < end || past {
                        marks.selections.push((start, end, past, glide));
                    }
                }
            }
            marks
        };
        let decorations: std::collections::HashMap<usize, LineMarks> = (first..last)
            .filter_map(|r| match self.rows[r] {
                Row::Line { ix, .. } => Some((ix, decorate(ix))),
                _ => None,
            })
            .collect();

        // Text right of the gutter, clipped to it and moved by the sideways
        // scroll; the gutter stays put.
        let scrolled = |text: gpui::Div| div().flex_1().min_w_0().h_full().overflow_hidden().child(text.left(px(-offset_x)));
        let problems = self.problems_by_line(cx);
        let mut widest = 0f32;
        let rows: Vec<gpui::Div> = (first..last)
            .map(|r| {
                let dy = fx.row_offset(r);
                let row = div()
                    .h(px(line_h))
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(dy != 0., |d| d.relative().top(px(dy)));
                let gutter = |label: String, caret: bool| {
                    div()
                        .w(gutter_w)
                        .flex_none()
                        .when(gutter_w > px(0.), |d| d.pr(px(space::S16)))
                        .relative()
                        .flex()
                        .justify_end()
                        .text_color(if caret { t.text_muted } else { t.text_faint })
                        .child(label)
                };
                // A block's first line: a chevron in the gutter's margin folds it,
                // shown while the pointer is over the text or when folded.
                let chevron = |line: usize, folded: bool| {
                    div()
                        .absolute()
                        .right(px(0.))
                        .top(px(0.))
                        .bottom(px(0.))
                        .w(px(space::S16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(fonts::MICRO))
                        .text_color(t.text_faint)
                        .cursor_pointer()
                        .hover(|d| d.text_color(t.text))
                        .when(!folded, |d| d.opacity(0.).group_hover("editor-lines", |d| d.opacity(1.)))
                        .child(if folded { "▸" } else { "▾" })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_fold(line, cx);
                            }),
                        )
                };
                match &self.rows[r] {
                    Row::Line { ix, changed, start: seg_start, end: seg_end } => {
                        let full = &self.lines[*ix];
                        let (seg_start, seg_end) = (*seg_start, (*seg_end).min(full.len()));
                        // A wrapped line draws one piece per row, its marks clipped to it.
                        let whole = seg_start == 0 && seg_end == full.len();
                        let text = if whole { full.clone() } else { SharedString::from(full[seg_start..seg_end].to_string()) };
                        let clip = |r: std::ops::Range<usize>| {
                            let (a, z) = (r.start.max(seg_start), r.end.min(seg_end));
                            (a < z).then(|| a - seg_start..z - seg_start)
                        };
                        let highlights = self
                            .spans
                            .get(*ix)
                            .map(|spans| {
                                spans
                                    .iter()
                                    // `lines()` drops a trailing `\r`; clip spans that ran onto it.
                                    .filter_map(|(r, k)| Some((clip(r.clone())?, highlight_style(&t.syntax, *k))))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let marks = decorations.get(ix);
                        let spans: Vec<_> = marks
                            .map(|m| m.selections.as_slice())
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|&(s, e, past, glide)| {
                                if whole {
                                    return Some((s, e, past, glide));
                                }
                                let past = past && seg_end == full.len();
                                let (a, z) = (s.max(seg_start), e.min(seg_end));
                                (a < z || (past && e >= seg_end)).then(|| (a.min(z) - seg_start, z - seg_start, past, None))
                            })
                            .collect();
                        let fades: Vec<_> = marks
                            .map(|m| m.fades.clone())
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|(r, shown)| Some((clip(r)?, shown)))
                            .collect();
                        let (shaped, colors) = self.shape_styled(&text, &highlights, window);
                        let line_ix = *ix;
                        let shift = |i: usize| if whole { fx.shift_x(line_ix, i) } else { 0. };
                        // The line's end, past what stands there too (a chaining hint).
                        let end_x = shaped.x_for_index(full.len()).as_f32()
                            + if whole { fx.inline.get(&line_ix).map_or(0., |items| self::shift(items, full.len(), true)) } else { 0. };
                        widest = widest.max(end_x);
                        let x = |i: usize| shaped.x_for_index(i).as_f32() + shift(i);
                        let inline = if whole { fx.inline.get(ix).cloned().unwrap_or_default() } else { Vec::new() };
                        // A selection that takes the line break shows half a space past the end.
                        let past_w = self.font_size * 0.3;
                        // A line with problems: its number in the worst one's colour, each underlined.
                        let line_problems = problems.get(ix).filter(|_| whole);
                        let git_mark = self.git_marks.get(ix).filter(|_| whole).map(|&m| {
                            let line = *ix;
                            git_mark(&t, m, line_h).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_peek(line, m, cx);
                                }),
                            )
                        });
                        let opens_block = self.mode == Mode::File && whole && self.blocks.binary_search_by_key(&line_ix, |k| k.line).is_ok();
                        let is_folded = opens_block && self.folds.contains(&line_ix);
                        // A folded line ends in a pill that opens it.
                        let pill = is_folded.then(|| {
                            div()
                                .absolute()
                                .top(px(line_h * 0.2))
                                .bottom(px(line_h * 0.2))
                                .left(px(end_x + space_w))
                                .px(px(space_w * 0.5))
                                .flex()
                                .items_center()
                                .rounded(px(line_h * 0.15))
                                .bg(t.accent_fill)
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(|d| d.bg(t.accent_fill_strong))
                                .child("⋯")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_fold(line_ix, cx);
                                    }),
                                )
                        });
                        // Guides of the blocks this line is inside, through its indentation only.
                        let lead = full.len() - full.trim_start().len();
                        let blank = lead == full.len();
                        let guide_divs = self
                            .blocks
                            .iter()
                            .take_while(|k| k.line < line_ix)
                            .filter(|k| k.hidden.contains(&line_ix) && (blank || lead > k.indent) && whole)
                            .filter(|k| guides == Guides::All || (guides == Guides::Active && Some(k.line) == active_block))
                            .map(|k| {
                                let gx = if blank { k.indent as f32 * space_w } else { x(k.indent) };
                                let color = if Some(k.line) == active_block { active_guide_color } else { guide_color };
                                div().absolute().top(px(0.)).bottom(px(0.)).left(px(gx)).w(px(1.)).bg(color)
                            })
                            .collect::<Vec<_>>();
                        let underlines = line_problems.into_iter().flat_map(|(_, all)| all).map(|(r, s)| {
                            let (left, right) = (x(r.start), x(r.end));
                            div()
                                .absolute()
                                .bottom(px(UNDERLINE_INSET))
                                .h(px(UNDERLINE_H))
                                .left(px(left))
                                .w(px((right - left).max(UNDERLINE_H)))
                                .bg(severity_color(&t, *s))
                        });
                        row.when(*changed, |d| d.bg(changed_bg).border_l_2().border_color(t.origin.agent))
                            .when_some(self.conflict_tint(line_ix), |d, c| d.bg(c))
                            .child(
                                gutter(if self.mode == Mode::File { format!("{}", ix + 1) } else { String::new() }, caret_lines.contains(ix))
                                    .when_some(line_problems, |d, (worst, _)| d.text_color(severity_color(&t, *worst)))
                                    .children(git_mark)
                                    .when(opens_block, |d| d.child(chevron(line_ix, is_folded))),
                            )
                            .child(scrolled(
                                div()
                                    .relative()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .text_color(t.text)
                                    .whitespace_nowrap()
                                    .children(spans.iter().map(|&(start, end, past, glide)| {
                                        let (mut left, mut right) = (x(start), x(end));
                                        match glide {
                                            Some((true, gx)) => right = gx,
                                            Some((false, gx)) => left = gx,
                                            None => {}
                                        }
                                        let right = right.max(left) + if past { past_w } else { 0. };
                                        div().absolute().top(px(0.)).bottom(px(0.)).left(px(left)).w(px(right - left)).bg(selection_bg)
                                    }))
                                    .children(guide_divs)
                                    .children(pill)
                                    .children(underlines)
                                    .children(blame_text.clone().filter(|_| whole && blame_line == Some(line_ix)).map(|text| {
                                        div()
                                            .absolute()
                                            .left(px(end_x + space_w * BLAME_GAP))
                                            .text_color(t.text_faint)
                                            .whitespace_nowrap()
                                            .child(text)
                                    }))
                                    .child(motion_line(shaped.clone(), colors, fades, inline, t.text_muted, t.text_faint, line_h)),
                            ))
                    }
                    Row::Removed(text) => row
                        .border_l_2()
                        .border_color(t.hairline)
                        .child(gutter(String::new(), false))
                        .child(scrolled(
                            div().relative().h_full().flex().items_center().text_color(t.text_faint).line_through().whitespace_nowrap().child(text.clone()),
                        )),
                    Row::Bar(hi) => row.child(div().w(gutter_w).flex_none()).child(self.render_bar(*hi, cx)),
                    Row::GitBar => row.child(div().w(gutter_w).flex_none()).child(self.render_git_bar(cx)),
                    Row::ConflictBar(k) => row.child(div().w(gutter_w).flex_none()).child(self.render_conflict_bar(*k, cx)),
                }
            })
            .collect();
        // Sideways, as far as the widest line drawn lets the caret past its end.
        if std::mem::take(&mut self.remeasure) {
            self.widest = widest.max(revealed_x);
        } else if widest > self.widest {
            self.widest = widest;
        }
        let max_x = if self.scrolls_x() { (self.widest + CARET_ROOM - self.text_w()).max(0.) } else { 0. };
        self.hscroll.set_max(max_x);
        if self.hscroll.offset() != offset_x && offset_x > max_x {
            // The text got narrower under the view: draw it again, in bounds.
            window.request_animation_frame();
        }

        let view_h = self.area.get().size.height.as_f32();
        let marks = self.row_marks(&t, &problems);
        let minimap = self.render_minimap(&t, view_h, &marks, cx);
        let minimap_w = if minimap.is_some() { minimap::WIDTH } else { 0. };
        // The text's own height: the file scrolls past its end, the bar does not.
        let bar_marks: Vec<_> = marks
            .iter()
            .map(|&(a, z, color)| BarMark { start: pad + a as f32 * line_h, end: pad + z as f32 * line_h, color })
            .collect();
        let vbar = self.vbar.render_marked("editor-vbar", &t, self.scroll.offset(), view_h, self.rows.len() as f32 * line_h + 2. * pad, &bar_marks);
        let text_w = self.text_w();
        let hbar = (self.mode == Mode::File && text_w > 0.)
            .then(|| self.hbar.render("editor-hbar", &t, self.hscroll.offset(), text_w, text_w + self.hscroll.max()))
            .flatten();
        let in_review = !self.hunks.is_empty();
        let area = self.area.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let completion = self.render_completion(window, cx);
        div()
            .id("editor")
            .key_context("TextEdit")
            .track_focus(&self.focus)
            .map(|d| match self.mode {
                Mode::File => d.size_full(),
                // A prompt grows with its text, then scrolls.
                Mode::Prompt => {
                    let rows = self.rows.len().clamp(1, PROMPT_MAX_ROWS) as f32;
                    d.w_full().h(px(rows * line_h + 2. * pad))
                }
                Mode::Field => d.w_full().h(px(line_h + 2. * pad)),
            })
            .flex()
            .flex_col()
            .child(
                div()
                    .id("editor-lines")
                    .group("editor-lines")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .font_family(self.font_family.clone())
                    .text_size(px(self.font_size))
                    .cursor_text()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        // Into the hover card keeps it.
                        let on_card = this.hover.as_ref().and_then(|h| h.bounds.get()).is_some_and(|b| b.contains(&window.mouse_position()));
                        if !*hovered && !on_card {
                            this.hide_hover(cx);
                        }
                        if !*hovered && this.pointer_line.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .children(self.render_hover(window, cx))
                    .children(self.go_to.as_ref().map(|g| {
                        div()
                            .absolute()
                            .top(px(space::S8))
                            .right(px(space::S16))
                            .w(px(GO_TO_W))
                            .flex()
                            .items_center()
                            .gap(px(space::S8))
                            .px(px(space::S10))
                            .py(px(space::S4))
                            .raised(&t)
                            .font_family(t.style.font_ui)
                            .text_size(px(fonts::CAPTION))
                            .cursor_default()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(div().flex_none().text_color(t.text_muted).child("Go to line"))
                            .child(div().flex_1().min_w_0().child(g.field.clone()))
                            .child(div().flex_none().text_color(t.text_faint).child("line:col"))
                    }))
                    .children(self.render_rename())
                    .children(self.render_actions())
                    .children(completion)
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
                    // Records where the lines area is, for hit tests.
                    .child(
                        canvas(
                            move |bounds, _, _| area.set(bounds),
                            // Typed text and input methods reach the focused field through this.
                            move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx),
                        )
                        .absolute()
                        .size_full(),
                    )
                    // Caret line bands, under the text.
                    .children(band.into_iter().flat_map(|h| {
                        band_ys.iter().map(move |&(_, y)| {
                            let d = div().absolute().top(px(pad + y - offset)).h(px(line_h)).bg(band_bg);
                            match h {
                                LineHighlight::Gutter => d.left(px(0.)).w(gutter_w),
                                LineHighlight::Line => d.left(gutter_w).right(px(0.)),
                                _ => d.left(px(0.)).right(px(0.)),
                            }
                        })
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(pad + first as f32 * line_h - offset))
                            .flex()
                            .flex_col()
                            .children(rows)
                            // Removed lines erase in the gap, which closes over them once they are gone.
                            .children(fx.gaps.iter().filter(|g| (first..last).contains(&g.row)).map(|g| {
                                let row_top = (g.row - first) as f32 * line_h + fx.row_offset(g.row);
                                let top = if g.above { row_top - g.height } else { row_top + line_h };
                                div()
                                    .absolute()
                                    .left(gutter_w)
                                    .right(px(0.))
                                    .top(px(top))
                                    .h(px(g.height))
                                    .overflow_hidden()
                                    .children(g.lines.iter().map(|(l, fades)| {
                                        let colors = vec![(l.len(), t.text_muted)];
                                        div().h(px(line_h)).relative().left(px(-offset_x)).flex().items_center().child(motion_line(
                                            l.clone(),
                                            colors,
                                            fades.clone(),
                                            Vec::new(),
                                            t.text_muted,
                                            t.text_faint,
                                            line_h,
                                        ))
                                    }))
                            })),
                    )
                    // An empty prompt shows what it is for, focused or not, under
                    // the caret; it fades in as the last letter fades out.
                    .when(empty_prompt, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .right(px(0.))
                                .top(px(pad))
                                .h(px(line_h))
                                .flex()
                                .items_center()
                                .text_color(t.text_faint)
                                .child(line(self.placeholder.clone()))
                                .with_animation(
                                    "prompt-placeholder",
                                    gpui::Animation::new(motion::TEXT_IN.mul_f32(self.motion_scale.max(0.01))).with_easing(motion::standard()),
                                    |d, p| d.opacity(p),
                                ),
                        )
                    })
                    // A file that could not be read says why instead of showing empty.
                    .when_some(unreadable, |d, why| {
                        d.child(
                            div()
                                .absolute()
                                .left(gutter_w)
                                .top(px(pad))
                                .h(px(line_h))
                                .flex()
                                .items_center()
                                .text_color(t.text_muted)
                                .child(why),
                        )
                    })
                    // Carets, over the text, clipped beside the gutter. Static
                    // between moves: the design has no looping motion.
                    .child(div().absolute().top(px(0.)).bottom(px(0.)).left(gutter_w).right(px(0.)).overflow_hidden().children(
                        self.carets.iter().map(|g| {
                            let row = (g[1].target / line_h) as usize;
                            let border = if matches!(self.rows.get(row), Some(Row::Line { changed: true, .. })) { 2. } else { 0. };
                            div()
                                .absolute()
                                .top(px(pad + g[1].value - offset + line_h * 0.15))
                                .h(px(line_h * 0.7))
                                // Never past the clipped left edge: a caret at column 0 of a prompt stays whole.
                                .left(px((border + g[0].value - 0.75).max(0.) - offset_x))
                                .w(px(CARET_W))
                                .bg(t.accent)
                        }),
                    ))
                    // The scroll bars: down the right edge, and sideways under the text (past the gutter).
                    .children(minimap)
                    .children(vbar)
                    .children(hbar.map(|bar| div().absolute().left(gutter_w).right(px(minimap_w)).top(px(0.)).bottom(px(0.)).child(bar))),
            )
            .when(in_review, |d| {
                let button = |id: &'static str, label: &'static str| button(&t, id, ButtonKind::Filled, ButtonSize::Medium, label);
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(space::S8))
                        .px(px(metrics::GAP * 1.5))
                        .py(px(space::S6))
                        .border_t_1()
                        .border_color(t.hairline)
                        .font_family(t.style.font_ui)
                        .text_size(px(fonts::SECONDARY))
                        .child(div().size(px(metrics::DOT)).rounded_full().bg(t.origin.agent))
                        .child(div().flex_1().text_color(t.text_muted).child(format!(
                            "{} agent change{} to review",
                            self.hunks.len(),
                            if self.hunks.len() == 1 { "" } else { "s" }
                        )))
                        .child(button("keep-all", "Keep all").on_click(cx.listener(|this, _, _, cx| this.keep_all(cx))))
                        .child(button("revert-all", "Revert all").on_click(cx.listener(|this, _, _, cx| this.revert_all(cx)))),
                )
            })
    }
}

/// Rows moving by `dy`: those after `row`, or from `row` on when `inclusive`.
struct Slide {
    row: usize,
    inclusive: bool,
    dy: f32,
}

/// Removed lines, drawn below (or, for whole lines, above) `row` while the gap closes.
struct Gap {
    row: usize,
    above: bool,
    /// Each removed line, with how much of each character is left (by byte span).
    lines: Vec<(ShapedLine, Fades)>,
    height: f32,
}

/// Characters by byte span, with how much of each is shown (0 to 1).
type Fades = Vec<(std::ops::Range<usize>, f32)>;

/// One character of an edit inside a line: its byte span (in the line, or
/// in the deleted text), how much of its width is open (0 to 1), its width.
#[derive(Clone)]
struct Char {
    span: std::ops::Range<usize>,
    open: f32,
    w: f32,
}

/// Text changing inside a line. Each character opens or closes on its own
/// clock, so the text after it slides over character by character.
#[derive(Clone)]
enum Inline {
    /// Deleted text at a column, laid out on its own.
    Closing { col: usize, text: Box<ShapedLine>, chars: Vec<Char> },
    /// An inlay hint at a column, `w` wide: open for good.
    Hint { col: usize, text: Box<ShapedLine>, w: f32 },
    /// Inserted text: its characters, spans of the line.
    Opening { start: usize, chars: Vec<Char> },
}

impl Inline {
    fn col(&self) -> usize {
        match self {
            Inline::Closing { col, .. } | Inline::Hint { col, .. } => *col,
            Inline::Opening { start, .. } => *start,
        }
    }

    /// How far it moves what sits at `col` from where it will rest: right by
    /// deleted text still open before it (at `col` too when `at_col`: the
    /// caret sits left of a ghost, the text right of it), left by inserted
    /// text not open yet.
    fn shift(&self, col: usize, at_col: bool) -> f32 {
        match self {
            Inline::Closing { col: c, chars, .. } if *c < col || (at_col && *c == col) => chars.iter().map(|c| c.open * c.w).sum(),
            Inline::Opening { chars, .. } => chars.iter().filter(|c| c.span.start < col).map(|c| -(1. - c.open) * c.w).sum(),
            Inline::Hint { col: c, w, .. } if *c < col || (at_col && *c == col) => *w,
            _ => 0.,
        }
    }
}

fn shift(items: &[Inline], col: usize, at_col: bool) -> f32 {
    items.iter().map(|i| i.shift(col, at_col)).sum()
}

#[test]
fn a_hint_keeps_the_caret_on_its_left_and_the_text_on_its_right() {
    let hint = |col: usize, w: f32| Inline::Hint { col, text: Box::default(), w };
    let items = [hint(3, 20.), hint(7, 5.)];
    // Before the first hint, nothing moves.
    assert_eq!(shift(&items, 2, true), 0.);
    // At its column: the caret stays left of it, the character there moves right.
    assert_eq!(shift(&items, 3, false), 0.);
    assert_eq!(shift(&items, 3, true), 20.);
    // Past both: both widths.
    assert_eq!(shift(&items, 8, false), 25.);
}

/// How text that changed a moment ago is drawn this frame (Stele:
/// project/yaat/architecture/text-never-pops-in).
#[derive(Default)]
struct TextMotion {
    slides: Vec<Slide>,
    /// Per line, inserted characters by byte span, with how far faded in (0 to 1).
    fades: std::collections::HashMap<usize, Vec<(std::ops::Range<usize>, f32)>>,
    gaps: Vec<Gap>,
    /// Per line, text opening or closing inside it, sorted by column.
    inline: std::collections::HashMap<usize, Vec<Inline>>,
}

impl TextMotion {
    fn row_offset(&self, row: usize) -> f32 {
        self.slides.iter().filter(|s| row > s.row || (s.inclusive && row == s.row)).map(|s| s.dy).sum()
    }

    /// How far a caret at a column of a line sits from where it will rest.
    fn shift_x(&self, line: usize, col: usize) -> f32 {
        self.inline.get(&line).map_or(0., |items| shift(items, col, false))
    }
}

/// More lines than this added at once fade in without sliding the rest.
const MAX_SLIDE_LINES: usize = 40;

impl Editor {
    /// Slides, fades and gaps for text inserted or deleted a moment ago.
    fn text_motion(&self, b: &yaat_core::text::buffer::Buffer, now: Instant, text_in: Duration, text_out: Duration, window: &Window) -> TextMotion {
        // Text moving aside is reflow: the `standard` curve, which keeps
        // easing to the end instead of jumping most of the way at once.
        let curve = motion::standard();
        let h = self.line_h;
        let mut fx = TextMotion::default();
        let row_of = |line: usize| self.line_rows.get(line).copied();
        let (per, most) = (
            motion::TEXT_STAGGER.mul_f32(self.motion_scale).as_secs_f32(),
            motion::TEXT_STAGGER_MAX.mul_f32(self.motion_scale).as_secs_f32(),
        );
        // The delay between the characters of an edit of `n` of them.
        let step = |n: usize| per.min(most / n.max(1) as f32);
        // How far through `life` a character starting `delay` into an edit `age` old is.
        let progress = |age: Duration, delay: f32, life: Duration| curve(((age.as_secs_f32() - delay) / life.as_secs_f32()).clamp(0., 1.));
        let width = |l: &ShapedLine, span: &std::ops::Range<usize>| l.x_for_index(span.end).as_f32() - l.x_for_index(span.start).as_f32();
        for (r, age) in self.fresh.spans(now) {
            let inserted = b.slice(r.clone());
            let k = inserted.matches('\n').count();
            let line = b.line_of(r.start);
            let step = step(inserted.chars().count());
            // Characters type in left to right.
            let (mut l, mut ls) = (line, b.line_start(line));
            let mut chars = Vec::new();
            for (i, (o, c)) in inserted.char_indices().enumerate() {
                let at = r.start + o;
                if c == '\n' {
                    (l, ls) = (l + 1, at + 1);
                    continue;
                }
                let p = progress(age, i as f32 * step, text_in);
                let span = at - ls..at - ls + c.len_utf8();
                fx.fades.entry(l).or_default().push((span.clone(), p));
                chars.push((span, p));
            }
            if k == 0 {
                // Within a line: the text after it moves aside as each character opens.
                let Some(text) = self.lines.get(line) else { continue };
                let shaped = self.shape(text, window);
                let chars = chars
                    .into_iter()
                    .filter(|(span, _)| span.end <= text.len())
                    .map(|(span, open)| Char { w: width(&shaped, &span), span, open })
                    .collect();
                fx.inline.entry(line).or_default().push(Inline::Opening { start: r.start - b.line_start(line), chars });
                continue;
            }
            if k > MAX_SLIDE_LINES {
                continue;
            }
            let Some(row) = row_of(line) else { continue };
            // Lines below start where they were and move down; the new ones type in.
            let p = progress(age, 0., text_in);
            fx.slides.push(Slide { row, inclusive: false, dy: -(k as f32) * h * (1. - p) });
        }
        for (g, age) in self.fresh.ghosts(now) {
            let n = g.text.chars().count();
            let step = step(n);
            // The gap closes as the last character to go (the first) goes.
            let gap_left = 1. - progress(age, n.saturating_sub(1) as f32 * step, text_out);
            if gap_left <= 0. || g.at > b.len() {
                continue;
            }
            let line = b.line_of(g.at);
            let Some(row) = row_of(line) else { continue };
            // Characters erase from the end back, as held Backspace does: (byte, char, how much is left).
            let chars: Vec<(usize, char, f32)> =
                g.text.char_indices().enumerate().map(|(i, (o, c))| (o, c, 1. - progress(age, (n - 1 - i) as f32 * step, text_out))).collect();
            // A deleted line, from its byte offset in the deleted text, with its characters' fades.
            let gap_line = |(o, part): (usize, &str)| {
                let fades = chars.iter().filter(|(b, ..)| (o..o + part.len()).contains(b)).map(|(b, c, left)| (b - o..b - o + c.len_utf8(), *left)).collect();
                (self.shape(&SharedString::from(part.to_string()), window), fades)
            };
            let mut pieces = Vec::new();
            let mut o = 0;
            for part in g.text.split('\n') {
                pieces.push((o, part.strip_suffix('\r').unwrap_or(part)));
                o += part.len() + 1;
            }
            if g.at == b.line_start(line) && g.text.ends_with('\n') {
                // Cut lines: the gap is where they were, above what follows.
                let lines: Vec<_> = pieces[..pieces.len() - 1].iter().copied().map(gap_line).collect();
                let height = lines.len() as f32 * h * gap_left;
                fx.slides.push(Slide { row, inclusive: true, dy: height });
                fx.gaps.push(Gap { row, above: true, lines, height });
                continue;
            }
            let head = pieces[0].1;
            if !head.is_empty() {
                let text = self.shape(&SharedString::from(head.to_string()), window);
                let chars = chars
                    .iter()
                    .filter(|(o, ..)| *o < head.len())
                    .map(|&(o, c, open)| {
                        let span = o..o + c.len_utf8();
                        Char { w: width(&text, &span), span, open }
                    })
                    .collect();
                fx.inline.entry(line).or_default().push(Inline::Closing { col: g.at - b.line_start(line), text: Box::new(text), chars });
            }
            if pieces.len() > 1 {
                let lines: Vec<_> = pieces[1..].iter().copied().map(gap_line).collect();
                let height = lines.len() as f32 * h * gap_left;
                fx.slides.push(Slide { row, inclusive: false, dy: height });
                fx.gaps.push(Gap { row, above: false, lines, height });
            }
        }
        for items in fx.inline.values_mut() {
            // Stable: at one column, newest (leftmost) ghost first, as `ghosts()` gives them.
            items.sort_by_key(Inline::col);
        }
        fx
    }
}

/// A line painted glyph by glyph from its resting layout (`colors`: byte
/// lengths and their colors). Inserted characters fade (`fades`) and open,
/// deleted ones close in `ghost`, and the rest slides by what is open. The
/// line is never re-laid out mid-motion, so kerning and ligatures hold and
/// the last frame is the resting frame: nothing settles when motion ends.
fn motion_line(
    line: ShapedLine,
    colors: Vec<(usize, Hsla)>,
    fades: Vec<(std::ops::Range<usize>, f32)>,
    items: Vec<Inline>,
    ghost: Hsla,
    hint: Hsla,
    line_h: f32,
) -> impl IntoElement {
    let width = (line.width.as_f32() + shift(&items, line.len(), true)).max(0.);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let baseline = o.y + (bounds.size.height - line.ascent - line.descent) / 2. + line.ascent;
            let color_at = |i: usize| {
                let mut end = 0;
                colors.iter().find(|(len, _)| {
                    end += len;
                    i < end
                })
                .or(colors.last())
                .map_or(ghost, |c| c.1)
            };
            // A glyph at `x`, cut to `clip` px wide while it opens or closes.
            let paint = |window: &mut Window, x: Pixels, font_id, g: &ShapedGlyph, color: Hsla, clip: Option<f32>| {
                let origin = point(x, baseline);
                let draw = |window: &mut Window| {
                    let _ = if g.is_emoji {
                        window.paint_emoji(origin, font_id, g.id, line.font_size)
                    } else {
                        window.paint_glyph(origin, font_id, g.id, line.font_size, color)
                    };
                };
                match clip {
                    Some(w) => window.with_content_mask(Some(ContentMask { bounds: Bounds::new(point(x, o.y), size(px(w), bounds.size.height)) }), draw),
                    None => draw(window),
                }
            };
            for run in &line.runs {
                for g in &run.glyphs {
                    let i = g.index;
                    let alpha = fades.iter().find(|(r, _)| r.contains(&i)).map_or(1., |f| f.1);
                    if alpha <= 0. {
                        continue;
                    }
                    let clip = items.iter().find_map(|it| match it {
                        Inline::Opening { chars, .. } => chars.iter().find(|c| c.span.contains(&i)).and_then(|c| (c.open < 1.).then_some(c.open * c.w)),
                        Inline::Closing { .. } | Inline::Hint { .. } => None,
                    });
                    let mut color = color_at(i);
                    color.a *= alpha;
                    paint(window, o.x + g.position.x + px(shift(&items, i, true)), run.font_id, g, color, clip);
                }
            }
            for (k, it) in items.iter().enumerate() {
                // A hint: its label in the gap it holds open, on a faint pill.
                if let Inline::Hint { col, text, w } = it {
                    let x = o.x + line.x_for_index(*col) + px(shift(&items[..k], *col, true));
                    let pill = Bounds::new(point(x, o.y + px(line_h * 0.15)), size(px(*w), px(line_h * 0.7)));
                    window.paint_quad(gpui::fill(pill, Hsla { a: 0.07, ..hint }).corner_radii(px(line_h * 0.15)));
                    for run in &text.runs {
                        for g in &run.glyphs {
                            paint(window, x + g.position.x, run.font_id, g, hint, None);
                        }
                    }
                    continue;
                }
                let Inline::Closing { col, text, chars } = it else { continue };
                // After everything before it, including newer ghosts at its column.
                let mut x = o.x + line.x_for_index(*col) + px(shift(&items[..k], *col, true));
                for c in chars {
                    if c.open > 0. {
                        let from = text.x_for_index(c.span.start);
                        for run in &text.runs {
                            for g in run.glyphs.iter().filter(|g| c.span.contains(&g.index)) {
                                paint(window, x + g.position.x - from, run.font_id, g, Hsla { a: ghost.a * c.open, ..ghost }, Some(c.open * c.w));
                            }
                        }
                    }
                    x += px(c.open * c.w);
                }
            }
        },
    )
    .flex_none()
    .w(px(width))
    .h(px(line_h))
}

impl Editor {
    /// A line laid out in its syntax colors and font styles, with its colors
    /// by run (byte length, color) for `motion_line`.
    fn shape_styled(
        &self,
        text: &SharedString,
        highlights: &[(std::ops::Range<usize>, HighlightStyle)],
        window: &Window,
    ) -> (ShapedLine, Vec<(usize, Hsla)>) {
        let base = font(self.font_family.clone());
        let run = |len: usize, style: Option<&HighlightStyle>| TextRun {
            len,
            font: match style.and_then(|s| s.font_style) {
                Some(s) => gpui::Font { style: s, ..base.clone() },
                None => base.clone(),
            },
            color: style.and_then(|s| s.color).unwrap_or(self.theme.text),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::new();
        let mut at = 0;
        for (r, style) in highlights {
            if r.start < at || r.end > text.len() || r.start >= r.end {
                continue;
            }
            if r.start > at {
                runs.push(run(r.start - at, None));
            }
            runs.push(run(r.end - r.start, Some(style)));
            at = r.end;
        }
        if at < text.len() || runs.is_empty() {
            runs.push(run(text.len() - at, None));
        }
        let colors = runs.iter().map(|r| (r.len, r.color)).collect();
        (window.text_system().shape_line(text.clone(), px(self.font_size), &runs, None), colors)
    }
}

pub(crate) fn highlight_style(colors: &Syntax, kind: Kind) -> HighlightStyle {
    let color: Hsla = match kind {
        Kind::Keyword | Kind::Tag => colors.keyword,
        Kind::Function => colors.function,
        Kind::Type | Kind::Constructor => colors.r#type,
        Kind::String => colors.string,
        Kind::Constant | Kind::Number => colors.constant,
        Kind::Comment => colors.comment,
        Kind::Macro => colors.r#macro,
        Kind::Attribute | Kind::Label => colors.attribute,
        Kind::Property => colors.property,
        Kind::Operator | Kind::Punctuation => colors.punctuation,
        Kind::Escape => colors.escape,
        Kind::Module => colors.module,
        Kind::VariableBuiltin => colors.builtin_variable,
        Kind::Parameter => colors.parameter,
    };
    HighlightStyle {
        color: Some(color),
        font_style: (kind == Kind::Comment).then_some(FontStyle::Italic),
        ..Default::default()
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.buffer.read(cx).buffer.text();
        let (start, end) = (from_utf16(&text, range.start), from_utf16(&text, range.end));
        *adjusted = Some(to_utf16(&text, start)..to_utf16(&text, end));
        Some(text[start..end].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut Context<Self>) -> Option<UTF16Selection> {
        let text = self.buffer.read(cx).buffer.text();
        let s = self.edit.primary();
        let r = s.range();
        Some(UTF16Selection { range: to_utf16(&text, r.start)..to_utf16(&text, r.end), reversed: s.head < s.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        let text = self.buffer.read(cx).buffer.text();
        self.marked.clone().map(|r| to_utf16(&text, r.start)..to_utf16(&text, r.end))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_for_input(range, cx);
        self.marked = None;
        self.insert(text, cx);
        self.completion_typed(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        new_text: &str,
        _: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_for_input(range, cx);
        self.insert(new_text, cx);
        let end = self.edit.primary().head;
        self.marked = (!new_text.is_empty()).then(|| end - new_text.len()..end);
    }

    fn bounds_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let at = from_utf16(&self.buffer.read(cx).buffer.text(), range.start);
        self.offset_bounds(at, window, cx)
    }

    fn character_index_for_point(
        &mut self,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let at = self.offset_at(position, window, cx);
        Some(to_utf16(&self.buffer.read(cx).buffer.text(), at))
    }
}

impl Editor {
    /// Before input replaces text: select the range it names (UTF-16), or
    /// the text being composed.
    fn select_for_input(&mut self, range: Option<std::ops::Range<usize>>, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let range = match range {
            Some(r) => {
                let text = b.text();
                Some(from_utf16(&text, r.start)..from_utf16(&text, r.end))
            }
            None => self.marked.clone(),
        };
        if let Some(r) = range {
            self.edit.set_selections(b, vec![Selection::new(r.start, r.end)]);
        }
    }
}
