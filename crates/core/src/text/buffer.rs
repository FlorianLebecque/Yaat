//! A text buffer whose every change is a transaction with an author, so the
//! user and each agent session can be undone apart from one another, and
//! agent changes can be reviewed against a baseline (see `review`).
//!
//! Offsets are UTF-8 byte offsets into the text and must fall on char
//! boundaries. Decisions: Stele `project/yaat/architecture/agent-edits-are-reviewed-proposals`.

use std::{collections::BTreeMap, fmt, ops::Range};

use ropey::Rope;

use crate::text::review::Review;

/// Who made a change.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Author {
    User,
    /// An agent session, by session id.
    Agent(String),
}

/// One change: replace `range` of the current text with `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub range: Range<usize>,
    pub text: String,
}

impl Change {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self::new(at..at, text)
    }

    pub fn delete(range: Range<usize>) -> Self {
        Self::new(range, "")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TxId(u64);

/// What a transaction did, relative to the text just before it.
#[derive(Debug, Clone)]
struct Applied {
    /// Range in the text before the transaction.
    range: Range<usize>,
    deleted: String,
    inserted: String,
}

#[derive(Debug, Clone)]
pub struct Transaction {
    pub id: TxId,
    pub author: Author,
    /// Set when this transaction undoes (or, for an undo, redoes) another.
    pub reverts: Option<TxId>,
    /// Set once this transaction has been undone.
    pub reverted_by: Option<TxId>,
    /// Transactions sharing a group undo and redo together (a typed word).
    pub group: u64,
    /// Sorted, non-overlapping, against the text before the transaction.
    changes: Vec<Applied>,
}

impl Transaction {
    /// Maps an offset in the text before this transaction to the text after it.
    /// An offset inside a replaced range moves to its end (`after`) or start.
    pub fn map(&self, offset: usize, after: bool) -> usize {
        let mut shift: isize = 0;
        for c in &self.changes {
            if offset < c.range.start || (offset == c.range.start && !after && c.range.is_empty()) {
                break;
            }
            if offset < c.range.end || (offset == c.range.end && c.range.is_empty()) {
                let base = (c.range.start as isize + shift) as usize;
                return if after { base + c.inserted.len() } else { base };
            }
            shift += c.inserted.len() as isize - c.deleted.len() as isize;
        }
        (offset as isize + shift) as usize
    }

    /// Where the inserted text sits in the text after this transaction.
    pub fn inserted(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut shift: isize = 0;
        self.changes.iter().filter_map(move |c| {
            let start = (c.range.start as isize + shift) as usize;
            shift += c.inserted.len() as isize - c.deleted.len() as isize;
            (!c.inserted.is_empty()).then(|| start..start + c.inserted.len())
        })
    }

    /// The text each change removed, with where its place is in the text
    /// after this transaction.
    pub fn deleted(&self) -> impl Iterator<Item = (usize, &str)> + '_ {
        let mut shift: isize = 0;
        self.changes.iter().filter_map(move |c| {
            let at = (c.range.start as isize + shift) as usize + c.inserted.len();
            shift += c.inserted.len() as isize - c.deleted.len() as isize;
            (!c.deleted.is_empty()).then_some((at, c.deleted.as_str()))
        })
    }

    /// The changes as a list against the text before this transaction.
    pub fn changes(&self) -> impl Iterator<Item = Change> + '_ {
        self.changes.iter().map(|c| Change::new(c.range.clone(), c.inserted.clone()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    OutOfBounds { range: Range<usize>, len: usize },
    NotCharBoundary(usize),
    Overlapping,
    /// A later change by someone else touches the text this undo would restore.
    Conflict,
    /// The hunk was computed for an older version of the buffer.
    StaleHunk,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { range, len } => write!(f, "range {range:?} is outside the text (length {len})"),
            Self::NotCharBoundary(o) => write!(f, "offset {o} is not on a character boundary"),
            Self::Overlapping => write!(f, "changes overlap"),
            Self::Conflict => write!(f, "a later change by someone else touches this text"),
            Self::StaleHunk => write!(f, "the buffer changed since the hunk was computed"),
        }
    }
}

