//! Completion (Gitea #1): typing a word, or a character the language server
//! names (`.`, `::`), or Ctrl Space asks the server what could go there; the
//! answers are listed under the word, filtered as it grows. Up and Down pick,
//! Enter or Tab puts it in (with the imports it needs), Escape closes. The
//! caret leaving the word, a click or losing focus closes it too.

use gpui::{Context, ElementId, Window, div, point, prelude::*, px};
use yaat_core::text::buffer::{Author, Change};
use yaat_lsp::CompletionItem;
use yaat_ui::{
    components::{Surfaces, line, popover_row},
    motion::Enter,
    theme::{fonts, space},
};

use super::{Editor, Mode};
use crate::lang::lsp::Lsp;

/// Rows shown at once; the list scrolls to keep the picked one in them.
const ROWS: usize = 10;
const WIDTH: f32 = 440.;
/// The kind's column ("const" in the code font).
const KIND_W: f32 = 40.;

/// One answer.
struct Item {
    item: CompletionItem,
    /// Where the text it replaces starts (byte); it ends at the caret.
    start: usize,
}

/// The open list.
pub(super) struct Popup {
    /// Where the word being completed starts.
    start: usize,
    items: Vec<Item>,
    /// The items matching the word, best first, and the one picked.
    shown: Vec<usize>,
    selected: usize,
    /// The server listed only some: ask again as the word grows.
    incomplete: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The items whose filter text holds `query`'s letters in order (any
/// case), those starting with it first, then in the server's order.
fn filter(items: &[Item], query: &str) -> Vec<usize> {
    let query: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let holds = |text: &str| {
        let mut q = query.iter().peekable();
        for c in text.chars().flat_map(char::to_lowercase) {
            if q.peek() == Some(&&c) {
                q.next();
            }
        }
        q.peek().is_none()
    };
    let mut out: Vec<usize> = (0..items.len()).filter(|&i| holds(&items[i].item.filter_text)).collect();
    out.sort_by_cached_key(|&i| {
        let it = &items[i].item;
        let prefix: String = it.filter_text.chars().take(query.len()).flat_map(char::to_lowercase).collect();
        (prefix != query.iter().collect::<String>(), it.sort_text.clone(), it.label.clone())
    });
    out
}

/// A kind as a few letters.
fn kind_label(kind: Option<u8>) -> &'static str {
    match kind {
        Some(2 | 3) => "fn",
        Some(4) => "new",
        Some(5 | 10) => "fld",
        Some(6) => "var",
        Some(7 | 22) => "type",
        Some(8) => "ifc",
        Some(9) => "mod",
        Some(13 | 20) => "enum",
        Some(14) => "kw",
        Some(15) => "snip",
        Some(17 | 19) => "file",
        Some(21) => "const",
        Some(25) => "T",
        _ => "",
    }
}

impl Editor {
    /// Asks the server what could be typed at the caret. `trigger`: the
    /// character just typed that asked.
    pub(super) fn request_completion(&mut self, trigger: Option<char>, cx: &mut Context<Self>) {
        if self.mode != Mode::File || self.edit.selections().len() > 1 {
            return;
        }
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        if client.completion_triggers().is_none() {
            return;
        }
        let encoding = client.encoding();
        let text = self.buffer.read(cx).buffer.text();
        let caret = self.edit.primary().head;
        let start = self.word_at(caret, cx).start.min(caret);
        let position = yaat_lsp::to_position(&text, caret, encoding);
        self.completion_gen += 1;
        let generation = self.completion_gen;
        cx.spawn(async move |this, cx| {
            let Ok(list) = client.completion(&path, position, trigger).await else { return };
            this.update(cx, |e, cx| {
                if e.completion_gen != generation {
                    return;
                }
                let items = list
                    .items
                    .into_iter()
                    .map(|item| Item {
                        start: item.range.map_or(start, |r| yaat_lsp::to_offset(&text, r.start, encoding).min(caret)),
                        item,
                    })
                    .collect();
                e.completion = Some(Popup { start, items, shown: Vec::new(), selected: 0, incomplete: list.incomplete });
                e.hide_hover(cx);
                e.refilter(cx);
            })
            .ok();
        })
        .detach();
    }

