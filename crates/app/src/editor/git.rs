//! Git in a file tab: the gutter's marks against the index, blame, a hunk
//! peeked inline to revert or stage, and merge conflicts with a bar to keep
//! a side.

use gpui::{App, Context, Hsla, div, prelude::*, px};
use yaat_core::{
    text::buffer::Author,
    text::text_file,
    vcs::git::{self as core_git, Mark},
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, button},
    theme::{fonts, metrics, space},
};

use super::Editor;
use crate::git::Git;

/// A git mark's bar width, and the height of the notch where lines were removed.
const GIT_MARK_W: f32 = 3.;
const GIT_NOTCH_H: f32 = 3.;
/// How strongly a conflict's sides are tinted.
const CONFLICT_TINT: f32 = 0.14;

/// How wide a git mark takes clicks.
const GIT_MARK_HIT: f32 = 10.;

/// A line's git mark, at the gutter's left edge where review's bar sits:
/// a bar for added (green) and changed (blue) lines, a red notch on the
/// line's top or bottom edge where lines were removed.
/// It opens the hunk inline on a click, over a wider strip than it shows.
pub(super) fn git_mark(t: &Theme, mark: Mark, line_h: f32) -> gpui::Div {
    let bar = div().absolute().left(px(0.)).w(px(GIT_MARK_W));
    let bar = match mark {
        Mark::Added => bar.top(px(0.)).bottom(px(0.)).bg(t.ansi[2]),
        Mark::Changed => bar.top(px(0.)).bottom(px(0.)).bg(t.ansi[4]),
        Mark::DeletedAbove => bar.top(px(-GIT_NOTCH_H / 2.)).h(px(GIT_NOTCH_H)).w(px(line_h * 0.4)).bg(t.ansi[1]),
        Mark::DeletedBelow => bar.bottom(px(-GIT_NOTCH_H / 2.)).h(px(GIT_NOTCH_H)).w(px(line_h * 0.4)).bg(t.ansi[1]),
    };
    div().absolute().left(px(0.)).top(px(0.)).bottom(px(0.)).w(px(GIT_MARK_HIT)).cursor_pointer().child(bar)
}

