//! A diff tab (Stele: project/scroll/architecture/git-integration): one
//! file's changes, not staged (the index against the open text), staged
//! (HEAD against the index) or a commit's (its parent against it). Lines are
//! compared whole, trailing whitespace counted. It reads again whenever the
//! repo model or the open text changes. Long diffs draw only the rows in view.

use std::{path::PathBuf, rc::Rc};

use gpui::{App, Context, Entity, Hsla, ScrollEvent, SharedString, Subscription, Window, div, prelude::*, px};
use yaat_core::git::{self as core_git, DiffRow};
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

pub struct DiffView {
    path: PathBuf,
    of: DiffOf,
    buffer_for: BufferFor,
    buffer: Option<Entity<FileBuffer>>,
    old: Vec<SharedString>,
    new: Vec<SharedString>,
    rows: Vec<DiffRow>,
    /// Why there is nothing to show (outside a repo, unreadable).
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

    /// Reads both sides off the UI thread and diffs them.
    fn reload(&mut self, cx: &mut Context<Self>) {
        let Some((repo, rel)) = Git::global(cx)
            .and_then(|g| g.read(cx).repo_of(&self.path).and_then(|r| Some((r.root.clone(), r.relative(&self.path)?))))
        else {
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
                let lines = |t: &str| t.lines().map(|l| SharedString::from(l.to_string())).collect();
                (this.old, this.new) = (lines(&old), lines(&new));
                this.note = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn what(&self) -> String {
        match &self.of {
            DiffOf::Unstaged => "Changes not staged: the index against the working copy".into(),
            DiffOf::Staged => "Staged changes: HEAD against the index".into(),
            DiffOf::Commit(sha) => format!("Commit {}: its parent against it", &sha[..sha.len().min(7)]),
        }
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        let settings: EditorSettings = registry::settings(cx, None);
        let line_h = settings.line_height;
        self.scroll.tick(window, cx.reduce_motion());
        let changed = self.rows.iter().any(|r| !matches!(r, DiffRow::Same { .. }));
        let number_w = settings.font_size * 0.6 * NUMBER_CHARS;

        // Only the rows in view, placed at their height in the whole.
        let first = (self.scroll.scroll.offset() / line_h).floor().max(0.) as usize;
        let shown = (self.scroll.view_height() / line_h).ceil() as usize + 2;
        let rows = self.rows.iter().enumerate().skip(first).take(shown).map(|(i, row)| {
            let (old, new, text, tint): (Option<usize>, Option<usize>, SharedString, Option<Hsla>) = match *row {
                DiffRow::Same { old, new } => {
                    (Some(old), Some(new), self.new.get(new).cloned().unwrap_or_default(), None)
                }
                DiffRow::Removed { old } => (
                    Some(old),
                    None,
                    self.old.get(old).cloned().unwrap_or_default(),
                    Some(Hsla { a: TINT, ..t.ansi[1] }),
                ),
                DiffRow::Added { new } => (
                    None,
                    Some(new),
                    self.new.get(new).cloned().unwrap_or_default(),
                    Some(Hsla { a: TINT, ..t.ansi[2] }),
                ),
            };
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
            let sign = match (old, new) {
                (Some(_), None) => "−",
                (None, Some(_)) => "+",
                _ => "",
            };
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
                .when_some(tint, |d, c| d.bg(c))
                .child(number(old))
                .child(number(new))
                .child(div().w(px(space::S16)).flex_none().text_color(t.text_muted).child(sign))
                .child(text)
        });
        let body = div()
            .relative()
            .w_full()
            .h(px(self.rows.len() as f32 * line_h))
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
        div().size_full().flex().flex_col().bg(t.editor).text_color(t.text).child(header).child(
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