impl std::error::Error for EditError {}

pub struct Buffer {
    rope: Rope,
    history: Vec<Transaction>,
    next_id: u64,
    next_group: u64,
    version: u64,
    /// Length and hash of the text last saved (or loaded).
    saved: (usize, u64),
    /// The text differs from the saved text.
    dirty: bool,
    /// Open reviews, one per agent session that changed this buffer.
    reviews: BTreeMap<String, Review>,
    /// While set, changes are not folded into this session's baseline (reverts).
    pub(crate) suppress_fold: Option<String>,
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        let rope = Rope::from_str(text);
        Self {
            saved: (text.len(), hash_text(&rope)),
            rope,
            history: Vec::new(),
            next_id: 1,
            next_group: 1,
            version: 0,
            dirty: false,
            reviews: BTreeMap::new(),
            suppress_fold: None,
        }
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn len(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        self.rope.byte_slice(range).to_string()
    }

    /// The line holding `offset` (0-based). An offset right after a newline
    /// is on the next line.
    pub fn line_of(&self, offset: usize) -> usize {
        self.rope.byte_to_line(offset.min(self.len()))
    }

    /// Byte offset where `line` starts; the text length past the last line.
    pub fn line_start(&self, line: usize) -> usize {
        if line >= self.rope.len_lines() { self.len() } else { self.rope.line_to_byte(line) }
    }

    /// Byte offset where `line` ends, before its line break.
    pub fn line_end(&self, line: usize) -> usize {
        let start = self.line_start(line);
        let slice = self.rope.line(line.min(self.rope.len_lines() - 1));
        // Drop a trailing "\n" or "\r\n".
        let total = slice.len_chars();
        let mut n = total;
        while n > 0 && total - n < 2 && matches!(slice.char(n - 1), '\n' | '\r') {
            n -= 1;
        }
        start + slice.char_to_byte(n)
    }

    /// The character starting at `offset`, if any.
    pub fn char_at(&self, offset: usize) -> Option<char> {
        (offset < self.len()).then(|| self.rope.char(self.rope.byte_to_char(offset)))
    }

    /// The character ending at `offset`, if any.
    pub fn char_before(&self, offset: usize) -> Option<char> {
        let ci = self.rope.byte_to_char(offset.min(self.len()));
        (ci > 0).then(|| self.rope.char(ci - 1))
    }

    /// The offset one character after `offset` (clamped to the end).
    pub fn next_char(&self, offset: usize) -> usize {
        self.char_at(offset).map_or(self.len(), |c| offset + c.len_utf8())
    }

    /// The offset one character before `offset` (clamped to 0).
    pub fn prev_char(&self, offset: usize) -> usize {
        self.char_before(offset).map_or(0, |c| offset - c.len_utf8())
    }

    /// Characters from the start of the line to `offset`.
    pub fn column(&self, offset: usize) -> usize {
        let line = self.line_of(offset);
        self.rope.byte_to_char(offset.min(self.len())) - self.rope.byte_to_char(self.line_start(line))
    }

    /// The offset `column` characters into `line`, clamped to the line's end.
    pub fn offset_at(&self, line: usize, column: usize) -> usize {
        let start_char = self.rope.byte_to_char(self.line_start(line));
        let end_char = self.rope.byte_to_char(self.line_end(line));
        self.rope.char_to_byte((start_char + column).min(end_char))
    }

    /// Bumped by every change.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Call after writing `text()` to disk.
    pub fn mark_saved(&mut self) {
        self.saved = (self.len(), hash_text(&self.rope));
        self.dirty = false;
    }

    pub fn history(&self) -> &[Transaction] {
        &self.history
    }

    pub(crate) fn reviews_mut(&mut self) -> &mut BTreeMap<String, Review> {
        &mut self.reviews
    }

    pub(crate) fn reviews_ref(&self) -> &BTreeMap<String, Review> {
        &self.reviews
    }

