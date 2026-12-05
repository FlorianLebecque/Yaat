//! A diff tab (Stele: project/scroll/architecture/git-integration): one
//! file's changes, not staged (the index against the open text), staged
//! (HEAD against the index) or a commit's (its parent against it). Lines are
//! compared whole, trailing whitespace counted. Side by side when the pane
//! fits two columns of code, inline otherwise, switching as it resizes. It
//! reads again whenever the repo model or the open text changes. Long diffs
//! draw only the rows in view.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{App, Context, Div, Entity, Hsla, ScrollEvent, SharedString, Subscription, Window, div, prelude::*, px};
use yaat_core::git::{self as core_git, DiffRow, SplitRow};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    theme::{fonts, metrics, space},
};

use crate::{buffers::FileBuffer, editor::EditorSettings, git::Git, layout::DiffOf, registry};

/// The open text of a file, shared with its editor tabs.
pub type BufferFor = Rc<dyn Fn(&mut App) -> Option<Entity<FileBuffer>>>;

/// How strongly removed and added lines are tinted.
const TINT: f32 = 0.14;
/// A line number's column, in characters.
const NUMBER_CHARS: f32 = 5.;
/// Side by side from this width, inline below (VS Code's
/// `diffEditor.renderSideBySideInlineBreakpoint`).
const SPLIT_MIN_W: f32 = 900.;

pub struct DiffView {
    path: PathBuf,
    of: DiffOf,
    buffer_for: BufferFor,
    buffer: Option<Entity<FileBuffer>>,
    old: Vec<SharedString>,
    new: Vec<SharedString>,
    rows: Vec<DiffRow>,
    /// The same rows side by side.
    split: Vec<SplitRow>,
    /// The new side's text, for staging from it.
    new_text: String,
    /// Each change: the row it starts on, inline and side by side, and the
    /// new side's lines it spans (an empty range where lines were removed).
    blocks: Vec<(usize, usize, std::ops::Range<usize>)>,
    /// The view's width at the last paint: it picks the layout.
    width: Rc<Cell<f32>>,
    /// Why there is nothing to show (outside a repo).
    note: Option<SharedString>,
    scroll: ScrollArea,
    theme: Theme,
    _subs: Vec<Subscription>,
}

impl DiffView {
    pub fn new(path: PathBuf, of: DiffOf, buffer_for: BufferFor, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        if let Some(git) = Git::global(cx) {
            subs.push(cx.observe(&git, |this, _, cx| this.reload(cx)));
        }
        // The workspace is building this tab: ask for the buffer after.
        let me = cx.entity().downgrade();
        cx.defer(move |cx| {
            me.update(cx, |this, cx| this.attach(cx)).ok();
        });
        Self {
            path,
            of,
            buffer_for,
            buffer: None,
            old: Vec::new(),
            new: Vec::new(),
            rows: Vec::new(),
            split: Vec::new(),
            new_text: String::new(),
            blocks: Vec::new(),
            width: Rc::default(),
            note: None,
            scroll: ScrollArea::new(20.),
            theme,
            _subs: subs,
        }
    }

    fn attach(&mut self, cx: &mut Context<Self>) {
        // Only the changes not staged compare the open text.
        if self.of == DiffOf::Unstaged {
            self.buffer = (self.buffer_for)(cx);
            if let Some(b) = &self.buffer {
                self._subs.push(cx.observe(b, |this, _, cx| this.reload(cx)));
            }
        }
        self.reload(cx);
    }

    /// The repo holding the file, and the file from its top folder.
    pub fn repo_file(&self, cx: &App) -> Option<(PathBuf, PathBuf)> {
        let git = Git::global(cx)?;
        let repo = git.read(cx).repo_of(&self.path)?;
        Some((repo.root.clone(), repo.relative(&self.path)?))
    }

