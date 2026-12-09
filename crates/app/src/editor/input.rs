//! The platform's text input: typing and composing with an input method,
//! in the UTF-16 offsets it counts in.

use gpui::{Bounds, Context, EntityInputHandler, Pixels, UTF16Selection, Window};
use yaat_core::text::editing::Selection;

use super::Editor;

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