    fn check(&self, changes: &[Change]) -> Result<(), EditError> {
        let len = self.len();
        let mut prev_end = 0;
        for (i, c) in changes.iter().enumerate() {
            if c.range.start > c.range.end || c.range.end > len {
                return Err(EditError::OutOfBounds { range: c.range.clone(), len });
            }
            if i > 0 && c.range.start < prev_end {
                return Err(EditError::Overlapping);
            }
            for o in [c.range.start, c.range.end] {
                if self.rope.char_to_byte(self.rope.byte_to_char(o)) != o {
                    return Err(EditError::NotCharBoundary(o));
                }
            }
            prev_end = c.range.end;
        }
        Ok(())
    }

    /// Applies `changes` as one transaction. Ranges are against the current
    /// text and must not overlap; they are applied together.
    pub fn edit(&mut self, author: Author, changes: impl IntoIterator<Item = Change>) -> Result<TxId, EditError> {
        let mut changes: Vec<Change> = changes.into_iter().filter(|c| !(c.range.is_empty() && c.text.is_empty())).collect();
        changes.sort_by_key(|c| (c.range.start, c.range.end));
        self.check(&changes)?;
        let group = self.new_group();
        Ok(self.apply(author, None, changes, group))
    }

    /// A fresh undo group, for `edit_in_group`.
    pub fn new_group(&mut self) -> u64 {
        self.next_group += 1;
        self.next_group
    }

    /// Like `edit`, but in an existing undo group: undo reverts the whole
    /// group at once (consecutive typing).
    pub fn edit_in_group(&mut self, author: Author, changes: impl IntoIterator<Item = Change>, group: u64) -> Result<TxId, EditError> {
        let mut changes: Vec<Change> = changes.into_iter().filter(|c| !(c.range.is_empty() && c.text.is_empty())).collect();
        changes.sort_by_key(|c| (c.range.start, c.range.end));
        self.check(&changes)?;
        Ok(self.apply(author, None, changes, group))
    }

    fn apply(&mut self, author: Author, reverts: Option<TxId>, changes: Vec<Change>, group: u64) -> TxId {
        let before = self.text();
        // Apply back to front so earlier offsets stay valid.
        let mut applied: Vec<Applied> = Vec::with_capacity(changes.len());
        for c in changes.iter().rev() {
            let start = self.rope.byte_to_char(c.range.start);
            let end = self.rope.byte_to_char(c.range.end);
            let deleted = self.rope.slice(start..end).to_string();
            self.rope.remove(start..end);
            self.rope.insert(start, &c.text);
            applied.push(Applied { range: c.range.clone(), deleted, inserted: c.text.clone() });
        }
        applied.reverse();
        let id = TxId(self.next_id);
        self.next_id += 1;
        self.version += 1;
        // Typing changes the length, so the hash runs only when it could match.
        self.dirty = self.len() != self.saved.0 || hash_text(&self.rope) != self.saved.1;
        let tx = Transaction { id, author: author.clone(), reverts, reverted_by: None, group, changes: applied };
        crate::text::review::on_transaction(self, &before, &tx);
        self.history.push(tx);
        id
    }

    /// Applies a whole-text change made outside the buffer (an agent writing
    /// the file): `before` is the file as the writer saw it, `after` what it
    /// wrote. When the buffer holds unsaved changes, the writer's changes are
    /// rebased onto them; overlapping changes fail with `Conflict`.
    pub fn apply_external(&mut self, author: Author, before: &str, after: &str) -> Result<TxId, EditError> {
        let mut changes = diff_changes(before, after);
        let current = self.text();
        if current != before {
            // Map each change from `before` coordinates onto the buffer.
            let local = diff_changes(before, &current);
            for c in &mut changes {
                c.range = rebase(&c.range, &local)?;
            }
        }
        let was_clean = !self.is_dirty();
        let id = self.edit(author, changes)?;
        if was_clean && self.text() == after {
            // The disk already holds this content.
            self.mark_saved();
        }
        Ok(id)
    }

