//! Yaat's LikeC4 pipeline (Stele: project/yaat/architecture/c4-diagrams):
//! parse `.c4` files, compute views, lay them out with Graphviz. No GPUI.

pub mod describe;
pub mod layout;
pub mod lexer;
pub mod model;
pub mod parse;
pub mod rename;
#[cfg(feature = "tools")]
pub mod tools;
pub mod view;

use std::path::{Path, PathBuf};

pub use model::Model;

/// The LikeC4 workspace a `.c4` file belongs to: the nearest folder above it
/// holding a `likec4.config.json`, else the topmost folder of the unbroken
/// chain of folders above it that hold `.c4` files.
pub fn workspace_of(file: &Path) -> PathBuf {
    let start = if file.is_dir() { file } else { file.parent().unwrap_or(file) };
    for dir in start.ancestors() {
        if ["likec4.config.json", "likec4.config.json5", ".likec4rc"].iter().any(|n| dir.join(n).is_file()) {
            return dir.to_path_buf();
        }
    }
    let mut top = start.to_path_buf();
    for dir in start.ancestors().skip(1) {
        if !holds_c4(dir) {
            break;
        }
        top = dir.to_path_buf();
    }
    top
}

fn holds_c4(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| entries.flatten().any(|e| is_c4(&e.path())))
}

fn is_c4(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "c4" || e == "likec4") && path.is_file()
}

/// Every `.c4` file under `dir`, sorted, skipping hidden folders and
/// `node_modules`.
pub fn sources(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(dir, &mut out, &mut Vec::new());
    out.sort();
    out
}

/// Every folder [`sources`] looks in, `dir` first: where a new source would
/// be found.
pub fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    walk(dir, &mut Vec::new(), &mut folders);
    folders
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, folders: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    folders.push(dir.to_path_buf());
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if p.is_dir() {
            if !name.starts_with('.') && name != "node_modules" {
                walk(&p, out, folders);
            }
        } else if is_c4(&p) {
            out.push(p);
        }
    }
}

/// Parses every source of the workspace at `dir` into one model. Files that
/// cannot be read are reported as problems.
pub fn load(dir: &Path) -> Model {
    let mut unreadable = Vec::new();
    let files: Vec<_> = sources(dir)
        .into_iter()
        .filter_map(|p| match std::fs::read_to_string(&p) {
            Ok(text) => Some((p, parse::parse(&text))),
            Err(e) => {
                unreadable.push(format!("{}: {e}", p.display()));
                None
            }
        })
        .collect();
    let mut model = Model::build(files);
    for message in unreadable {
        model.problems.push(model::Problem { source: model::Source::default(), message });
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yaat-c4-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn workspace_is_the_top_of_the_c4_folder_chain() {
        let root = temp("chain");
        let model = root.join("arch");
        std::fs::create_dir_all(model.join("views/c2")).unwrap();
        std::fs::write(model.join("model.c4"), "model { a = x }").unwrap();
        std::fs::write(model.join("views/c2/v.c4"), "views { view v { include a } }").unwrap();
        // The folder holding the views has no .c4 of its own: the chain
        // is broken there, so a view file alone finds only its folder.
        assert_eq!(workspace_of(&model.join("views/c2/v.c4")), model.join("views/c2"));
        assert_eq!(workspace_of(&model.join("model.c4")), model);
        std::fs::write(model.join("views/index.c4"), "").unwrap();
        assert_eq!(workspace_of(&model.join("views/c2/v.c4")), model);
        std::fs::write(root.join("likec4.config.json"), "{}").unwrap();
        assert_eq!(workspace_of(&model.join("views/c2/v.c4")), root);

        let m = load(&root);
        assert_eq!(m.files.len(), 3);
        assert!(m.problems.is_empty(), "{:?}", m.problems);
        assert!(m.view("v").is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
