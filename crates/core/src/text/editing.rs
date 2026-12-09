//! Selections on a `Buffer` and the edits made through them: the model every
//! text field in Yaat shares, file tabs and the agent prompt alike (Stele:
//! `project/yaat/architecture/one-text-edit-widget`).
//!
//! A selection is an anchor and a head (byte offsets); the head is the caret.
//! There is always at least one selection. Selections are kept sorted and
//! merged. Changes made by anyone else move them (`sync`).

use std::ops::Range;

use crate::text::buffer::{Author, Buffer, Change, EditError, TxId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// Column (in characters) vertical moves aim for, kept across short lines.
    goal: Option<usize>,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self { anchor: at, head: at, goal: None }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head, goal: None }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    /// Up or down by this many lines.
    PageUp(usize),
    PageDown(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delete {
    /// The character before the caret (Backspace).
    Back,
    /// The character after the caret (Delete).
    Forward,
    WordBack,
    WordForward,
    /// From the caret to the line's start.
    LineBack,
}

/// Character classes for word motion.
#[derive(PartialEq, Clone, Copy)]
pub(crate) enum Class {
    Space,
    Word,
    Punct,
    Newline,
}

pub(crate) fn class(c: char) -> Class {
    if c == '\n' {
        Class::Newline
    } else if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

/// What the current undo group is collecting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Typing,
    Deleting,
}

/// Selections over one buffer, and how far into its history they are mapped.
#[derive(Debug, Clone)]
pub struct EditState {
    selections: Vec<Selection>,
    /// Transactions of the buffer the selections are mapped through.
    seen: usize,
    /// The open undo group: consecutive typing (or deleting) joins it until
    /// the caret moves, a line or a new word starts, or someone else edits.
    run: Option<(Run, u64)>,
    /// Folded lines, sorted and apart: carets step over them.
    folded: Vec<Range<usize>>,
}

impl EditState {
    /// One caret at the start.
    pub fn new(buffer: &Buffer) -> Self {
        Self { selections: vec![Selection::caret(0)], seen: buffer.history().len(), run: None, folded: Vec::new() }
    }

    /// The lines folded away, sorted and apart; the line before each stays.
    pub fn set_folded(&mut self, folded: Vec<Range<usize>>) {
        self.folded = folded;
    }

    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// The last selection: the one the view keeps in sight.
    pub fn primary(&self) -> Selection {
        *self.selections.last().expect("never empty")
    }

    pub fn set_selections(&mut self, buffer: &Buffer, selections: Vec<Selection>) {
        self.sync(buffer);
        self.run = None;
        let len = buffer.len();
        self.selections = selections
            .into_iter()
            .map(|s| Selection { anchor: s.anchor.min(len), head: s.head.min(len), goal: s.goal })
            .collect();
        if self.selections.is_empty() {
            self.selections.push(Selection::caret(0));
        }
        self.normalize();
    }

    /// Selects the word (or run of spaces, or punctuation) at `at`: double click.
    pub fn select_word(&mut self, buffer: &Buffer, at: usize) {
        let pick = buffer.char_at(at).filter(|c| *c != '\n').or_else(|| buffer.char_before(at));
        let Some(c) = pick else { return self.set_selections(buffer, vec![Selection::caret(at)]) };
        let k = class(c);
        let (mut start, mut end) = (at, at);
        while buffer.char_before(start).is_some_and(|c| class(c) == k && k != Class::Newline) {
            start = buffer.prev_char(start);
        }
        while buffer.char_at(end).is_some_and(|c| class(c) == k && k != Class::Newline) {
            end = buffer.next_char(end);
        }
        self.set_selections(buffer, vec![Selection::new(start, end)]);
    }

    /// Selects the line at `at`, with its line break: triple click.
    pub fn select_line(&mut self, buffer: &Buffer, at: usize) {
        let line = buffer.line_of(at);
        self.set_selections(buffer, vec![Selection::new(buffer.line_start(line), buffer.line_start(line + 1))]);
    }

    pub fn select_all(&mut self, buffer: &Buffer) {
        self.set_selections(buffer, vec![Selection::new(0, buffer.len())]);
    }

    /// Moves the selections through changes made since they were last
    /// mapped (agent writes, other views of the same buffer).
    pub fn sync(&mut self, buffer: &Buffer) {
        let history = buffer.history();
        if self.seen >= history.len() {
            self.seen = history.len();
            return;
        }
        // Someone else changed the buffer: typing after it is a new step.
        self.run = None;
        for tx in &history[self.seen..] {
            for s in &mut self.selections {
                let after = !s.is_empty() && s.head > s.anchor;
                s.head = tx.map(s.head, s.is_empty() || after);
                s.anchor = tx.map(s.anchor, !after && !s.is_empty());
                s.goal = None;
            }
        }
        self.seen = history.len();
        self.normalize();
    }

    /// Sorts by position and merges overlapping (or touching, when empty) selections.
    fn normalize(&mut self) {
        self.selections.sort_by_key(|s| s.range().start);
        let mut out: Vec<Selection> = Vec::with_capacity(self.selections.len());
        for s in self.selections.drain(..) {
            if let Some(last) = out.last_mut() {
                let (a, b) = (last.range(), s.range());
                if b.start < a.end || (b.start == a.end && (a.is_empty() || b.is_empty())) {
                    let merged = a.start.min(b.start)..a.end.max(b.end);
                    // Keep the direction of the later selection.
                    *last = if s.head >= s.anchor {
                        Selection::new(merged.start, merged.end)
                    } else {
                        Selection::new(merged.end, merged.start)
                    };
                    continue;
                }
            }
            out.push(s);
        }
        self.selections = out;
    }

    /// Moves every caret; `extend` keeps the anchors (Shift).
    pub fn motion(&mut self, buffer: &Buffer, motion: Motion, extend: bool) {
        self.sync(buffer);
        self.run = None;
        for s in &mut self.selections {
            // Without Shift, Left/Right on a selection collapse it to its edge.
            if !extend && !s.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
                let r = s.range();
                let at = if motion == Motion::Left { r.start } else { r.end };
                *s = Selection::caret(at);
                continue;
            }
            let (head, goal) = target(buffer, s, motion, &self.folded);
            s.head = head;
            s.goal = goal;
            if !extend {
                s.anchor = head;
            }
        }
        self.normalize();
    }

    /// Replaces every selection with `text`; carets land after it.
    pub fn insert(&mut self, buffer: &mut Buffer, author: Author, text: &str) -> Result<TxId, EditError> {
        self.sync(buffer);
        // A newline, a replaced selection, or a word typed after a space
        // starts a new undo step.
        let caret = self.primary().head;
        let new_word = text.starts_with(|c: char| !c.is_whitespace())
            && buffer.char_before(caret).is_some_and(char::is_whitespace);
        let replaces = self.selections.iter().any(|s| !s.is_empty());
        let group = match self.run {
            Some((Run::Typing, g)) if !new_word && !replaces && !text.contains('\n') => g,
            _ => buffer.new_group(),
        };
        let changes: Vec<Change> = self.selections.iter().map(|s| Change::new(s.range(), text)).collect();
        let id = self.apply(buffer, author, changes, group, |start, inserted| start + inserted)?;
        self.run = (!text.contains('\n')).then_some((Run::Typing, group));
        Ok(id)
    }

    /// Tab without a selection spanning lines: at each caret (over its
    /// selection), spaces up to the next tab stop, every `width` columns
    /// from the line's start (a tab character counting to the next stop), so
    /// text lines up wherever Tab is pressed; `tabs`: a tab character instead.
    pub fn tab_to_stop(&mut self, buffer: &mut Buffer, author: Author, width: usize, tabs: bool) -> Result<TxId, EditError> {
        self.sync(buffer);
        let width = width.max(1);
        let group = buffer.new_group();
        let changes: Vec<Change> = self
            .selections
            .iter()
            .map(|s| {
                let at = s.range().start;
                let line_start = buffer.line_start(buffer.line_of(at));
                let column = display_column(&buffer.slice(line_start..at), width);
                let text = if tabs { "\t".to_string() } else { " ".repeat(width - column % width) };
                Change::new(s.range(), text)
            })
            .collect();
        let id = self.apply(buffer, author, changes, group, |start, inserted| start + inserted)?;
        self.run = None;
        Ok(id)
    }

    pub fn delete(&mut self, buffer: &mut Buffer, author: Author, what: Delete) -> Result<Option<TxId>, EditError> {
        self.sync(buffer);
        let changes: Vec<Change> = self
            .selections
            .iter()
            .map(|s| {
                if !s.is_empty() {
                    return Change::delete(s.range());
                }
                let at = s.head;
                let range = match what {
                    Delete::Back => buffer.prev_char(at)..at,
                    Delete::Forward => at..buffer.next_char(at),
                    Delete::WordBack => word_left(buffer, at)..at,
                    Delete::WordForward => at..word_right(buffer, at),
                    Delete::LineBack => {
                        let start = buffer.line_start(buffer.line_of(at));
                        // At the line's start, join with the line above.
                        if start == at { buffer.prev_char(at)..at } else { start..at }
                    }
                };
                Change::delete(range)
            })
            .filter(|c| !c.range.is_empty())
            .collect();
        if changes.is_empty() {
            return Ok(None);
        }
        // Overlapping deletes (carets one character apart) merge into one.
        let mut merged: Vec<Change> = Vec::new();
        for c in changes {
            match merged.last_mut() {
                Some(last) if c.range.start <= last.range.end => last.range.end = last.range.end.max(c.range.end),
                _ => merged.push(c),
            }
        }
        // Character deletes in a row are one undo step; word and line deletes are their own.
        let chars = matches!(what, Delete::Back | Delete::Forward) && self.selections.iter().all(|s| s.is_empty());
        let group = match self.run {
            Some((Run::Deleting, g)) if chars => g,
            _ => buffer.new_group(),
        };
        let id = self.apply(buffer, author, merged, group, |start, _| start)?;
        self.run = chars.then_some((Run::Deleting, group));
        Ok(Some(id))
    }

    /// Undoes `author`'s last step; the caret goes where it was made.
    pub fn undo(&mut self, buffer: &mut Buffer, author: &Author) -> Result<bool, EditError> {
        self.sync(buffer);
        let done = buffer.undo(author)?.is_some();
        self.after_history_move(buffer);
        Ok(done)
    }

    pub fn redo(&mut self, buffer: &mut Buffer, author: &Author) -> Result<bool, EditError> {
        self.sync(buffer);
        let done = buffer.redo(author)?.is_some();
        self.after_history_move(buffer);
        Ok(done)
    }

    /// After undo or redo: a caret at the end of the last restored change.
    fn after_history_move(&mut self, buffer: &Buffer) {
        let history = buffer.history();
        if let Some(c) = history[self.seen..].last().and_then(|t| t.changes().next()) {
            self.selections = vec![Selection::caret(c.range.start + c.text.len())];
        }
        self.seen = history.len();
        self.run = None;
    }

    /// Applies `changes` (one per selection, sorted) and puts each caret at
    /// `place(start of its change in the new text, inserted length)`.
    fn apply(
        &mut self,
        buffer: &mut Buffer,
        author: Author,
        changes: Vec<Change>,
        group: u64,
        place: impl Fn(usize, usize) -> usize,
    ) -> Result<TxId, EditError> {
        let mut shift: isize = 0;
        let carets: Vec<Selection> = changes
            .iter()
            .map(|c| {
                let start = (c.range.start as isize + shift) as usize;
                shift += c.text.len() as isize - c.range.len() as isize;
                Selection::caret(place(start, c.text.len()))
            })
            .collect();
        let id = buffer.edit_in_group(author, changes, group)?;
        self.selections = carets;
        self.seen = buffer.history().len();
        self.normalize();
        Ok(id)
    }

    /// Alt click: adds a caret at `at`, or removes the selection there when
    /// there are others. Returns the new caret's offset.
    pub fn toggle_caret(&mut self, buffer: &Buffer, at: usize) -> Option<usize> {
        self.sync(buffer);
        self.run = None;
        let at = at.min(buffer.len());
        let hit = self.selections.iter().position(|s| s.head == at || (s.range().start < at && at < s.range().end));
        match hit {
            Some(i) if self.selections.len() > 1 => {
                self.selections.remove(i);
                None
            }
            Some(_) => None,
            None => {
                self.selections.push(Selection::caret(at));
                self.normalize();
                Some(at)
            }
        }
    }

    /// Ctrl Alt Up / Down: a caret one line above the topmost caret (or below
    /// the bottommost), at its column. Returns the new caret's offset.
    pub fn add_caret_vertical(&mut self, buffer: &Buffer, down: bool) -> Option<usize> {
        self.sync(buffer);
        self.run = None;
        let edge = if down { *self.selections.last()? } else { self.selections[0] };
        let line = buffer.line_of(edge.head);
        if (down && line + 1 >= buffer.line_count()) || (!down && line == 0) {
            return None;
        }
        let (head, goal) = target(buffer, &edge, if down { Motion::Down } else { Motion::Up }, &self.folded);
        self.selections.push(Selection { anchor: head, head, goal });
        self.normalize();
        Some(head)
    }

    /// Ctrl D. On a caret, selects the word there. On a selection, also
    /// selects the next occurrence of its text, wrapping at the end. Returns
    /// the offset to bring into view.
    pub fn select_next_occurrence(&mut self, buffer: &Buffer) -> Option<usize> {
        self.sync(buffer);
        self.run = None;
        let last = self.primary();
        if last.is_empty() {
            let others: Vec<Selection> = self.selections[..self.selections.len() - 1].to_vec();
            self.select_word(buffer, last.head);
            let word = self.primary();
            self.selections.extend(others);
            self.normalize();
            return Some(word.head);
        }
        let text = buffer.text();
        let needle = buffer.slice(last.range());
        let after = last.range().end;
        let starts = text[after..].match_indices(&needle).map(|(i, _)| after + i).chain(text[..after].match_indices(&needle).map(|(i, _)| i));
        for start in starts {
            let r = start..start + needle.len();
            if !self.selections.iter().any(|s| s.range().start < r.end && r.start < s.range().end) {
                self.selections.push(Selection::new(r.start, r.end));
                self.normalize();
                return Some(r.end);
            }
        }
        None
    }

    /// Ctrl Shift L: every occurrence of the last selection's text (or of the
    /// word at the caret) becomes a selection.
    pub fn select_all_occurrences(&mut self, buffer: &Buffer) {
        if self.primary().is_empty() {
            self.select_next_occurrence(buffer);
        }
        let last = self.primary();
        if last.is_empty() {
            return;
        }
        let needle = buffer.slice(last.range());
        let all = buffer.text().match_indices(&needle).map(|(i, _)| Selection::new(i, i + needle.len())).collect();
        self.set_selections(buffer, all);
    }

    /// Replaces each selection with its own text (a paste of as many lines
    /// as there are carets). Falls back to `insert` of the joined text when
    /// the counts differ.
    pub fn insert_each(&mut self, buffer: &mut Buffer, author: Author, texts: &[&str]) -> Result<TxId, EditError> {
        self.sync(buffer);
        if texts.len() != self.selections.len() {
            return self.insert(buffer, author, &texts.join("\n"));
        }
        let changes: Vec<Change> = self.selections.iter().zip(texts).map(|(s, t)| Change::new(s.range(), *t)).collect();
        let group = buffer.new_group();
        let id = self.apply(buffer, author, changes, group, |start, inserted| start + inserted)?;
        self.run = None;
        Ok(id)
    }

    /// Whether a selection spans more than one line (Tab then indents).
    pub fn spans_lines(&self, buffer: &Buffer) -> bool {
        self.selections.iter().any(|s| buffer.line_of(s.range().start) != buffer.line_of(s.range().end))
    }

    /// Tab on a selection: `unit` before every selected line but blank ones.
    pub fn indent(&mut self, buffer: &mut Buffer, author: Author, unit: &str) -> Result<Option<TxId>, EditError> {
        self.edit_lines(buffer, author, |b, lines| {
            lines.iter().filter(|&&l| !line_text(b, l).trim().is_empty()).map(|&l| Change::insert(b.line_start(l), unit)).collect()
        })
    }

    /// Shift Tab: one level less on every selected line (a tab, or up to
    /// `width` spaces).
    pub fn outdent(&mut self, buffer: &mut Buffer, author: Author, width: usize) -> Result<Option<TxId>, EditError> {
        self.edit_lines(buffer, author, |b, lines| {
            lines
                .iter()
                .filter_map(|&l| {
                    let text = line_text(b, l);
                    let n = if text.starts_with('\t') { 1 } else { text.bytes().take(width).take_while(|c| *c == b' ').count() };
                    let start = b.line_start(l);
                    (n > 0).then(|| Change::delete(start..start + n))
                })
                .collect()
        })
    }

    /// Ctrl /: comments the selected lines out with `prefix` (at their least
    /// indentation), or back in when every non-blank one already is.
    pub fn toggle_comment(&mut self, buffer: &mut Buffer, author: Author, prefix: &str) -> Result<Option<TxId>, EditError> {
        self.edit_lines(buffer, author, |b, lines| {
            let code: Vec<(usize, String)> =
                lines.iter().map(|&l| (l, line_text(b, l))).filter(|(_, t)| !t.trim().is_empty()).collect();
            let lead = |t: &str| t.len() - t.trim_start().len();
            if code.iter().all(|(_, t)| t.trim_start().starts_with(prefix)) {
                return code
                    .iter()
                    .map(|(l, t)| {
                        let at = b.line_start(*l) + lead(t);
                        let space = t[lead(t) + prefix.len()..].starts_with(' ') as usize;
                        Change::delete(at..at + prefix.len() + space)
                    })
                    .collect();
            }
            let column = code.iter().map(|(_, t)| lead(t)).min().unwrap_or(0);
            code.iter().map(|(l, _)| Change::insert(b.line_start(*l) + column, format!("{prefix} "))).collect()
        })
    }

    /// One undo step of `changes(buffer, lines)` over the lines the
    /// selections cover (a selection ending at a line's start leaves that
    /// line out); the selections follow the text.
    fn edit_lines(
        &mut self,
        buffer: &mut Buffer,
        author: Author,
        changes: impl FnOnce(&Buffer, &[usize]) -> Vec<Change>,
    ) -> Result<Option<TxId>, EditError> {
        self.sync(buffer);
        self.run = None;
        let mut lines: Vec<usize> = Vec::new();
        for s in &self.selections {
            let r = s.range();
            let first = buffer.line_of(r.start);
            let mut last = buffer.line_of(r.end);
            if last > first && buffer.line_start(last) == r.end {
                last -= 1;
            }
            lines.extend(first..=last);
        }
        lines.dedup();
        let changes = changes(buffer, &lines);
        if changes.is_empty() {
            return Ok(None);
        }
        let group = buffer.new_group();
        let id = buffer.edit_in_group(author, changes, group)?;
        self.sync(buffer);
        self.run = None;
        Ok(Some(id))
    }

    /// The selected text of every selection, joined by newlines (for copy).
    pub fn selected_text(&self, buffer: &Buffer) -> String {
        self.selections.iter().filter(|s| !s.is_empty()).map(|s| buffer.slice(s.range())).collect::<Vec<_>>().join("\n")
    }
}