    /// Undoes `author`'s latest change (its whole group) that is not undone
    /// yet. Fails with `Conflict` when someone else has since changed the
    /// same text.
    pub fn undo(&mut self, author: &Author) -> Result<Option<TxId>, EditError> {
        // An original change, or a redo (which re-applies one), not undone since.
        let Some(ix) = self
            .history
            .iter()
            .rposition(|t| &t.author == author && t.reverted_by.is_none() && !self.is_undo(t))
        else {
            return Ok(None);
        };
        let group = self.history[ix].group;
        let members: Vec<usize> = (0..=ix)
            .rev()
            .filter(|&j| {
                let t = &self.history[j];
                &t.author == author && t.group == group && t.reverted_by.is_none() && !self.is_undo(t)
            })
            .collect();
        self.revert_group(members).map(Some)
    }

    /// Reverts transactions `ixs` (latest first) as one new group.
    fn revert_group(&mut self, ixs: Vec<usize>) -> Result<TxId, EditError> {
        let group = self.new_group();
        let mut last = None;
        for ix in ixs {
            last = Some(self.revert(ix, group)?);
        }
        Ok(last.expect("at least one"))
    }

    /// Redoes `author`'s latest undo, if they made no new change since.
    pub fn redo(&mut self, author: &Author) -> Result<Option<TxId>, EditError> {
        let mut found = None;
        for (ix, t) in self.history.iter().enumerate().rev() {
            if &t.author != author {
                continue;
            }
            match t.reverts {
                // A new change since the undo ends the redo chain.
                None => break,
                Some(_) if t.reverted_by.is_none() && self.is_undo(t) => {
                    found = Some(ix);
                    break;
                }
                Some(_) => {}
            }
        }
        let Some(ix) = found else { return Ok(None) };
        let group = self.history[ix].group;
        let members: Vec<usize> = (0..=ix)
            .rev()
            .filter(|&j| {
                let t = &self.history[j];
                &t.author == author && t.group == group && t.reverted_by.is_none() && t.reverts.is_some() && self.is_undo(t)
            })
            .collect();
        self.revert_group(members).map(Some)
    }

    /// An undo, as opposed to an original change or a redo (which reverts an undo).
    fn is_undo(&self, t: &Transaction) -> bool {
        let mut depth = 0;
        let mut cur = t.reverts;
        while let Some(id) = cur {
            depth += 1;
            cur = self.history.iter().find(|x| x.id == id).and_then(|x| x.reverts);
        }
        depth % 2 == 1
    }

    /// Applies the inverse of transaction `ix`, mapped through everything after it.
    fn revert(&mut self, ix: usize, group: u64) -> Result<TxId, EditError> {
        let tx = &self.history[ix];
        // Inverse changes, against the text right after `tx`.
        let mut shift: isize = 0;
        let mut inverse: Vec<Change> = tx
            .changes
            .iter()
            .map(|c| {
                let start = (c.range.start as isize + shift) as usize;
                shift += c.inserted.len() as isize - c.deleted.len() as isize;
                Change::new(start..start + c.inserted.len(), c.deleted.clone())
            })
            .collect();
        // A change directly followed by its own revert is the identity: drop
        // such pairs (nested ones too) so overlapping undone work never conflicts.
        let mut effective: Vec<&Transaction> = Vec::new();
        for later in &self.history[ix + 1..] {
            match (later.reverts, effective.last()) {
                (Some(r), Some(top)) if top.id == r => {
                    effective.pop();
                }
                _ => effective.push(later),
            }
        }
        for later in effective {
            for c in &mut inverse {
                c.range = map_range(&c.range, later)?;
            }
        }
        let author = tx.author.clone();
        let target = tx.id;
        let id = self.apply(author, Some(target), inverse, group);
        self.history[ix].reverted_by = Some(id);
        Ok(id)
    }
}

