//! A file tab's minimap (Gitea #53): the file's rows as thin bars in their
//! syntax colours down the right edge, the part on screen as a band. A file
//! taller than the minimap scrolls it along with the text, as far as the
//! text has gone. A click glides there, centred; dragging the band moves the
//! text with it. `editor.minimap` turns it off.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, canvas, div,
    fill, point, prelude::*, px, size,
};
use yaat_ui::Theme;

use yaat_core::vcs::git::Mark;
use yaat_lsp::Severity;

use super::{
    Editor, Mode, Row,
    language::{LineProblems, severity_color},
    render::highlight_style,
};

/// The minimap's width, taken from the text's.
pub(super) const WIDTH: f32 = 96.;
/// One row of the file, and one column of its text, in the minimap.
const ROW_H: f32 = 2.;
const COL_W: f32 = 1.;
/// Columns a tab takes.
const TAB: usize = 4;
/// Room on its left before the first column.
const LEFT: f32 = 6.;

/// The minimap's state between frames.
#[derive(Default)]
pub(super) struct Minimap {
    /// Where it was drawn, in window coordinates.
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// A band drag under way: the pointer's y and the scroll offset when it began.
    drag: Rc<Cell<Option<(f32, f32)>>>,
}

/// One painted run: its row, first column, length in columns and colour.
type Run = (usize, usize, usize, Hsla);

/// Something to find in the file, by rows `start..end`: a git change, an
/// agent's edit waiting for review, an error or a warning.
pub(super) type RowMark = (usize, usize, Hsla);

/// The marks strip along the minimap's left edge.
const MARK_W: f32 = 3.;

impl Editor {
    /// What there is to find in the file, by rows: git changes (added green,
    /// changed blue, removed red, as in the gutter), agent edits in the
    /// agent's hue, errors and warnings in theirs.
    pub(super) fn row_marks(&self, t: &Theme, problems: &LineProblems) -> Vec<RowMark> {
        let row = |line: usize| self.line_rows.get(line).copied();
        let mut out = Vec::new();
        for (&line, mark) in &self.git_marks {
            let color = match mark {
                Mark::Added => t.ansi[2],
                Mark::Changed => t.ansi[4],
                Mark::DeletedAbove | Mark::DeletedBelow => t.ansi[1],
            };
            out.extend(row(line).map(|r| (r, r + 1, color)));
        }
        for h in &self.hunks {
            let (a, z) = (h.current_lines.start, h.current_lines.end.max(h.current_lines.start + 1));
            if let (Some(ra), Some(rz)) = (row(a), row(z - 1)) {
                out.push((ra, rz + 1, t.origin.agent));
            }
        }
        for (&line, (worst, _)) in problems {
            if matches!(worst, Severity::Error | Severity::Warning) {
                out.extend(row(line).map(|r| (r, r + 1, severity_color(t, *worst))));
            }
        }
        out
    }

    pub(super) fn minimap_shown(&self) -> bool {
        self.mode == Mode::File && self.minimap_on
    }

    /// How far the minimap itself is scrolled when the scroll offset is
    /// `s`: it keeps pace with the text, so its end shows when the text's does.
    fn minimap_offset(&self, s: f32, view_h: f32) -> f32 {
        let content = self.rows.len() as f32 * ROW_H;
        let max = self.scroll.max();
        if content <= view_h || max <= 0. { 0. } else { (s / max).clamp(0., 1.) * (content - view_h) }
    }

    /// Where the band starts, in the minimap, at scroll offset `s`.
    fn band_y(&self, s: f32, view_h: f32) -> f32 {
        s / self.line_h * ROW_H - self.minimap_offset(s, view_h)
    }

    /// Scrolls so that the minimap's `y` (window) is the middle of the view.
    fn minimap_to(&mut self, y: f32, glide: bool, cx: &mut Context<Self>) {
        let Some(b) = self.minimap.bounds.get() else { return };
        let view_h = b.size.height.as_f32();
        let local = y - b.origin.y.as_f32();
        let row = (local + self.minimap_offset(self.scroll.offset(), view_h)) / ROW_H;
        let target = (row * self.line_h - view_h / 2.).clamp(0., self.scroll.max());
        if glide {
            self.scroll.glide_to(target, Instant::now());
        } else {
            self.scroll.jump_to(target);
        }
        cx.notify();
    }

    /// The band follows the pointer: the offset moves by what the band
    /// moved, at the band's own rate.
    fn minimap_drag(&mut self, y: f32, cx: &mut Context<Self>) {
        let (Some((from, at)), Some(b)) = (self.minimap.drag.get(), self.minimap.bounds.get()) else { return };
        let (view_h, max) = (b.size.height.as_f32(), self.scroll.max());
        let rate = if max > 0. { self.band_y(max, view_h) / max } else { 0. };
        if rate <= 0. {
            return;
        }
        self.scroll.jump_to((at + (y - from) / rate).clamp(0., max));
        cx.notify();
    }