/// Line `line` without its line break.
fn line_text(b: &Buffer, line: usize) -> String {
    b.slice(b.line_start(line)..b.line_end(line))
}

/// Where `motion` takes the head of `s`, and the goal column to keep. A head
/// never lands on a `folded` line: it goes on past the fold.
fn target(b: &Buffer, s: &Selection, motion: Motion, folded: &[Range<usize>]) -> (usize, Option<usize>) {
    let at = s.head;
    let fold_at = |line: usize| folded.iter().find(|r| r.contains(&line));
    let vertical = |lines: isize| {
        let goal = s.goal.unwrap_or_else(|| b.column(at));
        // A fold counts as one line, its first.
        let mut line = b.line_of(at) as isize;
        for _ in 0..lines.unsigned_abs() {
            line += lines.signum();
            if let Some(r) = usize::try_from(line).ok().and_then(fold_at) {
                line = if lines > 0 { r.end as isize } else { r.start as isize - 1 };
            }
        }
        let last = b.line_count().saturating_sub(1) as isize;
        let head = if line < 0 {
            0
        } else if line > last {
            b.len()
        } else {
            b.offset_at(line as usize, goal)
        };
        (head, Some(goal))
    };
    let (head, goal) = match motion {
        Motion::Left => (b.prev_char(at), None),
        Motion::Right => (b.next_char(at), None),
        Motion::WordLeft => (word_left(b, at), None),
        Motion::WordRight => (word_right(b, at), None),
        Motion::Up => vertical(-1),
        Motion::Down => vertical(1),
        Motion::PageUp(n) => vertical(-(n as isize)),
        Motion::PageDown(n) => vertical(n as isize),
        Motion::LineStart => {
            // Home goes to the first non-blank, then to the column 0.
            let line = b.line_of(at);
            let start = b.line_start(line);
            let mut first = start;
            while first < b.line_end(line) && b.char_at(first).is_some_and(|c| c == ' ' || c == '\t') {
                first = b.next_char(first);
            }
            (if at == first { start } else { first }, None)
        }
        Motion::LineEnd => (b.line_end(b.line_of(at)), None),
        Motion::DocStart => (0, None),
        Motion::DocEnd => (b.len(), None),
    };
    // Sideways into a fold: on past it, or back to the line it hangs from.
    match fold_at(b.line_of(head)) {
        Some(r) if head > at && r.end < b.line_count() => (b.line_start(r.end), goal),
        Some(r) => (b.line_end(r.start - 1), goal),
        None => (head, goal),
    }
}

