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
mod tests;
