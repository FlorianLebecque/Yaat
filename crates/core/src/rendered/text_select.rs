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
mod tests;
