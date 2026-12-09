//! Open files' shared buffers and their unsaved changes: the unsaved dot,
//! the unsaved text kept in the state folder, and what the language servers
//! are told a buffer holds.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{App, Context, Entity, prelude::*};
use yaat_ui::motion::Glide;

use super::{Origin, Workspace, motion::Flash};
use crate::{
    editor::{FILE, buffers::FileBuffer},
    lang::lsp::Lsp,
    shell::layout::{TabId, TabKind},
    shell::registry,
};

/// How long edits pause before the unsaved text is kept.
const BACKUP_AFTER: Duration = Duration::from_millis(500);

/// Tells the language servers what `path`'s buffer holds now.
pub(super) fn sync_lsp(path: &Path, buffer: &Entity<FileBuffer>, saved: bool, cx: &mut App) {
    let Some(lsp) = Lsp::global(cx) else { return };
    let version = buffer.read(cx).buffer.version();
    lsp.update(cx, |lsp, cx| lsp.sync(path, version, |cx| buffer.read(cx).buffer.text(), saved, cx));
}

impl Workspace {
    /// Keeps `path`'s unsaved dot in step with its buffer. Saving flashes
    /// its tabs: the user's change reached the disk.
    /// The open buffer of a file, loaded on first use and shared by its tabs.
    pub(crate) fn buffer_for(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Entity<FileBuffer> {
        let fallback = registry::settings::<crate::editor::buffers::FilesSettings>(cx, None).fallback();
        let kept = self.backups.0.get(&path).cloned();
        let buffer = self
            .buffers
            .entry(path.clone())
            .or_insert_with(|| {
                cx.new(|_| {
                    let mut file = FileBuffer::load(&path, fallback);
                    // Left unsaved when Yaat last closed: it comes back.
                    if let Some(text) = kept {
                        file.restore(&text);
                    }
                    file
                })
            })
            .clone();
        sync_lsp(&path, &buffer, false, cx);
        self.watch_unsaved(path, &buffer, cx);
        buffer
    }

    /// Writes what is unsaved a moment after changes pause.
    fn backup_soon(&mut self, cx: &mut Context<Self>) {
        self.backup_generation += 1;
        let generation = self.backup_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BACKUP_AFTER).await;
            this.update(cx, |this, cx| {
                if this.backup_generation == generation {
                    this.write_backups(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Keeps every unsaved buffer's text (and what was kept for files not
    /// opened since) in the project's backups; nothing unsaved removes them.
    pub(super) fn write_backups(&mut self, cx: &App) {
        let mut kept: std::collections::BTreeMap<PathBuf, String> =
            self.backups.0.iter().filter(|(p, _)| !self.buffers.contains_key(*p)).map(|(p, t)| (p.clone(), t.clone())).collect();
        for (path, buffer) in &self.buffers {
            let file = buffer.read(cx);
            if file.buffer.is_dirty() && file.unreadable.is_none() {
                kept.insert(path.clone(), file.buffer.text());
            }
        }
        if kept == self.backups.0 {
            return;
        }
        self.backups.0 = kept;
        if let Some(file) = crate::editor::buffers::Backups::path(&self.root)
            && let Err(e) = self.backups.save(&file)
        {
            eprintln!("yaat: cannot keep the unsaved files in {}: {e}", file.display());
        }
    }

    pub(super) fn watch_unsaved(&mut self, path: PathBuf, buffer: &Entity<FileBuffer>, cx: &mut Context<Self>) {
        if self.buffer_subscriptions.contains_key(&path) {
            return;
        }
        let dirty = buffer.read(cx).buffer.is_dirty();
        self.unsaved.insert(path.clone(), Glide::new(if dirty { 1. } else { 0. }));
        let watched = path.clone();
        let sub = cx.observe(buffer, move |this, buffer, cx| {
            this.backup_soon(cx);
            let target = if buffer.read(cx).buffer.is_dirty() { 1. } else { 0. };
            // Written to disk: it was unsaved and is no longer.
            let saved = target == 0. && this.unsaved.get(&watched).is_some_and(|g| g.target == 1.);
            sync_lsp(&watched, &buffer, saved, cx);
            let Some(g) = this.unsaved.get_mut(&watched) else { return };
            if g.target == target {
                return;
            }
            g.target = target;
            if target == 0. {
                let tabs: Vec<TabId> = this
                    .layout
                    .tabs
                    .iter()
                    .filter(|(_, k)| k.is(FILE) && k.path.as_ref().is_some_and(|rel| this.root.join(rel) == watched))
                    .map(|(t, _)| *t)
                    .collect();
                let origin = std::mem::replace(&mut this.origin, Origin::User);
                for tab in tabs {
                    this.flash(Flash::Tab(tab));
                }
                this.origin = origin;
            }
            cx.notify();
        });
        self.buffer_subscriptions.insert(path, sub);
    }

    /// How much a tab's unsaved dot shows (0 to 1); 0 for tabs that are not files.
    pub(super) fn unsaved_level(&self, kind: &TabKind) -> f32 {
        match &kind.path {
            Some(rel) if kind.is(FILE) => self.unsaved.get(&self.root.join(rel)).map_or(0., |g| g.value),
            _ => 0.,
        }
    }
}
