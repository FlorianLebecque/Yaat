//! Settings files on disk: where they live, a template for new ones, and
//! watching them so edits apply live
//! (Stele: project/scroll/architecture/registries-commands-menus-settings).

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use gpui::{BorrowAppContext as _, Context};
use scroll_core::settings::Source;

use crate::{registry::Registry, workspace::Workspace};

/// How often the files are checked for changes.
const POLL: Duration = Duration::from_millis(500);

/// `$XDG_CONFIG_HOME/scroll/settings.json`, else `~/.config/scroll/settings.json`.
pub fn user_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("scroll/settings.json"))
}

pub fn project_path(root: &Path) -> PathBuf {
    root.join(".scroll/settings.json")
}

/// Creates a settings file that lists every setting, commented out with its
/// default, if there is none yet.
pub fn ensure_file(path: &Path, source: Source, registry: &Registry) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let scope = match source {
        Source::User => "every project. A project's .scroll/settings.json wins over this file",
        Source::Project => "this project, over your user settings",
    };
    let mut text = format!(
        "// Scroll settings for {scope}.\n\
         // \"[language]\" sections win over plain ones, e.g. \"[rust]\": {{ \"editor\": {{ \"font_size\": 13 }} }}.\n\
         // Uncomment what you change. Saved changes apply at once.\n{{\n"
    );
    for (ns, defaults) in registry.settings.defaults() {
        let json = serde_json::to_string_pretty(defaults).unwrap_or_default();
        let body = json.lines().map(|l| format!("  // {l}")).collect::<Vec<_>>().join("\n");
        text.push_str(&format!("  // \"{ns}\":\n{body},\n"));
    }
    text.push_str("}\n");
    std::fs::write(path, text)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Loads the project file now, then checks both files for changes every
/// POLL and reloads what changed; every window redraws with the new values.
pub fn watch(root: &Path, cx: &mut Context<Workspace>) {
    let files: Vec<(Source, PathBuf)> = user_path()
        .map(|p| (Source::User, p))
        .into_iter()
        .chain([(Source::Project, project_path(root))])
        .collect();
    // The user file was read at start; the project file is read here.
    let mut seen: Vec<Option<SystemTime>> = files.iter().map(|(_, p)| modified(p)).collect();
    let project = project_path(root);
    let text = std::fs::read_to_string(&project).ok();
    cx.update_global::<Registry, _>(|r, _| r.load_settings(Source::Project, text.as_deref()));

    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(POLL).await;
            for (i, (source, path)) in files.iter().enumerate() {
                let now = modified(path);
                if now == seen[i] {
                    continue;
                }
                seen[i] = now;
                let text = std::fs::read_to_string(path).ok();
                // Scroll wrote it itself (the theme switch) and loaded it already.
                let known = this.update(cx, |_, cx| cx.global::<Registry>().layer_text(*source) == text.as_deref());
                if known.unwrap_or(false) {
                    continue;
                }
                let alive = this
                    .update(cx, |this, cx| {
                        cx.update_global::<Registry, _>(|r, _| r.load_settings(*source, text.as_deref()));
                        this.settings_changed(*source, cx);
                        cx.refresh_windows();
                    })
                    .is_ok();
                if !alive {
                    return;
                }
            }
        }
    })
    .detach();
}
