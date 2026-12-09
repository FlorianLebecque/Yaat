//! A selection over rendered text: text drawn as separate pieces (a
//! paragraph, a heading, a code line, a table cell, a message), each laid
//! out on its own, read as one document. A position is a piece and a byte
//! offset in its text; pieces are ordered by their ids, which the renderer
//! hands out in document order.
//!
//! The view records its pieces each frame and maps the pointer to a
//! position with their layouts; this module holds what needs no layout:
//! ordering, what a selection covers in each piece and on each row, words,
//! and the plain text it copies.

use std::ops::Range;

use crate::text::editing::{Class, class};

/// A piece of text, ordered first by `group` (a message, a document), then
/// by `index` within it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PieceId {
    pub group: u64,
    pub index: u32,
}

/// A place between two characters: in document order, by piece, then offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pos {
    pub piece: PieceId,
    pub offset: usize,
}

/// What separates a piece from the one before it in copied text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Break {
    /// A new block: a blank line.
    #[default]
    Block,
    /// The next line of the same block: a code line, a list item, a table row.
    Line,
    /// The next cell of a table row: a tab.
    Cell,
}

impl Break {
    fn text(self) -> &'static str {
        match self {
            Break::Block => "\n\n",
            Break::Line => "\n",
            Break::Cell => "\t",
        }
    }
}

/// One piece as drawn: its text, and how it joins the piece before it.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece<S> {
    pub id: PieceId,
    pub text: S,
    pub brk: Break,
    /// Copied before the text when the selection takes its start: a list
    /// item's marker ("- ", "1. ").
    pub lead: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    /// Where it started; the head is where it is being dragged.
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn caret(at: Pos) -> Self {
        Self { anchor: at, head: at }
    }

    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// The bytes of `piece` (whose text is `len` long) it covers, and
    /// whether it runs on past the piece's end. None when it misses the piece.
    pub fn within(&self, piece: PieceId, len: usize) -> Option<(Range<usize>, bool)> {
        let (start, end) = (self.start(), self.end());
        if self.is_empty() || piece < start.piece || piece > end.piece {
            return None;
        }
        let from = if piece == start.piece { start.offset.min(len) } else { 0 };
        let to = if piece == end.piece { end.offset.min(len) } else { len };
        Some((from..to.max(from), end.piece > piece))
    }
}

/// The span of a drag's unit around a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// A single click: the position itself.
    Char,
    /// A double click: the word (or run of spaces or punctuation).
    Word,
    /// A triple click: the whole piece (a paragraph, a code line).
    Piece,
}

/// The span of `unit` around `at`, in a piece whose text is `text`.
pub fn unit_at(text: &str, at: Pos, unit: Unit) -> (Pos, Pos) {
    let range = match unit {
        Unit::Char => at.offset..at.offset,
        Unit::Word => word_at(text, at.offset),
        Unit::Piece => 0..text.len(),
    };
    let pos = |offset| Pos { piece: at.piece, offset };
    (pos(range.start), pos(range.end))
}

/// A drag from the unit span `from` (where the button went down) to the unit
/// span `to` (under the pointer now): both are covered, and the anchor stays
/// at the far side of `from`.
pub fn extend(from: (Pos, Pos), to: (Pos, Pos)) -> Selection {
    if to.0 < from.0 { Selection { anchor: from.1, head: to.0 } } else { Selection { anchor: from.0, head: to.1 } }
}

/// The word (or run of spaces, or of punctuation) at byte `at`: the
/// character after it, else the one before. Stops at line breaks.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let at = floor_char(text, at);
    let after = text[at..].chars().next().filter(|c| *c != '\n');
    let Some(c) = after.or_else(|| text[..at].chars().next_back()) else { return at..at };
    let k = class(c);
    if k == Class::Newline {
        return at..at;
    }
    let start = text[..at].char_indices().rev().take_while(|(_, c)| class(*c) == k).last().map_or(at, |(i, _)| i);
    let end = text[at..].char_indices().find(|(_, c)| class(*c) != k).map_or(text.len(), |(i, _)| at + i);
    start..end
}