/// Maps a range through a later transaction; fails if that transaction
/// changed text inside it. Text inserted right at the edges stays outside.
fn map_range(r: &Range<usize>, t: &Transaction) -> Result<Range<usize>, EditError> {
    for c in &t.changes {
        if !(c.range.end <= r.start || c.range.start >= r.end) {
            return Err(EditError::Conflict);
        }
    }
    Ok(if r.is_empty() {
        let p = t.map(r.start, false);
        p..p
    } else {
        t.map(r.start, true)..t.map(r.end, false)
    })
}

/// Line-level diff of two texts as changes against `old`.
pub fn diff_changes(old: &str, new: &str) -> Vec<Change> {
    use similar::{DiffOp, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let old_starts = line_starts(old);
    let new_starts = line_starts(new);
    let mut out = Vec::new();
    for op in diff.ops() {
        let (o, n) = match *op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete { old_index, old_len, new_index } => (old_index..old_index + old_len, new_index..new_index),
            DiffOp::Insert { old_index, new_index, new_len } => (old_index..old_index, new_index..new_index + new_len),
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                (old_index..old_index + old_len, new_index..new_index + new_len)
            }
        };
        let range = old_starts[o.start]..old_starts[o.end];
        out.push(Change::new(range, &new[new_starts[n.start]..new_starts[n.end]]));
    }
    out
}

/// Byte offset of each line start, plus the text length at the end.
pub(crate) fn line_starts(s: &str) -> Vec<usize> {
    let mut v = vec![0];
    v.extend(s.match_indices('\n').map(|(i, _)| i + 1));
    if *v.last().unwrap() != s.len() {
        v.push(s.len());
    }
    v
}

/// Maps a range in `before` onto a text that differs from `before` by
/// `local` changes (sorted, against `before`). Fails if a local change
/// touches the range.
fn rebase(r: &Range<usize>, local: &[Change]) -> Result<Range<usize>, EditError> {
    let mut shift: isize = 0;
    for c in local {
        if c.range.end <= r.start {
            shift += c.text.len() as isize - c.range.len() as isize;
        } else if c.range.start >= r.end {
            break;
        } else {
            return Err(EditError::Conflict);
        }
    }
    Ok((r.start as isize + shift) as usize..(r.end as isize + shift) as usize)
}