    /// The runs to paint for the rows that show, from `first`.
    fn minimap_runs(&self, t: &Theme, first: usize, count: usize) -> Vec<Run> {
        let mut out = Vec::new();
        for (r, row) in self.rows.iter().enumerate().skip(first).take(count) {
            match row {
                Row::Line { ix, start, end, .. } => {
                    let full = &self.lines[*ix];
                    let spans = self.spans.get(*ix);
                    for (col, len, byte) in line_runs(&full[..(*end).min(full.len())], *start) {
                        let color = spans
                            .and_then(|s| s.iter().find(|(range, _)| range.contains(&byte)))
                            .and_then(|(_, k)| highlight_style(&t.syntax, *k).color)
                            .unwrap_or(t.text_muted);
                        out.push((r, col, len, color));
                    }
                }
                Row::Removed(text) => out.extend(line_runs(text, 0).into_iter().map(|(c, l, _)| (r, c, l, t.text_faint))),
                _ => {}
            }
        }
        out
    }

    /// The minimap, over the right edge of the lines area.
    pub(super) fn render_minimap(&self, t: &Theme, view_h: f32, marks: &[RowMark], cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.minimap_shown() || view_h <= 0. {
            return None;
        }
        let offset = self.scroll.offset();
        let mm_offset = self.minimap_offset(offset, view_h);
        let first = (mm_offset / ROW_H).floor() as usize;
        let count = (view_h / ROW_H).ceil() as usize + 1;
        let runs = self.minimap_runs(t, first, count);
        let marks: Vec<RowMark> = marks.iter().copied().filter(|&(a, z, _)| z > first && a < first + count).collect();
        let band_y = self.band_y(offset, view_h);
        let band_h = (view_h / self.line_h * ROW_H).max(ROW_H * 4.);
        let shift = mm_offset - first as f32 * ROW_H;
        let bounds = self.minimap.bounds.clone();
        let dragging = self.minimap.drag.get().is_some();
        let editor = cx.entity().downgrade();
        let paint = canvas(
            move |b, _, _| bounds.set(Some(b)),
            move |b, _, window, _| {
                let top = |row: usize| b.origin.y + px(row as f32 * ROW_H - first as f32 * ROW_H - shift);
                for &(a, z, color) in &marks {
                    let h = ((z - a) as f32 * ROW_H).max(ROW_H);
                    window.paint_quad(fill(Bounds::new(point(b.origin.x + px(1.), top(a)), size(px(MARK_W), px(h))), color));
                }
                for &(row, col, len, color) in &runs {
                    let x = b.origin.x + px(LEFT + col as f32 * COL_W);
                    let y = b.origin.y + px((row - first) as f32 * ROW_H - shift);
                    let w = (len as f32 * COL_W).min(WIDTH - LEFT - col as f32 * COL_W);
                    if w > 0. {
                        window.paint_quad(fill(Bounds::new(point(x, y), size(px(w), px(ROW_H * 0.75))), color.opacity(0.7)));
                    }
                }
            },
        )
        .absolute()
        .size_full();
        // While the band is dragged, the pointer is heard window-wide.
        let listen = {
            let drag = self.minimap.drag.clone();
            let editor = editor.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    if drag.get().is_none() {
                        return;
                    }
                    let moved = editor.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, _, _, cx| {
                        moved.update(cx, |this, cx| this.minimap_drag(e.position.y.as_f32(), cx)).ok();
                    });
                    let done = drag.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                        if done.take().is_some() {
                            window.refresh();
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        Some(
            div()
                .id("minimap")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(WIDTH))
                .bg(t.editor)
                .border_l(px(t.style.border_width))
                .border_color(t.hairline)
                .cursor_default()
                .occlude()
                .child(paint)
                .child(listen)
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(band_y))
                        .h(px(band_h))
                        .bg(t.text_faint.opacity(if dragging { 0.22 } else { 0.12 }))
                        .hover(|d| d.bg(t.text_faint.opacity(0.2))),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        let Some(b) = this.minimap.bounds.get() else { return };
                        let y = e.position.y.as_f32();
                        let local = y - b.origin.y.as_f32();
                        if (band_y..band_y + band_h).contains(&local) {
                            this.minimap.drag.set(Some((y, this.scroll.offset())));
                        } else {
                            this.minimap_to(y, true, cx);
                        }
                        window.refresh();
                    }),
                )
                .into_any_element(),
        )
    }
}

/// A line's runs of non-blank text from byte `skip` (a wrapped row's start):
/// first column, length in columns, and the byte each starts at (for its
/// syntax colour). Tabs reach the next stop of `TAB`.
fn line_runs(text: &str, skip: usize) -> Vec<(usize, usize, usize)> {
    let (mut out, mut col, mut run) = (Vec::new(), 0usize, None::<(usize, usize, usize)>);
    for (byte, ch) in text.char_indices().filter(|(b, _)| *b >= skip) {
        if ch.is_whitespace() {
            out.extend(run.take());
            col += if ch == '\t' { TAB - col % TAB } else { 1 };
            continue;
        }
        match &mut run {
            Some((_, len, _)) => *len += 1,
            None => run = Some((col, 1, byte)),
        }
        col += 1;
    }
    out.extend(run);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_of_text_with_their_columns() {
        assert_eq!(line_runs("let x = 1;", 0), [(0, 3, 0), (4, 1, 4), (6, 1, 6), (8, 2, 8)]);
        // A tab reaches the next stop.
        assert_eq!(line_runs("\tfoo", 0), [(4, 3, 1)]);
        // A wrapped row starts at its own column 0.
        assert_eq!(line_runs("abc def", 4), [(0, 3, 4)]);
        assert!(line_runs("   ", 0).is_empty());
    }
}
