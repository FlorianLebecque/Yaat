//! Review of agent changes against a baseline (Stele:
//! `project/yaat/architecture/agent-edits-are-reviewed-proposals`).
//!
//! When an agent session first changes a buffer, the text just before is
//! kept as that session's baseline. The diff between baseline and current
//! text, in line hunks, is what the session did. Changes by anyone else (the
//! user, other sessions) are folded into the baseline when they fall outside
//! the session's hunks, so the diff keeps showing only that session's work.
//! Keeping a hunk folds it into the baseline; reverting a hunk writes the
//! baseline text back as a user change. A review closes when its baseline
//! equals the text.

use std::ops::Range;

use similar::{DiffOp, TextDiff};

use crate::text::buffer::{Author, Buffer, Change, EditError, Transaction, TxId, line_starts};

#[derive(Debug, Clone)]
pub(crate) struct Review {
    pub baseline: String,
    /// Bumped when the baseline changes without a buffer change (keep).
    pub generation: u64,
}

/// One block of lines the session changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hunk {
    pub session: String,
    /// Byte range in the baseline.
    pub base: Range<usize>,
    /// Byte range in the current text.
    pub current: Range<usize>,
    pub base_lines: Range<usize>,
    pub current_lines: Range<usize>,
    version: u64,
    generation: u64,
}

/// Non-equal regions of `old` → `new`, as (old bytes, new bytes, old lines, new lines).
pub(crate) type Region = (Range<usize>, Range<usize>, Range<usize>, Range<usize>);

pub(crate) fn regions(old: &str, new: &str, equal: bool) -> Vec<Region> {
    let os = line_starts(old);
    let ns = line_starts(new);
    TextDiff::from_lines(old, new)
        .ops()
        .iter()
        .filter(|op| matches!(op, DiffOp::Equal { .. }) == equal)
        .map(|op| {
            let (o, n) = (op.old_range(), op.new_range());
            (os[o.start]..os[o.end], ns[n.start]..ns[n.end], o, n)
        })
        .collect()
}

/// Called by `Buffer` after each transaction is applied to the text.
/// `before` is the text before it.
pub(crate) fn on_transaction(buffer: &mut Buffer, before: &str, tx: &Transaction) {
    let suppress = buffer.suppress_fold.clone();
    let reviews = buffer.reviews_mut();
    if let Author::Agent(session) = &tx.author {
        reviews.entry(session.clone()).or_insert_with(|| Review { baseline: before.to_string(), generation: 0 });
    }
    for (session, review) in reviews.iter_mut() {
        let own = matches!(&tx.author, Author::Agent(s) if s == session);
        if own || suppress.as_deref() == Some(session) {
            continue;
        }
        fold(review, before, tx);
    }
    let after = buffer.text();
    buffer.reviews_mut().retain(|_, r| r.baseline != after);
}

/// Applies the parts of `tx` that fall in text unchanged by the session to
/// its baseline.
fn fold(review: &mut Review, before: &str, tx: &Transaction) {
    let equal = regions(&review.baseline, before, true);
    let mut folded: Vec<Change> = tx
        .changes()
        .filter_map(|c| {
            let (base, cur, _, _) = equal.iter().find(|(_, n, _, _)| c.range.start >= n.start && c.range.end <= n.end)?;
            let start = base.start + (c.range.start - cur.start);
            Some(Change::new(start..start + c.range.len(), c.text))
        })
        .collect();
    folded.sort_by_key(|c| std::cmp::Reverse(c.range.start));
    for c in folded {
        review.baseline.replace_range(c.range, &c.text);
    }
}

impl Buffer {
    /// Agent sessions with changes waiting for review in this buffer.
    pub fn sessions_in_review(&self) -> impl Iterator<Item = &str> {
        self.reviews_ref().keys().map(String::as_str)
    }

    pub fn baseline(&self, session: &str) -> Option<&str> {
        self.reviews_ref().get(session).map(|r| r.baseline.as_str())
    }

    /// What `session` changed, in line hunks against its baseline.
    pub fn hunks(&self, session: &str) -> Vec<Hunk> {
        let Some(r) = self.reviews_ref().get(session) else { return Vec::new() };
        regions(&r.baseline, &self.text(), false)
            .into_iter()
            .map(|(base, current, base_lines, current_lines)| Hunk {
                session: session.to_string(),
                base,
                current,
                base_lines,
                current_lines,
                version: self.version(),
                generation: r.generation,
            })
            .collect()
    }

    fn check_hunk(&self, h: &Hunk) -> Result<(), EditError> {
        match self.reviews_ref().get(&h.session) {
            Some(r) if h.version == self.version() && h.generation == r.generation => Ok(()),
            _ => Err(EditError::StaleHunk),
        }
    }

    /// Accepts a hunk: it stops being shown as the session's change.
    pub fn keep_hunk(&mut self, h: &Hunk) -> Result<(), EditError> {
        self.check_hunk(h)?;
        let current = self.slice(h.current.clone());
        let text = self.text();
        let reviews = self.reviews_mut();
        let r = reviews.get_mut(&h.session).expect("checked");
        r.baseline.replace_range(h.base.clone(), &current);
        r.generation += 1;
        reviews.retain(|_, r| r.baseline != text);
        Ok(())
    }

    /// Rejects a hunk: writes the baseline text back, as a user change.
    /// The caller saves the buffer to put it on disk.
    pub fn revert_hunk(&mut self, h: &Hunk) -> Result<TxId, EditError> {
        self.check_hunk(h)?;
        let old = self.baseline(&h.session).expect("checked")[h.base.clone()].to_string();
        self.edit_unfolded(&h.session, vec![Change::new(h.current.clone(), old)])
    }

    /// Accepts everything `session` changed.
    pub fn keep_all(&mut self, session: &str) {
        self.reviews_mut().remove(session);
    }

    /// Rejects everything `session` changed, as one user change.
    pub fn revert_all(&mut self, session: &str) -> Result<Option<TxId>, EditError> {
        let Some(base) = self.baseline(session).map(str::to_string) else { return Ok(None) };
        let changes: Vec<Change> = self
            .hunks(session)
            .into_iter()
            .map(|h| Change::new(h.current, &base[h.base]))
            .collect();
        self.edit_unfolded(session, changes).map(Some)
    }

    /// A user edit that writes baseline text back: it must not be folded
    /// into that session's baseline, or the hunk would never close.
    fn edit_unfolded(&mut self, session: &str, changes: Vec<Change>) -> Result<TxId, EditError> {
        self.suppress_fold = Some(session.to_string());
        let result = self.edit(Author::User, changes);
        self.suppress_fold = None;
        result
    }
}

#[cfg(test)]
mod tests;
