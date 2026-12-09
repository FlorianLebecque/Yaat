//! Go to line (Ctrl G): a field over the file's top right that takes a line,
//! or `line:column`.

use gpui::{Context, Entity, Subscription, Window, prelude::*};
use yaat_core::text::editing::Selection;

use super::{Editor, EditorEvent, Mode};

/// Go to line's field, over the file's top right.
pub(super) const GO_TO_W: f32 = 280.;

/// Go to line's field and what it listens to.
pub(super) struct GoToLine {
    pub(super) field: Entity<Editor>,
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

impl Editor {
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
}
