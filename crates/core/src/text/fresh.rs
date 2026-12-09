//! Text inserted or deleted a moment ago, so a view can fade it in or out.
//! Both follow later edits and expire after a lifetime. Times are passed in,
//! so it is tested without a clock.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use crate::text::buffer::Buffer;

/// More inserted text than this at once (a file loaded, a big paste) shows
/// at once: fading a screenful reads as a flicker, not as typing.
const MAX_SPAN: usize = 4096;
/// Deleting more lines than this at once just goes: the rest would slide a long way.
const MAX_GHOST_LINES: usize = 40;

/// Text just deleted: where it was (an offset in the current text) and what it was.
#[derive(Debug, Clone, PartialEq)]
pub struct Ghost {
    pub at: usize,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Fresh {
    /// Transactions already looked at.
    seen: usize,
    /// Inserted byte ranges in the current text, with when they appeared.
    spans: Vec<(Range<usize>, Instant)>,
    /// Deleted text, newest last.
    ghosts: Vec<(Ghost, Instant)>,
}

impl Fresh {
    /// Starts after the buffer's current history: existing text is not fresh.
    pub fn new(buffer: &Buffer) -> Self {
        Self { seen: buffer.history().len(), spans: Vec::new(), ghosts: Vec::new() }
    }

    /// Takes in the transactions since the last call (their insertions
    /// appear at `now`) and drops spans older than `life`.
    pub fn sync(&mut self, buffer: &Buffer, now: Instant, life: Duration) {
        let history = buffer.history();
        for tx in history.get(self.seen..).unwrap_or_default() {
            for (r, _) in &mut self.spans {
                // Text typed at either edge belongs to its own, newer span.
                let start = tx.map(r.start, true);
                let end = tx.map(r.end, false);
                *r = start..end.max(start);
            }
            for (g, _) in &mut self.ghosts {
                g.at = tx.map(g.at, true);
            }
            self.spans.extend(tx.inserted().filter(|r| r.len() <= MAX_SPAN).map(|r| (r, now)));
            self.ghosts.extend(
                tx.deleted()
                    .filter(|(_, t)| t.len() <= MAX_SPAN && t.matches('\n').count() <= MAX_GHOST_LINES)
                    .map(|(at, t)| (Ghost { at, text: t.to_string() }, now)),
            );
        }
        self.seen = history.len();
        self.expire(now, life);
    }

    pub fn expire(&mut self, now: Instant, life: Duration) {
        self.spans.retain(|(r, at)| !r.is_empty() && now.saturating_duration_since(*at) < life);
        self.ghosts.retain(|(_, at)| now.saturating_duration_since(*at) < life);
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty() && self.ghosts.is_empty()
    }

    /// Each ghost with its age, newest first: at one place, a newer ghost
    /// was left of an older one (Backspace in a row).
    pub fn ghosts(&self, now: Instant) -> impl Iterator<Item = (&Ghost, Duration)> + '_ {
        self.ghosts.iter().rev().map(move |(g, at)| (g, now.saturating_duration_since(*at)))
    }

    /// Each fresh span with its age.
    pub fn spans(&self, now: Instant) -> impl Iterator<Item = (Range<usize>, Duration)> + '_ {
        self.spans.iter().map(move |(r, at)| (r.clone(), now.saturating_duration_since(*at)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::buffer::{Author, Change};

    const LIFE: Duration = Duration::from_millis(150);

    fn ranges(f: &Fresh, now: Instant) -> Vec<Range<usize>> {
        f.spans(now).map(|(r, _)| r).collect()
    }

    #[test]
    fn typing_makes_one_span_per_insert_and_old_ones_follow() {
        let mut b = Buffer::new("ab");
        let mut f = Fresh::new(&b);
        let t0 = Instant::now();
        b.edit(Author::User, [Change::insert(1, "XY")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(ranges(&f, t0), [1..3]);
        // Typing right after the span does not grow it.
        b.edit(Author::User, [Change::insert(3, "Z")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(ranges(&f, t0), [1..3, 3..4]);
        // An edit before both moves them.
        b.edit(Author::User, [Change::insert(0, "__")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(ranges(&f, t0), [3..5, 5..6, 0..2]);
        assert_eq!(b.text(), "__aXYZb");
    }

    #[test]
    fn deletes_shrink_and_spans_expire() {
        let mut b = Buffer::new("");
        let mut f = Fresh::new(&b);
        let t0 = Instant::now();
        b.edit(Author::User, [Change::insert(0, "hello")]).unwrap();
        f.sync(&b, t0, LIFE);
        b.edit(Author::User, [Change::delete(1..4)]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(ranges(&f, t0), [0..2]);
        b.edit(Author::User, [Change::delete(0..2)]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(f.spans(t0).count(), 0, "an emptied span is dropped");

        b.edit(Author::User, [Change::insert(0, "x")]).unwrap();
        f.sync(&b, t0, LIFE);
        f.expire(t0 + LIFE, LIFE);
        assert!(f.is_empty());
    }

    #[test]
    fn deleted_text_stays_as_ghosts_where_it_was() {
        let mut b = Buffer::new("abc def");
        let mut f = Fresh::new(&b);
        let t0 = Instant::now();
        // Backspace twice at the end.
        b.edit(Author::User, [Change::delete(6..7)]).unwrap();
        f.sync(&b, t0, LIFE);
        b.edit(Author::User, [Change::delete(5..6)]).unwrap();
        f.sync(&b, t0, LIFE);
        let ghosts: Vec<(usize, &str)> = f.ghosts(t0).map(|(g, _)| (g.at, g.text.as_str())).collect();
        assert_eq!(ghosts, [(5, "e"), (5, "f")], "newest first, both at the gap");
        // Typing before them moves them.
        b.edit(Author::User, [Change::insert(0, ">")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert!(f.ghosts(t0).all(|(g, _)| g.at == 6));
        // A replacement leaves its ghost after the new text.
        let mut b = Buffer::new("one two");
        let mut f = Fresh::new(&b);
        b.edit(Author::User, [Change::new(0..3, "1")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(f.ghosts(t0).map(|(g, _)| (g.at, g.text.clone())).collect::<Vec<_>>(), [(1, "one".to_string())]);
        f.expire(t0 + LIFE, LIFE);
        assert!(f.is_empty());
    }

    #[test]
    fn replacements_and_existing_text() {
        let mut b = Buffer::new("one two");
        let f0 = Fresh::new(&b);
        assert!(f0.is_empty(), "loaded text is not fresh");
        let mut f = f0;
        let t0 = Instant::now();
        b.edit(Author::Agent("s".into()), [Change::new(0..3, "1"), Change::new(4..7, "2!")]).unwrap();
        f.sync(&b, t0, LIFE);
        assert_eq!(b.text(), "1 2!");
        assert_eq!(ranges(&f, t0), [0..1, 2..4]);
    }
}
