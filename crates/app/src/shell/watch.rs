//! Watching folders for changes through the system's file events (inotify,
//! FSEvents, ReadDirectoryChangesW), for the file tree and the settings.
//! Folders are watched one level deep; events come in bursts (a checkout, a
//! build), so they are gathered for `BATCH` and answered once.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::Context;
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

/// How long a burst of events is gathered before it is answered.
const BATCH: Duration = Duration::from_millis(100);

/// The handle to a running watch: [`Self::resync`] after the folders to
/// watch changed without a file event (a folder expanded). Dropping it does
/// not stop the watch; the entity going away does.
/// Its channel carries `true` for a file event, `false` for a resync.
#[derive(Clone)]
pub struct Watch(async_channel::Sender<bool>);

impl Watch {
    pub fn resync(&self) {
        let _ = self.0.try_send(false);
    }
}

/// Watches the folders `folders` names (asked again after every batch and
/// every resync) and runs `changed` after a batch of events under them.
/// A folder that does not exist yet is watched through the nearest one above
/// it that does, so its creation is seen too.
pub fn watch<T: 'static>(
    cx: &mut Context<T>,
    folders: impl Fn(&mut T, &mut Context<T>) -> Vec<PathBuf> + 'static,
    changed: impl Fn(&mut T, &mut Context<T>) + 'static,
) -> Watch {
    let (events, received) = async_channel::unbounded::<bool>();
    let resync = events.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // Reads change nothing; the rest (create, remove, rename, write) may.
        if event.is_ok_and(|e| !e.kind.is_access()) {
            let _ = events.try_send(true);
        }
    });
    let mut watcher = match watcher {
        Ok(w) => Some(w),
        Err(e) => {
            eprintln!("scroll: no file events ({e}); changes on disk show on the next reload");
            None
        }
    };
    let mut watched = BTreeSet::new();
    cx.spawn(async move |this, cx| {
        loop {
            let Ok(wanted) = this.update(cx, |this, cx| folders(this, cx)) else { return };
            if let Some(w) = &mut watcher {
                sync(w, &mut watched, wanted);
            }
            // A resync has no event to answer: just the folders again.
            let Ok(event) = received.recv().await else { return };
            if !event {
                continue;
            }
            cx.background_executor().timer(BATCH).await;
            while received.try_recv().is_ok() {}
            if this.update(cx, |this, cx| changed(this, cx)).is_err() {
                return;
            }
        }
    })
    .detach();
    Watch(resync)
}

/// Watches what is wanted and not yet watched, stops what is no longer.
fn sync(watcher: &mut RecommendedWatcher, watched: &mut BTreeSet<PathBuf>, wanted: Vec<PathBuf>) {
    let wanted: BTreeSet<PathBuf> = wanted.iter().filter_map(|p| nearest_existing(p)).collect();
    for gone in watched.difference(&wanted) {
        let _ = watcher.unwatch(gone);
    }
    for new in wanted.difference(watched) {
        if let Err(e) = watcher.watch(new, RecursiveMode::NonRecursive) {
            eprintln!("scroll: cannot watch {}: {e}", new.display());
        }
    }
    *watched = wanted;
}

fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf)
}

#[test]
fn missing_folders_are_watched_through_their_parent() {
    let dir = std::env::temp_dir().join(format!("yaat-watch-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("a")).unwrap();
    let mut watcher = notify::recommended_watcher(|_: notify::Result<notify::Event>| {}).unwrap();
    let mut watched = BTreeSet::new();
    sync(&mut watcher, &mut watched, vec![dir.join("a"), dir.join("not-yet/deeper")]);
    assert_eq!(watched, BTreeSet::from([dir.join("a"), dir.clone()]));
    // `a` no longer wanted: dropped; `not-yet` made: watched itself.
    std::fs::create_dir_all(dir.join("not-yet/deeper")).unwrap();
    sync(&mut watcher, &mut watched, vec![dir.join("not-yet/deeper")]);
    assert_eq!(watched, BTreeSet::from([dir.join("not-yet/deeper")]));
    std::fs::remove_dir_all(&dir).unwrap();
}
