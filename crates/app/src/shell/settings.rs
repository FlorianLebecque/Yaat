//! Settings files on disk: where they live, a template for new ones, and
//! watching them so edits apply live
//! (Stele: project/yaat/architecture/registries-commands-menus-settings).

use std::{
    path::{Path, PathBuf},
    cell::RefCell,
    time::SystemTime,
};

use gpui::{BorrowAppContext as _, Context};
use yaat_core::settings::Source;

use crate::{shell::appearance, shell::registry::Registry, shell::themes, shell::workspace::Workspace};

/// `$XDG_CONFIG_HOME/yaat/settings.json`, else `~/.config/yaat/settings.json`.
pub fn user_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("yaat/settings.json"))
}

pub fn project_path(root: &Path) -> PathBuf {
    root.join(".yaat/settings.json")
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
        Source::User => "every project. A project's .yaat/settings.json wins over this file",
        Source::Project => "this project, over your user settings",
    };
    let mut text = format!(
        "// Yaat settings for {scope}.\n\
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

/// What the settings watch last saw of each file it follows.
struct Seen {
    files: Vec<(Source, PathBuf, Option<SystemTime>)>,
    /// The selected theme's user file (or where one would override a shipped
    /// theme; shipped files are embedded and never change), and its time.
    theme_file: (Option<PathBuf>, Option<SystemTime>),
    /// The themes folder's time, which changes when theme files come and go.
    themes_dir: Option<SystemTime>,
}

/// Loads the project file now, then reloads either settings file when the
/// system reports a change in its folder; every window redraws with the new
/// values. The selected theme file and the themes folder are followed too:
/// an edit to the theme crossfades to it, a theme file added shows in the
/// settings.
pub fn watch(root: &Path, cx: &mut Context<Workspace>) {
    let files: Vec<(Source, PathBuf)> = user_path()
        .map(|p| (Source::User, p))
        .into_iter()
        .chain([(Source::Project, project_path(root))])
        .collect();
    let project = project_path(root);
    let text = std::fs::read_to_string(&project).ok();
    cx.update_global::<Registry, _>(|r, _| r.load_settings(Source::Project, text.as_deref()));

    // The theme files live in the themes folder; the settings files in
    // theirs. A folder not made yet is watched through the one above it.
    let folders: Vec<PathBuf> = files
        .iter()
        .filter_map(|(_, p)| p.parent().map(Path::to_path_buf))
        .chain(themes::dir())
        .collect();
    // The user file was read at start; the project file just now.
    let seen = RefCell::new(Seen {
        files: files.into_iter().map(|(source, p)| (source, p.clone(), modified(&p))).collect(),
        theme_file: (None, None),
        themes_dir: themes::dir().as_deref().and_then(modified),
    });
    crate::shell::watch::watch(cx, move |_, _| folders.clone(), move |this, cx| reload(&mut seen.borrow_mut(), this, cx));
}

/// Reloads what changed since `seen`.
fn reload(seen: &mut Seen, this: &mut Workspace, cx: &mut Context<Workspace>) {
    let file = appearance::theme_file(cx);
    let file_now = file.as_deref().and_then(modified);
    let dir_now = themes::dir().as_deref().and_then(modified);
    // A newly selected file was read when it was selected.
    let edited = file == seen.theme_file.0 && file_now != seen.theme_file.1;
    let listed = dir_now != seen.themes_dir;
    seen.theme_file = (file, file_now);
    seen.themes_dir = dir_now;
    if edited || listed {
        if appearance::reapply(cx) {
            this.settings_changed(Source::User, cx);
        }
        cx.refresh_windows();
    }
    for (source, path, last) in &mut seen.files {
        let now = modified(path);
        if now == *last {
            continue;
        }
        *last = now;
        let text = std::fs::read_to_string(&*path).ok();
        // Yaat wrote it itself (the theme switch) and loaded it already.
        if cx.global::<Registry>().layer_text(*source) == text.as_deref() {
            continue;
        }
        cx.update_global::<Registry, _>(|r, _| r.load_settings(*source, text.as_deref()));
        // First, so the theme file's problems are current when the workspace
        // lists them.
        appearance::reapply(cx);
        this.settings_changed(*source, cx);
        cx.refresh_windows();
    }
}
