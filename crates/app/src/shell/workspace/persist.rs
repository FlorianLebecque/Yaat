//! Saving and loading the layout: each project's own in the state folder,
//! and the docks' arrangement every project shares.

use std::path::{Path, PathBuf};

use crate::shell::{layout::Layout, registry::Registry};

/// Layouts are saved per project under `$XDG_STATE_HOME/yaat/layouts`,
/// outside the project so they never show up in its git status.
/// Yaat's state folder (`$XDG_STATE_HOME/yaat`).
pub(crate) fn state_dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("yaat"))
}

fn layout_path(root: &Path) -> Option<PathBuf> {
    let name = root.to_string_lossy().replace('/', "%");
    Some(state_dir()?.join("layouts").join(format!("{name}.json")))
}

/// Where the docks' arrangement every project shares is kept.
fn shared_docks_path() -> Option<PathBuf> {
    Some(state_dir()?.join("docks.json"))
}

/// The project's layout, its docks arranged as every project shares them.
pub(super) fn load_layout(root: &Path, registry: &Registry) -> Layout {
    let saved = layout_path(root)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|json| serde_json::from_str::<Layout>(&json).ok());
    let mut layout = match saved {
        Some(mut layout) => {
            layout.sanitize(root, &|k| registry.shown_file(k).is_some());
            layout
        }
        None => Layout::default(),
    };
    let shared = shared_docks_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|json| serde_json::from_str::<crate::shell::layout::SharedDocks>(&json).ok());
    if let Some(shared) = shared {
        layout.apply_shared_docks(&shared, &|k| registry.is_panel(k));
    }
    layout
}

pub(super) fn save_layout(root: &Path, layout: &Layout, registry: &Registry) {
    let Some(path) = layout_path(root) else { return };
    let result = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|_| std::fs::write(&path, serde_json::to_string_pretty(layout).unwrap_or_default()));
    if let Err(e) = result {
        eprintln!("scroll: cannot save layout to {}: {e}", path.display());
    }
    // The docks' arrangement, for every project.
    if let Some(path) = shared_docks_path()
        && let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&layout.shared_docks(&|k| registry.is_panel(k))).unwrap_or_default())
    {
        eprintln!("yaat: cannot save the docks to {}: {e}", path.display());
    }
}