    /// Reads both sides off the UI thread and diffs them.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some((repo, rel)) = self.repo_file(cx) else {
            self.note = Some("Not in a git repository.".into());
            cx.notify();
            return;
        };
        let open = self.buffer.as_ref().map(|b| b.read(cx).buffer.text());
        let of = self.of.clone();
        cx.spawn(async move |this, cx| {
            let (old, new) = cx
                .background_executor()
                .spawn(async move {
                    let text = |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).into_owned();
                    let (old, new) = match &of {
                        DiffOf::Unstaged => (
                            text(core_git::index_bytes(&repo, &rel)),
                            open.unwrap_or_else(|| text(std::fs::read(repo.join(&rel)).ok())),
                        ),
                        DiffOf::Staged => {
                            (text(core_git::head_bytes(&repo, &rel)), text(core_git::index_bytes(&repo, &rel)))
                        }
                        DiffOf::Commit(sha) => (
                            text(core_git::blob(&repo, &format!("{sha}^"), &rel)),
                            text(core_git::blob(&repo, sha, &rel)),
                        ),
                    };
                    (core_git::as_checked_out(old, &new), new)
                })
                .await;
            this.update(cx, |this, cx| {
                this.rows = core_git::diff_rows(&old, &new);
                this.split = core_git::split_rows(&this.rows);
                this.blocks = blocks(&this.rows, &this.split, new.lines().count());
                this.new_text = new.clone();
                let lines = |t: &str| t.lines().map(|l| SharedString::from(l.to_string())).collect();
                (this.old, this.new) = (lines(&old), lines(&new));
                this.note = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stages (or, in a staged diff, unstages) the change `block`.
    fn stage_block(&mut self, block: usize, cx: &mut Context<Self>) {
        let (Some((repo, rel)), Some((_, _, lines))) = (self.repo_file(cx), self.blocks.get(block).cloned()) else {
            return;
        };
        let (of, text) = (self.of.clone(), self.new_text.clone());
        let Some(git) = Git::global(cx) else { return };
        git.update(cx, |git, cx| match of {
            DiffOf::Unstaged => git.act(&repo, "Staging", move |r| core_git::stage_lines(r, &rel, &text, lines), cx),
            DiffOf::Staged => git.act(&repo, "Unstaging", move |r| core_git::unstage_lines(r, &rel, lines), cx),
            DiffOf::Commit(_) => {}
        });
    }

    fn what(&self) -> String {
        match &self.of {
            DiffOf::Unstaged => "Changes not staged: the index against the working copy".into(),
            DiffOf::Staged => "Staged changes: HEAD against the index".into(),
            DiffOf::Commit(sha) => format!("Commit {}: its parent against it", &sha[..sha.len().min(7)]),
        }
    }
}

/// Where each change starts, inline and side by side, and the new side's
/// lines it spans; `new_count`: the new side's line count.
fn blocks(rows: &[DiffRow], split: &[SplitRow], new_count: usize) -> Vec<(usize, usize, std::ops::Range<usize>)> {
    let mut starts =
        split.iter().enumerate().filter(|(k, r)| r.changed && (*k == 0 || !split[k - 1].changed)).map(|(k, _)| k);
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if matches!(rows[i], DiffRow::Same { .. }) {
            i += 1;
            continue;
        }
        let start = i;
        let mut added = Vec::new();
        while let Some(row) = rows.get(i).filter(|r| !matches!(r, DiffRow::Same { .. })) {
            if let DiffRow::Added { new } = row {
                added.push(*new);
            }
            i += 1;
        }
        let at = match rows.get(i) {
            Some(DiffRow::Same { new, .. }) => *new,
            _ => new_count,
        };
        let lines = match (added.first(), added.last()) {
            (Some(a), Some(z)) => *a..z + 1,
            _ => at..at,
        };
        out.push((start, starts.next().unwrap_or(start), lines));
    }
    out
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        let settings: EditorSettings = registry::settings(cx, None);
        let line_h = settings.line_height;
        self.scroll.tick(window, cx.reduce_motion());
        let changed = self.rows.iter().any(|r| !matches!(r, DiffRow::Same { .. }));
        let char_w = settings.font_size * 0.6;
        let number_w = char_w * NUMBER_CHARS;
        let split = self.width.get() >= SPLIT_MIN_W;
        let (removed_bg, added_bg) = (Hsla { a: TINT, ..t.ansi[1] }, Hsla { a: TINT, ..t.ansi[2] });

        let number = |n: Option<usize>| {
            div()
                .w(px(number_w))
                .flex_none()
                .flex()
                .justify_end()
                .pr(px(space::S8))
                .text_color(t.text_faint)
                .child(n.map(|n| (n + 1).to_string()).unwrap_or_default())
        };
        let sign = |s: &'static str| div().w(px(space::S16)).flex_none().text_color(t.text_muted).child(s);
        let row_at = |i: usize| -> Div {
            div()
                .absolute()
                .top(px(i as f32 * line_h))
                .left(px(0.))
                .right(px(0.))
                .h(px(line_h))
                .flex()
                .items_center()
                .whitespace_nowrap()
                .overflow_hidden()
        };
        let line = |lines: &[SharedString], n: Option<usize>| n.and_then(|n| lines.get(n).cloned());
        // A change's first row carries its Stage (or Unstage) button.
        let label = match self.of {
            DiffOf::Unstaged => Some("Stage"),
            DiffOf::Staged => Some("Unstage"),
            DiffOf::Commit(_) => None,
        };
        let starts: std::collections::HashMap<usize, usize> = self
            .blocks
            .iter()
            .enumerate()
            .map(|(b, (inline, side, _))| (if split { *side } else { *inline }, b))
            .collect();
        let button = |i: usize, cx: &mut Context<Self>| {
            let (label, block) = (label?, *starts.get(&i)?);
            Some(
                div()
                    .id(("diff-stage", block))
                    .absolute()
                    .right(px(space::S8))
                    .px(px(space::S6))
                    .rounded(px(t.style.small_radius))
                    .bg(t.card)
                    .hover(|d| d.bg(t.card_hover))
                    .cursor_pointer()
                    .font_family(t.style.font_ui)
                    .text_size(px(fonts::CAPTION))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| this.stage_block(block, cx))),
            )
        };

        // Only the rows in view, placed at their height in the whole.
        let first = (self.scroll.scroll.offset() / line_h).floor().max(0.) as usize;
        let shown = (self.scroll.view_height() / line_h).ceil() as usize + 2;
        let (count, rows): (usize, Vec<Div>) = if split {
            let half = |n: Option<usize>, lines: &[SharedString], tint: Hsla, changed: bool| {
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    // In a change: the side with a line tinted, the other shaded.
                    .when(changed, |d| d.bg(if n.is_some() { tint } else { t.hairline }))
                    .child(number(n))
                    .child(sign(""))
                    .children(line(lines, n))
            };
            let rows = self.split.iter().enumerate().skip(first).take(shown).map(|(i, r)| {
                row_at(i)
                    .child(half(r.old, &self.old, removed_bg, r.changed))
                    .child(div().w(px(1.)).h_full().flex_none().bg(t.hairline))
                    .child(half(r.new, &self.new, added_bg, r.changed))
                    .children(button(i, cx))
            });
            (self.split.len(), rows.collect())
        } else {
            let rows = self.rows.iter().enumerate().skip(first).take(shown).map(|(i, row)| {
                let (old, new, text, mark, tint) = match *row {
                    DiffRow::Same { old, new } => (Some(old), Some(new), line(&self.new, Some(new)), "", None),
                    DiffRow::Removed { old } => (Some(old), None, line(&self.old, Some(old)), "−", Some(removed_bg)),
                    DiffRow::Added { new } => (None, Some(new), line(&self.new, Some(new)), "+", Some(added_bg)),
                };
                row_at(i)
                    .when_some(tint, |d, c| d.bg(c))
                    .child(number(old))
                    .child(number(new))
                    .child(sign(mark))
                    .children(text)
                    .children(button(i, cx))
            });
            (self.rows.len(), rows.collect())
        };
        let body = div()
            .relative()
            .w_full()
            .h(px(count as f32 * line_h))
            .font_family(SharedString::from(settings.font(&t)))
            .text_size(px(settings.font_size))
            .children(rows);
        let header = div()
            .flex_none()
            .px(px(metrics::GAP))
            .py(px(space::S6))
            .text_size(px(fonts::CAPTION))
            .text_color(t.text_muted)
            .border_b(px(t.style.border_width))
            .border_color(t.hairline)
            .child(match (&self.note, changed) {
                (Some(note), _) => note.to_string(),
                (None, false) => format!("{} — no changes", self.what()),
                (None, true) => self.what(),
            });
        let width = self.width.clone();
        let measure =
            gpui::canvas(move |b, _, _| width.set(b.size.width.as_f32()), |_, _, _, _| {}).absolute().size_full();
        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.editor)
            .text_color(t.text)
            .child(measure)
            .child(header)
            .child(
                self.scroll
                    .render("git-diff", window, body)
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                        this.scroll.wheel(e);
                        cx.notify();
                    }))
                    .flex_1(),
            )
    }
}