impl Editor {
    /// Reads the file as the index has it, off the UI thread; redraws its
    /// marks if that changed. Nothing for a scratch buffer or outside a repo.
    pub(super) fn read_base(&mut self, cx: &mut Context<Self>) {
        let file = self.buffer.read(cx);
        if file.path.as_os_str().is_empty() {
            return;
        }
        let (path, format) = (file.path.clone(), file.format);
        let repo = Git::global(cx).and_then(|g| {
            let r = g.read(cx).repo_of(&path)?;
            Some((r.root.clone(), r.relative(&path)?, r.status.branch.oid.clone()))
        });
        let oid = repo.as_ref().and_then(|(_, _, oid)| oid.clone());
        self.repo_file = repo.map(|(root, rel, _)| (root, rel));
        // Blame again only when HEAD moved: edits are followed by mapping.
        if oid != self.blame_oid {
            self.blame_oid = oid.clone();
            self.read_blame(cx);
        }
        let Some((repo, rel)) = self.repo_file.clone() else {
            if self.base.take().is_some() {
                self.refresh(cx);
            }
            return;
        };
        cx.spawn(async move |this, cx| {
            let bytes = cx.background_executor().spawn(async move { core_git::index_bytes(&repo, &rel) }).await;
            let base = bytes.and_then(|b| text_file::decode_as(&b, format).ok()).map(|(text, _)| text);
            this.update(cx, |this, cx| {
                if this.base != base {
                    this.base = base;
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn read_blame(&mut self, cx: &mut Context<Self>) {
        let Some((repo, rel)) = self.repo_file.clone().filter(|_| self.blame_oid.is_some()) else {
            self.blame = None;
            return;
        };
        cx.spawn(async move |this, cx| {
            let blame = cx.background_executor().spawn(async move { core_git::blame(&repo, &rel).ok() }).await;
            this.update(cx, |this, cx| {
                this.blame = blame;
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Who last changed the line holding the caret: Some(None) when it
    /// changed since HEAD; None without a blame.
    pub fn caret_blame(&self, cx: &App) -> Option<Option<&core_git::Commit>> {
        self.blame_of(self.buffer.read(cx).buffer.line_of(self.edit.primary().head))
    }

    /// Who last changed `line` (None inside: not committed yet); None when
    /// the file has no blame.
    pub(super) fn blame_of(&self, line: usize) -> Option<Option<&core_git::Commit>> {
        let blame = self.blame.as_ref()?;
        Some(self.line_blame.get(line).copied().flatten().map(|i| &blame.commits[i]))
    }

    /// Opens the git hunk marked on `line` inline (the index's lines, Revert,
    /// Stage), or closes it if open.
    pub(super) fn toggle_peek(&mut self, line: usize, mark: Mark, cx: &mut Context<Self>) {
        let hit = |h: &&core_git::Hunk| {
            let r = &h.current_lines;
            r.contains(&line)
                || (r.is_empty() && (r.start == line || (mark == Mark::DeletedBelow && r.start > line)))
        };
        let start = self.git_hunks.iter().find(hit).map(|h| h.current_lines.start);
        self.peek = if self.peek == start { None } else { start };
        self.refresh(cx);
    }

    pub(super) fn peeked(&self) -> Option<&core_git::Hunk> {
        self.git_hunks.iter().find(|h| Some(h.current_lines.start) == self.peek)
    }

    /// Puts the index's lines back over the peeked hunk, as one user edit.
    fn revert_git(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.peeked().cloned() else { return };
        let old = self.base_text[h.head.clone()].to_string();
        self.peek = None;
        self.buffer.update(cx, |f, cx| {
            if let Err(e) = f.buffer.edit(Author::User, [yaat_core::text::buffer::Change::new(h.current.clone(), old)]) {
                eprintln!("yaat: revert failed: {e}");
            }
            cx.notify();
        });
    }

    /// Stages the peeked hunk, off the UI thread; the repo model's refresh
    /// then takes its marks away.
    fn stage_git(&mut self, cx: &mut Context<Self>) {
        let (Some(h), Some((repo, rel))) = (self.peeked().cloned(), self.repo_file.clone()) else { return };
        let text = self.text(cx);
        self.peek = None;
        cx.spawn(async move |_, cx| {
            let staged =
                cx.background_executor().spawn(async move { core_git::stage_lines(&repo, &rel, &text, h.current_lines) }).await;
            if let Err(e) = staged {
                eprintln!("yaat: cannot stage: {e}");
                return;
            }
            cx.update(|cx| {
                if let Some(git) = Git::global(cx) {
                    git.update(cx, |g, cx| g.refresh(cx));
                }
            });
        })
        .detach();
        cx.notify();
    }
}

impl Editor {
    /// The bar over a peeked git hunk: Revert, Stage, and what it changes.
    pub(super) fn render_git_bar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let button = |id: &'static str, label: &'static str| button(&t, id, ButtonKind::Filled, ButtonSize::Small, label);
        let (added, removed) = self.peeked().map_or((0, 0), |h| (h.current_lines.len(), h.head_lines.len()));
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.ansi[4]))
            .child(button("git-revert", "Revert").on_click(cx.listener(|this, _, _, cx| this.revert_git(cx))))
            .child(button("git-stage", "Stage").on_click(cx.listener(|this, _, _, cx| this.stage_git(cx))))
            .child(button("git-close", "Close").on_click(cx.listener(|this, _, _, cx| {
                this.peek = None;
                this.refresh(cx);
            })))
            .child(div().whitespace_nowrap().text_color(t.text_muted).child(format!("Unstaged change  +{added} −{removed}")))
    }
}

impl Editor {
    /// A line's tint in a conflict: ours green, theirs blue, as VS Code
    /// shows them; the markers and the base shaded.
    pub(super) fn conflict_tint(&self, line: usize) -> Option<Hsla> {
        let t = &self.theme;
        let c = self.conflicts.iter().find(|c| (c.start..=c.end).contains(&line))?;
        Some(if c.current().contains(&line) {
            Hsla { a: CONFLICT_TINT, ..t.ansi[2] }
        } else if c.incoming().contains(&line) {
            Hsla { a: CONFLICT_TINT, ..t.ansi[4] }
        } else {
            t.hairline
        })
    }

    /// Keeps one side of conflict `k` (or both), as one step to undo.
    fn accept(&mut self, k: usize, take: core_git::Take, cx: &mut Context<Self>) {
        let Some(c) = self.conflicts.get(k).copied() else { return };
        self.buffer.update(cx, |f, cx| {
            let (range, kept) = core_git::resolve(&f.buffer.text(), &c, take);
            if let Err(e) = f.buffer.edit(Author::User, [yaat_core::text::buffer::Change::new(range, kept)]) {
                eprintln!("yaat: cannot resolve the conflict: {e}");
            }
            cx.notify();
        });
    }

    /// The bar over a conflict: which side to keep.
    pub(super) fn render_conflict_bar(&self, k: usize, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let button = |id: &'static str, label: &'static str| button(&t, (id, k), ButtonKind::Filled, ButtonSize::Small, label);
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.ansi[5]))
            .child(button("accept-current", "Accept Current").on_click(
                cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Current, cx)),
            ))
            .child(button("accept-incoming", "Accept Incoming").on_click(
                cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Incoming, cx)),
            ))
            .child(
                button("accept-both", "Accept Both")
                    .on_click(cx.listener(move |this, _, _, cx| this.accept(k, core_git::Take::Both, cx))),
            )
            .child(div().whitespace_nowrap().text_color(t.text_muted).child("Merge conflict"))
    }
}