fn floor_char(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Everything in `pieces` (in document order).
pub fn select_all<S: AsRef<str>>(pieces: &[Piece<S>]) -> Option<Selection> {
    let (first, last) = (pieces.first()?, pieces.last()?);
    let anchor = Pos { piece: first.id, offset: 0 };
    let head = Pos { piece: last.id, offset: last.text.as_ref().len() };
    Some(Selection { anchor, head })
}

/// The selection as plain text: each piece's part, joined by the pieces'
/// breaks; a list item's marker leads it when its start is taken.
pub fn copy_text<S: AsRef<str>>(pieces: &[Piece<S>], sel: &Selection) -> String {
    let mut out = String::new();
    let mut first = true;
    for p in pieces {
        let text = p.text.as_ref();
        let Some((range, _)) = sel.within(p.id, text.len()) else { continue };
        if !first {
            out.push_str(p.brk.text());
        }
        if range.start == 0 && (!first || sel.start().offset == 0) {
            out.push_str(p.lead.as_deref().unwrap_or(""));
        }
        out.push_str(text.get(range).unwrap_or(""));
        first = false;
    }
    out
}

/// One row of a laid-out piece: its bytes, and whether it ends at a line
/// break or the piece's end (`hard`) rather than a soft wrap.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub range: Range<usize>,
    pub hard: bool,
}

