//! The `"editor"` settings: the code font, line height, text motion, the
//! caret line's band, block guides, minimap, format on save, inlay hints and
//! tab size.

use gpui::App;
use serde::{Deserialize, Serialize};
use yaat_ui::{Theme, theme::fonts};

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
    /// Who last changed a line, faint after its text.
    pub inline_blame: InlineBlame,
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

/// Which line `editor.inline_blame` shows the blame of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InlineBlame {
    Off,
    /// The main caret's, once the text has rested.
    #[default]
    Caret,
    /// The one under the pointer.
    Hover,
}

/// How long text motion takes, from `editor.motion`: 0 with reduced motion.
pub fn motion_scale(settings: &EditorSettings, cx: &App) -> f32 {
    if cx.reduce_motion() { 0. } else { settings.motion.clamp(0., 4.) }
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { font_family: None, font_size: fonts::CODE_SIZE, line_height: 22., motion: 1., line_highlight: LineHighlight::All, guides: Guides::All, minimap: true, format_on_save: false, inlay_hints: true, tab_size: 4., inline_blame: InlineBlame::Caret }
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
            Field {
                key: "inline_blame",
                title: "Inline blame",
                help: "Who last changed a line and why, faint after its text: the caret's line once typing rests, the line under the pointer, or none. The status bar shows the caret's line either way.",
                kind: Kind::Choice(&["caret", "hover", "off"]),
            },
        ]
    };
}