fn hash_text(rope: &Rope) -> u64 {
    use std::hash::Hasher;
    // Raw bytes stream the same however the rope splits its chunks.
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for chunk in rope.chunks() {
        h.write(chunk.as_bytes());
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(s: &str) -> Author {
        Author::Agent(s.into())
    }

    #[test]
    fn edits_apply_together_and_track_dirty() {
        let mut b = Buffer::new("hello world");
        assert!(!b.is_dirty());
        b.edit(Author::User, [Change::new(6..11, "there"), Change::insert(0, ">> ")]).unwrap();
        assert_eq!(b.text(), ">> hello there");
        assert!(b.is_dirty());
        b.mark_saved();
        assert!(!b.is_dirty());
        // Back to the saved text by hand: clean again.
        b.edit(Author::User, [Change::insert(0, "!")]).unwrap();
        assert!(b.is_dirty());
        b.edit(Author::User, [Change::delete(0..1)]).unwrap();
        assert!(!b.is_dirty(), "the text matches what was saved");
        // Many chunks, split differently after edits: still the same text.
        let long: String = (0..2000).map(|i| format!("line {i}\n")).collect();
        let mut big = Buffer::new(&long);
        big.edit(Author::User, [Change::insert(7000, &"x".repeat(5000))]).unwrap();
        big.edit(Author::User, [Change::delete(7000..12000)]).unwrap();
        assert!(!big.is_dirty());
        b.edit(Author::User, [Change::insert(0, "!")]).unwrap();
        b.mark_saved();
        assert!(!b.is_dirty());
        assert_eq!(b.edit(Author::User, [Change::new(0..4, "x"), Change::new(2..5, "y")]), Err(EditError::Overlapping));
        assert!(matches!(b.edit(Author::User, [Change::delete(0..99)]), Err(EditError::OutOfBounds { .. })));
    }

    #[test]
    fn offsets_must_be_char_boundaries() {
        let mut b = Buffer::new("héllo");
        assert_eq!(b.edit(Author::User, [Change::insert(2, "x")]), Err(EditError::NotCharBoundary(2)));
        b.edit(Author::User, [Change::new(1..3, "e")]).unwrap();
        assert_eq!(b.text(), "hello");
    }

    #[test]
    fn undo_is_per_author_and_maps_through_later_changes() {
        let mut b = Buffer::new("one two three\n");
        b.edit(agent("s1"), [Change::new(4..7, "TWO")]).unwrap();
        // The user edits elsewhere afterwards, shifting offsets.
        b.edit(Author::User, [Change::insert(0, "zero ")]).unwrap();
        assert_eq!(b.text(), "zero one TWO three\n");
        b.undo(&agent("s1")).unwrap();
        assert_eq!(b.text(), "zero one two three\n", "the agent's change is gone, the user's stays");
        b.undo(&Author::User).unwrap();
        assert_eq!(b.text(), "one two three\n");
        assert_eq!(b.undo(&Author::User), Ok(None));
    }

    #[test]
    fn undo_refuses_to_clobber_someone_elses_later_change() {
        let mut b = Buffer::new("abc");
        b.edit(agent("s1"), [Change::new(1..2, "B")]).unwrap();
        b.edit(Author::User, [Change::new(1..2, "x")]).unwrap();
        assert_eq!(b.undo(&agent("s1")), Err(EditError::Conflict));
        assert_eq!(b.text(), "axc");
    }

    #[test]
    fn redo_restores_and_new_changes_end_the_chain() {
        let mut b = Buffer::new("a");
        b.edit(Author::User, [Change::insert(1, "b")]).unwrap();
        b.edit(Author::User, [Change::insert(2, "c")]).unwrap();
        b.undo(&Author::User).unwrap();
        b.undo(&Author::User).unwrap();
        assert_eq!(b.text(), "a");
        b.redo(&Author::User).unwrap();
        assert_eq!(b.text(), "ab");
        b.edit(Author::User, [Change::insert(0, "_")]).unwrap();
        assert_eq!(b.redo(&Author::User), Ok(None));
        assert_eq!(b.text(), "_ab");
    }

    #[test]
    fn undo_after_redo_takes_the_redone_change_first() {
        let mut b = Buffer::new("");
        b.edit(Author::User, [Change::insert(0, "a")]).unwrap();
        b.edit(Author::User, [Change::insert(1, "b")]).unwrap();
        b.undo(&Author::User).unwrap();
        b.redo(&Author::User).unwrap();
        assert_eq!(b.text(), "ab");
        b.undo(&Author::User).unwrap();
        assert_eq!(b.text(), "a", "the redone \"b\" is undone first");
        b.undo(&Author::User).unwrap();
        assert_eq!(b.text(), "");
    }

    #[test]
    fn external_write_rebases_onto_unsaved_user_changes() {
        let disk = "a\nb\nc\nd\n";
        let mut b = Buffer::new(disk);
        b.edit(Author::User, [Change::new(0..1, "A")]).unwrap(); // unsaved
        b.apply_external(agent("s1"), disk, "a\nb\nc\nD\n").unwrap();
        assert_eq!(b.text(), "A\nb\nc\nD\n");
        assert!(b.is_dirty());
        // A write on the same line as the user's unsaved change conflicts.
        assert_eq!(b.apply_external(agent("s1"), disk, "a!\nb\nc\nd\n"), Err(EditError::Conflict));
    }

    #[test]
    fn map_follows_insertions_and_deletions() {
        let mut b = Buffer::new("0123456789");
        b.edit(Author::User, [Change::insert(2, "ab"), Change::delete(5..7)]).unwrap();
        let t = &b.history()[0];
        assert_eq!(t.map(1, false), 1);
        assert_eq!(t.map(2, false), 2);
        assert_eq!(t.map(2, true), 4);
        assert_eq!(t.map(4, false), 6);
        assert_eq!(t.map(6, false), 7, "inside a deletion moves to its start");
        assert_eq!(t.map(9, false), 9);
    }
}