/// Start of the word before `at`: skips spaces, then one run of a class.
fn word_left(b: &Buffer, mut at: usize) -> usize {
    while b.char_before(at).is_some_and(|c| class(c) == Class::Space) {
        at = b.prev_char(at);
    }
    let Some(c) = b.char_before(at) else { return 0 };
    let k = class(c);
    if k == Class::Newline {
        return b.prev_char(at);
    }
    while b.char_before(at).is_some_and(|c| class(c) == k) {
        at = b.prev_char(at);
    }
    at
}

/// End of the word after `at`: skips spaces, then one run of a class.
fn word_right(b: &Buffer, mut at: usize) -> usize {
    while b.char_at(at).is_some_and(|c| class(c) == Class::Space) {
        at = b.next_char(at);
    }
    let Some(c) = b.char_at(at) else { return b.len() };
    let k = class(c);
    if k == Class::Newline {
        return b.next_char(at);
    }
    while b.char_at(at).is_some_and(|c| class(c) == k) {
        at = b.next_char(at);
    }
    at
}

/// The column `text` (the start of a line) ends at: a character counts
/// one, a tab to the next multiple of `width`.
fn display_column(text: &str, width: usize) -> usize {
    text.chars().fold(0, |col, c| if c == '\t' { (col / width + 1) * width } else { col + 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_goes_to_the_next_stop_from_each_caret() {
        let (mut b, mut st) = parse("ab|\nabcd|\n\tx|\n[sel]");
        st.tab_to_stop(&mut b, Author::User, 4, false).unwrap();
        // From column 2, 4, 5 (after a tab) and over a selection at 0.
        assert_eq!(show(&b, &st), "ab  |\nabcd    |\n\tx   |\n    |");
        let (mut b, mut st) = parse("  |x");
        st.tab_to_stop(&mut b, Author::User, 4, true).unwrap();
        assert_eq!(show(&b, &st), "  \t|x");
        assert_eq!(display_column("a\tb", 4), 5);
    }

    /// Text with `|` marking carets and `[`..`]` selections (anchor at `[`).
    fn parse(marked: &str) -> (Buffer, EditState) {
        let mut text = String::new();
        let mut sels = Vec::new();
        let mut open = None;
        for c in marked.chars() {
            match c {
                '|' => sels.push(Selection::caret(text.len())),
                '[' => open = Some(text.len()),
                ']' => sels.push(Selection::new(open.take().unwrap(), text.len())),
                c => text.push(c),
            }
        }
        let b = Buffer::new(&text);
        let mut st = EditState::new(&b);
        st.set_selections(&b, sels);
        (b, st)
    }

    fn show(b: &Buffer, st: &EditState) -> String {
        let text = b.text();
        let mut out = String::new();
        let mut marks: Vec<(usize, char)> = Vec::new();
        for s in st.selections() {
            if s.is_empty() {
                marks.push((s.head, '|'));
            } else {
                marks.push((s.anchor, '['));
                marks.push((s.head, ']'));
            }
        }
        marks.sort_by_key(|m| m.0);
        let mut i = 0;
        for (ix, c) in text.char_indices() {
            while i < marks.len() && marks[i].0 == ix {
                out.push(marks[i].1);
                i += 1;
            }
            out.push(c);
        }
        while i < marks.len() {
            out.push(marks[i].1);
            i += 1;
        }
        out
    }

    fn moved(marked: &str, m: Motion, extend: bool) -> String {
        let (b, mut st) = parse(marked);
        st.motion(&b, m, extend);
        show(&b, &st)
    }

    #[test]
    fn carets_are_added_and_removed() {
        let (b, mut st) = parse("ab|c\nxyz\nq");
        assert_eq!(st.add_caret_vertical(&b, true), Some(6));
        assert_eq!(show(&b, &st), "ab|c\nxy|z\nq");
        // The last line is shorter: the caret keeps its goal column.
        st.add_caret_vertical(&b, true);
        assert_eq!(show(&b, &st), "ab|c\nxy|z\nq|");
        assert_eq!(st.add_caret_vertical(&b, true), None, "no line below");
        assert_eq!(st.add_caret_vertical(&b, false), None, "no line above");
        st.toggle_caret(&b, 0);
        assert_eq!(show(&b, &st), "|ab|c\nxy|z\nq|");
        st.toggle_caret(&b, 6);
        assert_eq!(show(&b, &st), "|ab|c\nxyz\nq|");
        // Typing goes to every caret.
        let mut b = b;
        st.insert(&mut b, Author::User, "-").unwrap();
        assert_eq!(show(&b, &st), "-|ab-|c\nxyz\nq-|");
    }

    #[test]
    fn next_and_all_occurrences() {
        let (b, mut st) = parse("let a|b = ab + ab;");
        st.select_next_occurrence(&b);
        assert_eq!(show(&b, &st), "let [ab] = ab + ab;");
        st.select_next_occurrence(&b);
        assert_eq!(show(&b, &st), "let [ab] = [ab] + ab;");
        st.select_next_occurrence(&b);
        st.select_next_occurrence(&b);
        assert_eq!(show(&b, &st), "let [ab] = [ab] + [ab];", "wraps, then finds nothing new");

        // Wrapping from the last occurrence back to the first.
        let (b, mut st) = parse("ab ab [ab]");
        st.select_next_occurrence(&b);
        assert_eq!(show(&b, &st), "[ab] ab [ab]");

        let (b, mut st) = parse("x = y|y + yy");
        st.select_all_occurrences(&b);
        assert_eq!(show(&b, &st), "x = [yy] + [yy]");
    }

    #[test]
    fn paste_spreads_lines_over_carets() {
        let (mut b, mut st) = parse("|a\n|b\n|c");
        st.insert_each(&mut b, Author::User, &["1", "2", "3"]).unwrap();
        assert_eq!(show(&b, &st), "1|a\n2|b\n3|c");
        st.insert_each(&mut b, Author::User, &["x", "y"]).unwrap();
        assert_eq!(b.text(), "1x\nya\n2x\nyb\n3x\nyc");
    }

    #[test]
    fn carets_step_over_folds() {
        let folded = |text: &str| {
            let (b, mut st) = parse(text);
            st.set_folded(vec![1..3]);
            (b, st)
        };
        let (b, mut st) = folded("a|b {\nc\nd\n}\ne");
        st.motion(&b, Motion::Down, false);
        assert_eq!(show(&b, &st), "ab {\nc\nd\n}|\ne", "Down skips the folded lines");
        st.motion(&b, Motion::Up, false);
        assert_eq!(show(&b, &st), "a|b {\nc\nd\n}\ne", "Up comes back over them");
        let (b, mut st) = folded("ab {|\nc\nd\n}\ne");
        st.motion(&b, Motion::Right, false);
        assert_eq!(show(&b, &st), "ab {\nc\nd\n|}\ne", "Right goes on past the fold");
        st.motion(&b, Motion::Left, false);
        assert_eq!(show(&b, &st), "ab {|\nc\nd\n}\ne", "Left goes back to the fold's line");
        let (b, mut st) = parse("a|b\nc\nd");
        st.set_folded(vec![1..3]);
        st.motion(&b, Motion::DocEnd, false);
        assert_eq!(show(&b, &st), "ab|\nc\nd", "a fold to the end keeps the caret on its line");
    }

    #[test]
    fn char_and_line_motions() {
        assert_eq!(moved("ab|c", Motion::Left, false), "a|bc");
        assert_eq!(moved("|abc", Motion::Left, false), "|abc");
        assert_eq!(moved("aé|b", Motion::Left, false), "a|éb");
        assert_eq!(moved("a[bc]d", Motion::Left, false), "a|bcd", "Left collapses a selection to its start");
        assert_eq!(moved("    fo|o", Motion::LineStart, false), "    |foo");
        assert_eq!(moved("    |foo", Motion::LineStart, false), "|    foo");
        assert_eq!(moved("a|b\ncd", Motion::LineEnd, false), "ab|\ncd");
        assert_eq!(moved("a|b\r\ncd", Motion::LineEnd, false), "ab|\r\ncd");
    }

    #[test]
    fn vertical_motion_keeps_the_goal_column() {
        let (b, mut st) = parse("abcd|ef\nx\nabcdefgh");
        st.motion(&b, Motion::Down, false);
        assert_eq!(show(&b, &st), "abcdef\nx|\nabcdefgh");
        st.motion(&b, Motion::Down, false);
        assert_eq!(show(&b, &st), "abcdef\nx\nabcd|efgh", "back to column 4");
        st.motion(&b, Motion::Down, false);
        assert_eq!(show(&b, &st), "abcdef\nx\nabcdefgh|", "past the last line: the end");
        assert_eq!(moved("ab|c\nd", Motion::Up, false), "|abc\nd");
    }

    #[test]
    fn word_motion() {
        assert_eq!(moved("|foo_bar  baz", Motion::WordRight, false), "foo_bar|  baz");
        assert_eq!(moved("foo_bar|  baz", Motion::WordRight, false), "foo_bar  baz|");
        assert_eq!(moved("a.b(|c)", Motion::WordLeft, false), "a.b|(c)");
        assert_eq!(moved("foo  |bar", Motion::WordLeft, false), "|foo  bar");
        assert_eq!(moved("ab\n|cd", Motion::WordLeft, false), "ab|\ncd");
    }

    #[test]
    fn shift_extends() {
        assert_eq!(moved("a|bc", Motion::Right, true), "a[b]c");
        assert_eq!(moved("a[b]c", Motion::Right, true), "a[bc]");
        assert_eq!(moved("|ab\ncd", Motion::Down, true), "[ab\n]cd");
    }

    #[test]
    fn insert_replaces_selections_and_moves_carets() {
        let (mut b, mut st) = parse("a|b [cd] e|");
        st.insert(&mut b, Author::User, "XY").unwrap();
        assert_eq!(show(&b, &st), "aXY|b XY| eXY|");
    }

    #[test]
    fn deletes() {
        let del = |marked: &str, what: Delete| {
            let (mut b, mut st) = parse(marked);
            st.delete(&mut b, Author::User, what).unwrap();
            show(&b, &st)
        };
        assert_eq!(del("ab|c", Delete::Back), "a|c");
        assert_eq!(del("|abc", Delete::Back), "|abc");
        assert_eq!(del("aé|c", Delete::Back), "a|c");
        assert_eq!(del("a|bc", Delete::Forward), "a|c");
        assert_eq!(del("a[bc]d", Delete::Back), "a|d");
        assert_eq!(del("foo bar|", Delete::WordBack), "foo |");
        assert_eq!(del("  foo |bar", Delete::LineBack), "|bar");
        assert_eq!(del("ab\n|cd", Delete::LineBack), "ab|cd");
        assert_eq!(del("a|b|c", Delete::Back), "|c", "two carets, adjacent deletes merge");
    }

    #[test]
    fn selections_follow_changes_by_others() {
        let (mut b, mut st) = parse("hello |world");
        // An agent inserts before the caret.
        b.edit(Author::Agent("s1".into()), [Change::insert(0, ">> ")]).unwrap();
        st.sync(&b);
        assert_eq!(show(&b, &st), ">> hello |world");
        // And deletes the word under it.
        b.edit(Author::Agent("s1".into()), [Change::delete(9..14)]).unwrap();
        st.sync(&b);
        assert_eq!(show(&b, &st), ">> hello |");
    }

    fn typed(st: &mut EditState, b: &mut Buffer, text: &str) {
        for ch in text.chars() {
            st.insert(b, Author::User, &ch.to_string()).unwrap();
        }
    }

    #[test]
    fn typing_undoes_by_word() {
        let (mut b, mut st) = parse("|");
        typed(&mut st, &mut b, "hello world");
        assert_eq!(show(&b, &st), "hello world|");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(show(&b, &st), "hello |", "the second word goes first");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(show(&b, &st), "|");
        st.redo(&mut b, &Author::User).unwrap();
        st.redo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "hello world");
    }

    #[test]
    fn moving_the_caret_or_a_newline_ends_the_step() {
        let (mut b, mut st) = parse("|");
        typed(&mut st, &mut b, "ab");
        st.motion(&b, Motion::Left, false);
        typed(&mut st, &mut b, "X");
        assert_eq!(b.text(), "aXb");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(show(&b, &st), "a|b");
        typed(&mut st, &mut b, "1\n2");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "a1\nb", "the text after the newline is its own step");
    }

    #[test]
    fn backspaces_in_a_row_undo_together() {
        let (mut b, mut st) = parse("abcdef|");
        for _ in 0..3 {
            st.delete(&mut b, Author::User, Delete::Back).unwrap();
        }
        assert_eq!(show(&b, &st), "abc|");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "abcdef");
    }

    #[test]
    fn an_agent_edit_ends_the_typing_step() {
        let (mut b, mut st) = parse("|");
        typed(&mut st, &mut b, "ab");
        b.edit(Author::Agent("s1".into()), [Change::insert(0, "> ")]).unwrap();
        typed(&mut st, &mut b, "cd");
        assert_eq!(b.text(), "> abcd");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "> ab", "the agent's edit split the user's typing");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "> ", "and leaves the agent's edit alone");
    }

    #[test]
    fn double_and_triple_click_selections() {
        let (b, mut st) = parse("let foo_bar = 1;\nnext");
        st.select_word(&b, 6);
        assert_eq!(show(&b, &st), "let [foo_bar] = 1;\nnext");
        st.select_word(&b, 16);
        assert_eq!(show(&b, &st), "let foo_bar = 1[;]\nnext", "at a line's end: the character before");
        st.select_line(&b, 2);
        assert_eq!(show(&b, &st), "[let foo_bar = 1;\n]next");
    }

    #[test]
    fn overlapping_selections_merge() {
        let (b, mut st) = parse("a|b|c");
        st.motion(&b, Motion::Left, false);
        st.motion(&b, Motion::Left, false);
        assert_eq!(st.selections().len(), 1);
        assert_eq!(show(&b, &st), "|abc");
    }

    #[test]
    fn indent_outdent_and_comment_lines() {
        let (mut b, mut st) = parse("[a\n\n  b\n]c");
        st.indent(&mut b, Author::User, "    ").unwrap();
        assert_eq!(b.text(), "    a\n\n      b\nc");
        st.outdent(&mut b, Author::User, 4).unwrap();
        st.outdent(&mut b, Author::User, 4).unwrap();
        assert_eq!(b.text(), "a\n\nb\nc");
        st.undo(&mut b, &Author::User).unwrap();
        assert_eq!(b.text(), "a\n\n  b\nc");

        let (mut b, mut st) = parse("  a|\n    b\n");
        st.toggle_comment(&mut b, Author::User, "//").unwrap();
        assert_eq!(show(&b, &st), "  // a|\n    b\n");
        let (mut b, mut st) = parse("  [a\n    b]\n");
        st.toggle_comment(&mut b, Author::User, "//").unwrap();
        assert_eq!(b.text(), "  // a\n  //   b\n");
        st.toggle_comment(&mut b, Author::User, "//").unwrap();
        assert_eq!(b.text(), "  a\n    b\n");
    }
}
