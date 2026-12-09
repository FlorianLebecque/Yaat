//! Inlay hints (Gitea #1): the labels a language server shows inside the
//! code (a variable's type, an argument's parameter name), faint, as if
//! typed there. They are asked for the whole file a moment after it
//! changes, and drawn as an `Inline::Hint` in the line: a gap that never
//! closes, holding the label, the caret on its left and the text on its
//! right. A line shows its hints only while its text is the text they were
//! placed on, so an edit never leaves one in the wrong place; the answer to
//! the next request puts them back.

use std::{collections::HashMap, time::Duration};

use gpui::{Context, SharedString, Window};
use yaat_lsp::{Position, Range};

use super::{
    Editor, EditorSettings, Mode,
    text_motion::{Inline, TextMotion},
};
use crate::{lang::lsp::Lsp, shell::registry};

/// How long the text rests before the server is asked again.
const DELAY: Duration = Duration::from_millis(250);

#[derive(Default)]
pub(super) struct Hints {
    /// Per line: the text they were placed on, and each hint's byte column
    /// and label, in order.
    lines: HashMap<usize, (String, Vec<(usize, SharedString)>)>,
    /// The buffer version last asked for; None: ask again.
    asked: Option<u64>,
}

impl Editor {
    /// Asks the server for the file's hints, a moment after its text last
    /// changed, unless they were asked for this text already.
    pub(super) fn request_inlay_hints(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::File {
            return;
        }
        if !registry::settings::<EditorSettings>(cx, self.language).inlay_hints {
            if !self.inlay.lines.is_empty() {
                self.inlay = Hints::default();
                cx.notify();
            }
            return;
        }
        let version = self.buffer.read(cx).buffer.version();
        if self.inlay.asked == Some(version) {
            return;
        }
        let path = self.buffer.read(cx).path.clone();
        // A server still starting: the store's notice asks again.
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        self.inlay.asked = Some(version);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DELAY).await;
            let Ok(Some(range)) = this.update(cx, |e, cx| {
                let b = &e.buffer.read(cx).buffer;
                (b.version() == version).then(|| Range {
                    start: Position { line: 0, character: 0 },
                    end: Position { line: b.line_count() as u32, character: 0 },
                })
            }) else {
                return;
            };
            let encoding = client.encoding();
            let found = client.inlay_hints(&path, range).await.unwrap_or_default();
            this.update(cx, |e, cx| {
                // Typed meanwhile: the next answer places them.
                if e.buffer.read(cx).buffer.version() != version {
                    return;
                }
                let mut lines: HashMap<usize, (String, Vec<(usize, SharedString)>)> = HashMap::new();
                for hint in found {
                    let ix = hint.position.line as usize;
                    let Some(text) = e.lines.get(ix) else { continue };
                    let col = yaat_lsp::to_offset(text, Position { line: 0, character: hint.position.character }, encoding);
                    let entry = lines.entry(ix).or_insert_with(|| (text.to_string(), Vec::new()));
                    entry.1.push((col, hint.label.into()));
                }
                for (_, hints) in lines.values_mut() {
                    hints.sort_by_key(|(col, _)| *col);
                }
                e.inlay.lines = lines;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The language servers changed (one became ready, or reported): ask
    /// again if nothing came for this text yet (a server still indexing
    /// answers with nothing).
    pub(super) fn inlay_servers_changed(&mut self, cx: &mut Context<Self>) {
        if self.inlay.lines.is_empty() {
            self.inlay.asked = None;
        }
        self.request_inlay_hints(cx);
    }

    /// `line`'s hints (byte column, label), while its text is the one they
    /// were placed on.
    pub(super) fn line_hints(&self, line: usize) -> &[(usize, SharedString)] {
        match (self.inlay.lines.get(&line), self.lines.get(line)) {
            (Some((placed, hints)), Some(text)) if placed.as_str() == text.as_ref() => hints,
            _ => &[],
        }
    }

    /// Adds the hints of `lines` to this frame's inline items.
    pub(super) fn add_inlay_hints(&self, fx: &mut TextMotion, lines: impl Iterator<Item = usize>, window: &Window) {
        for line in lines {
            let hints = self.line_hints(line);
            if hints.is_empty() {
                continue;
            }
            let items = fx.inline.entry(line).or_default();
            for (col, label) in hints {
                let text = self.shape(label, window);
                let w = text.width.as_f32();
                items.push(Inline::Hint { col: *col, text: Box::new(text), w });
            }
            items.sort_by_key(Inline::col);
        }
    }

    /// How far right hints push what sits at `col` of `line`: hints before
    /// it, and at it too when `at_col` (the text; a caret stays left of them).
    pub(super) fn hints_shift(&self, line: usize, col: usize, at_col: bool, window: &Window) -> f32 {
        self.line_hints(line)
            .iter()
            .filter(|(c, _)| *c < col || (at_col && *c == col))
            .map(|(_, label)| self.shape(label, window).width.as_f32())
            .sum()
    }

    /// The column under `x` (resting text coordinates) of `line`, with its
    /// hints between the characters: on a hint, the column it stands at.
    pub(super) fn column_past_hints(&self, line: usize, x: f32, column_at: impl Fn(f32) -> usize, window: &Window) -> usize {
        let hints = self.line_hints(line);
        if hints.is_empty() {
            return column_at(x);
        }
        let mut before = 0.;
        for (col, label) in hints {
            let at = self.place(line, *col, window).1 + before;
            let w = self.shape(label, window).width.as_f32();
            if x < at {
                break;
            }
            if x < at + w {
                return *col;
            }
            before += w;
        }
        column_at(x - before)
    }
}
