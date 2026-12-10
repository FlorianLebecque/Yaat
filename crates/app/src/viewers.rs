//! Viewer tabs: non-text views of a file (Stele: project/yaat/architecture/
//! viewer-tabs). Modules register a viewer for file extensions; the workspace
//! opens a file in its default viewer, else the text editor, and offers the
//! others under Open With.
//!
//! The viewers themselves are below: C4 diagrams, images, PDFs and the
//! Markdown preview.

pub mod c4;
pub mod image;
pub mod markdown;
pub mod pdf;

use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{AnyView, App, Entity, SharedString};
use yaat_ui::Theme;

use crate::editor::buffers::FileBuffer;

/// Names a tab.
pub type SetTitle = Rc<dyn Fn(SharedString, &mut App)>;

/// What a viewer gets from the workspace that hosts it.
#[derive(Clone)]
pub struct ViewerHost {
    /// The file the tab shows, absolute.
    pub path: PathBuf,
    pub theme: Theme,
    /// Names the tab; until called, the tab shows the file name.
    pub set_title: SetTitle,
    /// The file's open buffer, shared with its editor tabs, loaded on first
    /// call. For a viewer that follows unsaved edits (a Markdown preview);
    /// others read the file themselves. Not from the viewer's constructor:
    /// the workspace is busy building the tab then, so defer the call.
    pub buffer: Rc<dyn Fn(&mut App) -> Option<Entity<FileBuffer>>>,
}

impl ViewerHost {
    pub fn set_title(&self, title: impl Into<SharedString>, cx: &mut App) {
        (self.set_title)(title.into(), cx)
    }

    pub fn buffer(&self, cx: &mut App) -> Option<Entity<FileBuffer>> {
        (self.buffer)(cx)
    }
}

pub type Build = Rc<dyn Fn(ViewerHost, &mut App) -> AnyView>;

pub struct Viewer {
    pub id: SharedString,
    /// Without the dot, lower case.
    pub extensions: Vec<String>,
    /// Opening one of these files picks this viewer over the text editor.
    pub default: bool,
    pub build: Build,
}

impl Viewer {
    pub fn opens(&self, path: &Path) -> bool {
        extension(path).is_some_and(|ext| self.extensions.iter().any(|e| *e == ext))
    }

    /// The command that opens the target file in this viewer.
    pub fn command_id(&self) -> String {
        format!("viewer.open.{}", self.id)
    }

    /// The `when` condition true for the files it opens.
    pub fn condition(&self) -> String {
        let exts: Vec<String> = self.extensions.iter().map(|e| format!("resource.ext == '{e}'")).collect();
        format!("resource.path && !resource.is_dir && ({})", exts.join(" || "))
    }
}

pub fn extension(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase())
}

/// The viewer a file opens in by default, among `viewers`: the first default
/// one for its extension.
pub fn default_for<'a>(viewers: impl IntoIterator<Item = &'a Viewer>, path: &Path) -> Option<&'a Viewer> {
    viewers.into_iter().find(|v| v.default && v.opens(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewer(id: &str, exts: &[&str], default: bool) -> Viewer {
        Viewer {
            id: id.to_string().into(),
            extensions: exts.iter().map(|e| e.to_string()).collect(),
            default,
            build: Rc::new(|_, _| unreachable!()),
        }
    }

    #[test]
    fn opens_by_extension_ignoring_case() {
        let v = viewer("c4", &["c4"], false);
        assert!(v.opens(Path::new("a/model.c4")));
        assert!(v.opens(Path::new("a/MODEL.C4")));
        assert!(!v.opens(Path::new("a/model.rs")));
        assert!(!v.opens(Path::new("a/c4")));
    }

    #[test]
    fn default_viewer_only_when_marked_default() {
        let viewers = [viewer("c4", &["c4"], false), viewer("image", &["png", "jpg"], true)];
        assert!(default_for(&viewers, Path::new("x.c4")).is_none());
        assert_eq!(default_for(&viewers, Path::new("x.png")).unwrap().id, "image");
    }

    #[test]
    fn condition_names_every_extension() {
        let v = viewer("image", &["png", "jpg"], true);
        assert_eq!(
            v.condition(),
            "resource.path && !resource.is_dir && (resource.ext == 'png' || resource.ext == 'jpg')"
        );
        assert!(yaat_core::settings::when::When::parse(&v.condition()).is_ok());
    }
}
