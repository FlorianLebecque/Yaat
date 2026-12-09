//! Folding: the blocks folded, folding and unfolding them, and opening the
//! ones a caret lands in.

use gpui::Context;
use yaat_core::text::{editing::Selection, syntax::Block};

use super::Editor;

impl Editor {
    /// Folds from a saved layout; they apply once the file is parsed.
    pub fn restore_folds(&mut self, lines: &[usize]) {
        self.folds = lines.iter().copied().collect();
        self.told_folds = self.folds.clone();
    }

    /// The lines folded away, sorted and apart: a fold inside another is
    /// part of it.
    pub(super) fn folded(&self) -> Vec<std::ops::Range<usize>> {
        let mut out: Vec<std::ops::Range<usize>> = Vec::new();
        for k in self.blocks.iter().filter(|k| self.folds.contains(&k.line)) {
            match out.last() {
                Some(last) if k.hidden.start < last.end => {}
                _ => out.push(k.hidden.clone()),
            }
        }
        out
    }

    /// The innermost block around a line, among those `keep` lets through.
    fn block_around(&self, line: usize, keep: impl Fn(&Block) -> bool) -> Option<&Block> {
        self.blocks.iter().filter(|k| (k.line..=k.last).contains(&line) && keep(k)).max_by_key(|k| k.line)
    }

    /// Ctrl Shift [: folds the innermost open block around the caret; again,
    /// the one around that.
    pub fn fold(&mut self, cx: &mut Context<Self>) {
        let line = self.buffer.read(cx).buffer.line_of(self.edit.primary().head);
        let Some(line) = self.block_around(line, |k| !self.folds.contains(&k.line)).map(|k| k.line) else { return };
        self.folds.insert(line);
        self.folds_changed(cx);
    }

    /// Ctrl Shift ]: opens the innermost fold around the caret.
    pub fn unfold(&mut self, cx: &mut Context<Self>) {
        let line = self.buffer.read(cx).buffer.line_of(self.edit.primary().head);
        if let Some(line) = self.block_around(line, |k| self.folds.contains(&k.line)).map(|k| k.line) {
            self.folds.remove(&line);
            self.folds_changed(cx);
        }
    }

    pub fn fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        self.folds = if fold { self.blocks.iter().map(|k| k.line).collect() } else { Default::default() };
        self.folds_changed(cx);
    }

    pub(super) fn toggle_fold(&mut self, line: usize, cx: &mut Context<Self>) {
        if !self.folds.remove(&line) {
            self.folds.insert(line);
        }
        self.folds_changed(cx);
    }

    /// Carets inside a new fold move up to its line; the rows are rebuilt.
    fn folds_changed(&mut self, cx: &mut Context<Self>) {
        let folded = self.folded();
        let b = &self.buffer.read(cx).buffer;
        let moved: Vec<Selection> = self
            .edit
            .selections()
            .iter()
            .map(|s| match folded.iter().find(|r| r.contains(&b.line_of(s.head))) {
                Some(r) => Selection::caret(b.line_end(r.start - 1)),
                None => *s,
            })
            .collect();
        if moved != self.edit.selections() {
            self.edit.set_selections(b, moved);
        }
        self.refresh(cx);
    }

    /// A caret put inside a fold (go to definition, a new occurrence) opens it.
    pub(super) fn open_folds_at_carets(&mut self, cx: &mut Context<Self>) {
        let b = &self.buffer.read(cx).buffer;
        let heads: Vec<usize> = self.edit.selections().iter().map(|s| b.line_of(s.head)).collect();
        let hiding: Vec<usize> = self
            .blocks
            .iter()
            .filter(|k| self.folds.contains(&k.line) && heads.iter().any(|h| k.hidden.contains(h)))
            .map(|k| k.line)
            .collect();
        if !hiding.is_empty() {
            for line in hiding {
                self.folds.remove(&line);
            }
            self.refresh(cx);
        }
    }
}