    /// The user typed `text`: the list follows the word, or opens.
    pub(super) fn completion_typed(&mut self, text: &str, cx: &mut Context<Self>) {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else { return self.close_completion(cx) };
        let path = &self.buffer.read(cx).path;
        let client = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(path));
        let trigger = client.as_ref().and_then(|c| c.completion_triggers()).is_some_and(|t| t.contains(&c));
        match &self.completion {
            Some(p) if is_word(c) && p.incomplete => self.request_completion(None, cx),
            // Typing already filtered it.
            Some(_) if is_word(c) => {}
            _ if trigger => {
                self.close_completion(cx);
                self.request_completion(Some(c), cx);
            }
            // A word starts: ask (a number is not one).
            None if is_word(c) && !c.is_ascii_digit() => self.request_completion(None, cx),
            _ => self.close_completion(cx),
        }
    }

    /// Filters the list by the word typed so far; closes it once the caret
    /// leaves the word or nothing matches.
    pub(super) fn refilter(&mut self, cx: &mut Context<Self>) {
        let caret = self.edit.primary().head;
        let b = &self.buffer.read(cx).buffer;
        let Some(p) = self.completion.as_mut() else { return };
        let query = (p.start <= caret && b.line_of(p.start) == b.line_of(caret)).then(|| b.slice(p.start..caret));
        let Some(query) = query.filter(|q| q.chars().all(is_word)) else { return self.close_completion(cx) };
        p.shown = filter(&p.items, &query);
        p.selected = 0;
        if p.shown.is_empty() {
            return self.close_completion(cx);
        }
        cx.notify();
    }

    pub(super) fn close_completion(&mut self, cx: &mut Context<Self>) {
        self.completion_gen += 1;
        if self.completion.take().is_some() {
            cx.notify();
        }
    }

    /// A key while the list is open (the editor's commands ask first): true
    /// when the list took it.
    pub(super) fn completion_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.completion.as_mut() else { return false };
        let n = p.shown.len();
        match key {
            "up" => p.selected = p.selected.checked_sub(1).unwrap_or(n - 1),
            "down" => p.selected = (p.selected + 1) % n,
            "enter" | "tab" => {
                let picked = p.selected;
                self.accept_completion(picked, cx);
            }
            "escape" => self.close_completion(cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Puts the `ix`th shown item in, once the server has said which
    /// imports it needs.
    fn accept_completion(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(p) = self.completion.take() else { return };
        self.completion_gen += 1;
        let Some(Item { item, start }) = p.shown.get(ix).and_then(|&i| p.items.into_iter().nth(i)) else { return };
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else {
            return self.insert_completion(&item.insert_text, start, Vec::new(), cx);
        };
        cx.spawn(async move |this, cx| {
            let imports = client.completion_imports(&item).await.unwrap_or_default();
            this.update(cx, |e, cx| {
                let text = e.buffer.read(cx).buffer.text();
                let imports = yaat_lsp::to_byte_edits(&text, &imports, client.encoding());
                e.insert_completion(&item.insert_text, start, imports, cx);
            })
            .ok();
        })
        .detach();
    }

    /// `text` over `start`..the caret, with `imports`, as one undo step; the
    /// caret goes after it.
    fn insert_completion(&mut self, text: &str, start: usize, imports: Vec<(std::ops::Range<usize>, String)>, cx: &mut Context<Self>) {
        let caret = self.edit.primary().head;
        if start > caret {
            return;
        }
        let main = Change::new(start..caret, text);
        // Imports that would overlap the word are left out (LSP forbids them).
        let imports: Vec<Change> =
            imports.into_iter().filter(|(r, _)| r.end <= start || r.start >= caret).map(|(r, t)| Change::new(r, t)).collect();
        let before: isize =
            imports.iter().filter(|c| c.range.end <= start).map(|c| c.text.len() as isize - c.range.len() as isize).sum();
        let buffer = self.buffer.clone();
        let imported = buffer.update(cx, |f, cx| {
            let imported = f.buffer.edit(Author::User, imports.into_iter().chain([main.clone()])).is_ok();
            if !imported && let Err(e) = f.buffer.edit(Author::User, [main]) {
                eprintln!("yaat: completion failed: {e}");
            }
            cx.notify();
            imported
        });
        let at = (start as isize + if imported { before } else { 0 }) as usize + text.len();
        let b = &self.buffer.read(cx).buffer;
        self.edit.set_selections(b, vec![yaat_core::text::editing::Selection::caret(at)]);
        self.reveal_caret(cx);
        cx.notify();
    }

    /// The list, under the word, over everything and kept in the window.
    pub(super) fn render_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.completion.is_some() && !self.focus.is_focused(window) {
            self.completion = None;
        }
        let start = self.completion.as_ref()?.start;
        let bounds = self.offset_bounds(start, window, cx)?;
        let p = self.completion.as_ref()?;
        let t = self.theme;
        let first = p.selected.saturating_sub(ROWS - 1).min(p.shown.len().saturating_sub(ROWS));
        let rows: Vec<_> = p.shown[first..(first + ROWS).min(p.shown.len())]
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let (ix, item) = (first + k, &p.items[i].item);
                popover_row(&t, ElementId::NamedInteger("completion".into(), ix as u64), ix == p.selected)
                    .gap(px(space::S8))
                    .child(div().flex_none().w(px(KIND_W)).text_color(t.text_faint).child(kind_label(item.kind)))
                    .child(line(item.label.clone()).flex_none().max_w(px(WIDTH * 0.6)).truncate().text_color(t.text))
                    .children(item.detail.clone().map(|d| div().flex_1().min_w_0().truncate().text_color(t.text_muted).child(d)))
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |e, _, _, cx| {
                        cx.stop_propagation();
                        e.accept_completion(ix, cx);
                    }))
            })
            .collect();
        let card = div()
            .w(px(WIDTH))
            .occlude()
            .p(px(t.style.row_inset))
            .flex()
            .flex_col()
            .raised(&t)
            .font_family(self.font_family.clone())
            .text_size(px(fonts::SECONDARY))
            .children(rows)
            .fade_in("completion");
        let anchor = bounds.bottom_left() + point(-px(space::S10 + t.style.row_inset), px(space::S2));
        Some(gpui::deferred(gpui::anchored().position(anchor).snap_to_window().child(card)).with_priority(2))
    }
}

#[test]
fn completions_filter_by_letters_in_order_prefix_first() {
    let item = |label: &str, sort: &str| Item {
        item: CompletionItem {
            label: label.into(),
            kind: None,
            detail: None,
            filter_text: label.into(),
            sort_text: sort.into(),
            insert_text: label.into(),
            range: None,
            additional_edits: Vec::new(),
            raw: serde_json::Value::Null,
        },
        start: 0,
    };
    let items = [item("to_string", "1"), item("String", "2"), item("strip_prefix", "3"), item("len", "0")];
    // "str": the ones starting with it, in the server's order, then the rest holding it.
    assert_eq!(filter(&items, "str"), [1, 2, 0]);
    assert_eq!(filter(&items, "sp"), [2]);
    assert_eq!(filter(&items, ""), [3, 0, 1, 2]);
    assert!(filter(&items, "xyz").is_empty());
}
