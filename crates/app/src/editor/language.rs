//! What the language server says of the code: its problems, the hover card,
//! go to definition, find references and rename.

use std::{
    cell::Cell,
    rc::Rc,
    time::Duration,
};

use gpui::{
    App, Bounds, Context, Entity, Hsla, MouseMoveEvent, Pixels, SharedString, Subscription, Window, canvas, div, point, prelude::*, px,
    size,
};
use yaat_core::text::editing::Selection;
use yaat_lsp::{Encoding, Position, Renamable, Severity};
use yaat_ui::{
    Theme,
    components::Surfaces,
    menu::{AIM_DELAY, in_safe_zone},
    motion::Enter,
    theme::{fonts, metrics, space},
};

use super::{CARET_W, Editor, EditorEvent, Mode};
use crate::{
    lang::lsp::Lsp,
    render::markdown::{self as md_view, Markdown},
    render::text_select::Selectable,
};

/// How long the pointer rests on code before its hover card shows.
const HOVER_DELAY: Duration = Duration::from_millis(450);
/// The hover card's widest, and its gap below the pointer.
const HOVER_W: f32 = 520.;
const HOVER_GAP: f32 = 14.;
/// The rename box's width.
const RENAME_W: f32 = 280.;

/// What the pointer rests on: the problems there and what the language
/// server says of the word.
pub(super) struct HoverCard {
    /// The word it is about (byte range in the text), and where the pointer was.
    word: std::ops::Range<usize>,
    at: gpui::Point<Pixels>,
    /// Each problem's severity and readable message (Markdown, parsed).
    problems: Vec<(Severity, String, yaat_core::rendered::markdown::Doc)>,
    doc: Option<(String, yaat_core::rendered::markdown::Doc)>,
    /// Its text, selectable to copy.
    select: Selectable,
    /// Where it was drawn last frame: the target of menu aim.
    pub(super) bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Menu aim: where the pointer last was on the word, the corner of the
    /// safe zone toward the card. None once the pointer reached the card.
    aim_from: Option<gpui::Point<Pixels>>,
}

/// The rename box: a field under the symbol, filled with its name.
pub(super) struct RenameBox {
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
pub(super) type LineProblems = std::collections::HashMap<usize, (Severity, Vec<(std::ops::Range<usize>, Severity)>)>;

/// A problem's colour: errors in the theme's red, warnings in its warning
/// hue, the rest faint.
pub(crate) fn severity_color(t: &Theme, s: Severity) -> Hsla {
    match s {
        Severity::Error => t.ansi[1],
        Severity::Warning => t.warning,
        Severity::Info | Severity::Hint => t.text_faint,
    }
}

impl Editor {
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
    pub(super) fn problems_by_line(&self, cx: &App) -> LineProblems {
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
    pub(super) fn word_at(&self, at: usize, cx: &App) -> std::ops::Range<usize> {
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
    pub(super) fn hover_move(&mut self, p: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn hide_hover(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn definition_at(&mut self, at: usize, cx: &mut Context<Self>) {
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
    pub(super) fn references_at(&mut self, at: usize, cx: &mut Context<Self>) {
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
    pub(super) fn rename_at(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn render_rename(&self) -> Option<impl IntoElement> {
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
    pub(super) fn offset_bounds(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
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
    pub(super) fn render_hover(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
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
}