/// What a selection covering `sel` of a piece paints on each of its rows:
/// (row index, the bytes, whether it shows past the row's end because it
/// takes the line break). `past_end`: it runs on past the piece.
pub fn row_spans(rows: &[Row], sel: Range<usize>, past_end: bool) -> Vec<(usize, Range<usize>, bool)> {
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let r = &row.range;
        if sel.start > r.end || sel.end < r.start {
            continue;
        }
        let last = i + 1 == rows.len();
        let past = row.hard && (sel.end > r.end || (last && past_end));
        let (a, z) = (sel.start.max(r.start), sel.end.min(r.end));
        if a < z || past {
            out.push((i, a..z.max(a), past));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(group: u64, index: u32) -> PieceId {
        PieceId { group, index }
    }

    fn pos(group: u64, index: u32, offset: usize) -> Pos {
        Pos { piece: id(group, index), offset }
    }

    fn piece(group: u64, index: u32, text: &str, brk: Break) -> Piece<&str> {
        Piece { id: id(group, index), text, brk, lead: None }
    }

    #[test]
    fn positions_order_by_group_then_piece_then_offset() {
        assert!(pos(1, 9, 50) < pos(2, 0, 0), "a later message comes after");
        assert!(pos(1, 2, 50) < pos(1, 3, 0));
        assert!(pos(1, 2, 3) < pos(1, 2, 4));
        let backwards = Selection { anchor: pos(1, 3, 2), head: pos(1, 1, 5) };
        assert_eq!((backwards.start(), backwards.end()), (pos(1, 1, 5), pos(1, 3, 2)));
    }

    #[test]
    fn within_clips_to_each_piece() {
        let sel = Selection { anchor: pos(0, 1, 3), head: pos(0, 3, 2) };
        assert_eq!(sel.within(id(0, 0), 10), None);
        assert_eq!(sel.within(id(0, 1), 10), Some((3..10, true)));
        assert_eq!(sel.within(id(0, 2), 4), Some((0..4, true)), "a piece in between is whole");
        assert_eq!(sel.within(id(0, 3), 10), Some((0..2, false)));
        assert_eq!(sel.within(id(0, 4), 10), None);
        assert_eq!(Selection::caret(pos(0, 1, 3)).within(id(0, 1), 10), None, "a caret covers nothing");
        // Offsets past a shorter text (the text changed) are clamped.
        assert_eq!(sel.within(id(0, 1), 2), Some((2..2, true)));
    }

    #[test]
    fn copied_text_joins_pieces_by_their_breaks() {
        let pieces = [
            piece(0, 0, "Title", Break::Block),
            piece(0, 1, "Some text.", Break::Block),
            piece(0, 2, "fn a() {", Break::Block),
            piece(0, 3, "}", Break::Line),
            Piece { lead: Some("- ".into()), ..piece(0, 4, "one", Break::Block) },
            Piece { lead: Some("- ".into()), ..piece(0, 5, "two", Break::Line) },
            piece(0, 6, "a", Break::Block),
            piece(0, 7, "b", Break::Cell),
            piece(1, 0, "Next message", Break::Block),
        ];
        let all = select_all(&pieces).unwrap();
        assert_eq!(copy_text(&pieces, &all), "Title\n\nSome text.\n\nfn a() {\n}\n\n- one\n- two\n\na\tb\n\nNext message");
        // Mid-piece ends; a marker only leads an item whose start is taken.
        let part = Selection { anchor: pos(0, 1, 5), head: pos(0, 4, 2) };
        assert_eq!(copy_text(&pieces, &part), "text.\n\nfn a() {\n}\n\n- on");
        let inside = Selection { anchor: pos(0, 4, 1), head: pos(0, 5, 3) };
        assert_eq!(copy_text(&pieces, &inside), "ne\n- two");
        let from_start = Selection { anchor: pos(0, 5, 0), head: pos(0, 5, 3) };
        assert_eq!(copy_text(&pieces, &from_start), "- two");
    }

    #[test]
    fn words_and_drags_by_unit() {
        let text = "let x = foo_bar(1);\nnext";
        assert_eq!(&text[word_at(text, 9)], "foo_bar");
        assert_eq!(&text[word_at(text, 8)], "foo_bar", "at a word's start");
        assert_eq!(&text[word_at(text, 15)], "(", "punctuation runs");
        assert_eq!(&text[word_at(text, 19)], ");", "before a line break: the run before");
        assert_eq!(word_at("", 0), 0..0);
        assert_eq!(&"héllo wörld"[word_at("héllo wörld", 2)], "héllo", "inside a character");

        let at = pos(0, 0, 9);
        let word = unit_at(text, at, Unit::Word);
        assert_eq!(word, (pos(0, 0, 8), pos(0, 0, 15)));
        assert_eq!(unit_at(text, at, Unit::Piece), (pos(0, 0, 0), pos(0, 0, text.len())));
        // Dragging back from a word keeps the whole word, anchored at its end.
        let back = extend(word, unit_at(text, pos(0, 0, 1), Unit::Word));
        assert_eq!(back, Selection { anchor: pos(0, 0, 15), head: pos(0, 0, 0) });
        let on = extend(word, unit_at(text, pos(0, 1, 2), Unit::Char));
        assert_eq!(on, Selection { anchor: pos(0, 0, 8), head: pos(0, 1, 2) });
    }

    #[test]
    fn rows_paint_their_part_and_past_line_breaks() {
        // "aaaa bbbb\ncc": a soft wrap after "aaaa ", a line break after "bbbb".
        let rows = [Row { range: 0..5, hard: false }, Row { range: 5..9, hard: true }, Row { range: 10..12, hard: true }];
        assert_eq!(row_spans(&rows, 2..7, false), vec![(0, 2..5, false), (1, 5..7, false)]);
        assert_eq!(row_spans(&rows, 7..11, false), vec![(1, 7..9, true), (2, 10..11, false)], "takes the line break");
        assert_eq!(row_spans(&rows, 5..7, false), vec![(1, 5..7, false)], "starting at a wrap: nothing on the row before");
        assert_eq!(row_spans(&rows, 10..12, true), vec![(2, 10..12, true)], "runs on into the next piece");
        // An empty piece (a blank code line) inside a selection shows its break.
        assert_eq!(row_spans(&[Row { range: 0..0, hard: true }], 0..0, true), vec![(0, 0..0, true)]);
    }
}
