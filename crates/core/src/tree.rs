//! The file tree's model: which folders are expanded, and the flat list of
//! visible rows that the view draws. Folders are read lazily, on first expand.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use crate::project::{Entry, ListOptions, list_dir};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub entry: Entry,
    /// 0 for the root's children.
    pub depth: usize,
    pub expanded: bool,
}

#[derive(Debug)]
pub struct FileTree {
    root: PathBuf,
    expanded: BTreeSet<PathBuf>,
    children: HashMap<PathBuf, Vec<Entry>>,
    rows: Vec<Row>,
    options: ListOptions,
}

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        let mut tree = Self { root, expanded: BTreeSet::new(), children: HashMap::new(), rows: Vec::new(), options: ListOptions::default() };
        tree.rebuild();
        tree
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Expanded folders, relative to the root, for saving the layout.
    pub fn expanded(&self) -> impl Iterator<Item = &Path> {
        self.expanded.iter().filter_map(|p| p.strip_prefix(&self.root).ok())
    }

    /// Restores expanded folders saved by [`Self::expanded`]. Folders that no
    /// longer exist are dropped.
    pub fn set_expanded<'a>(&mut self, relative: impl IntoIterator<Item = &'a Path>) {
        self.expanded = relative
            .into_iter()
            .map(|p| self.root.join(p))
            .filter(|p| p.is_dir())
            .collect();
        self.rebuild();
    }

    pub fn toggle(&mut self, dir: &Path) {
        if !self.expanded.remove(dir) {
            self.expanded.insert(dir.to_path_buf());
        }
        self.rebuild();
    }

    /// Changes what listings leave out; re-reads the folders if it changed.
    pub fn set_options(&mut self, options: ListOptions) {
        if self.options != options {
            self.options = options;
            self.refresh();
        }
    }

    /// Re-reads every folder from disk, keeping what is expanded.
    pub fn refresh(&mut self) {
        self.children.clear();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.push_children(&root, 0, &mut rows);
        self.rows = rows;
    }

    fn push_children(&mut self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        let entries = self
            .children
            .entry(dir.to_path_buf())
            .or_insert_with(|| list_dir(dir, &self.options))
            .clone();
        for entry in entries {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            let path = entry.path.clone();
            rows.push(Row { entry, depth, expanded });
            if expanded {
                self.push_children(&path, depth + 1, rows);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("scroll-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/inner")).unwrap();
        std::fs::write(dir.join("src/inner/deep.rs"), "").unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        dir
    }

    fn names(tree: &FileTree) -> Vec<(usize, String)> {
        tree.rows().iter().map(|r| (r.depth, r.entry.name.clone())).collect()
    }

    #[test]
    fn expand_collapse_and_restore() {
        let root = fixture();
        let mut tree = FileTree::new(root.clone());
        assert_eq!(names(&tree), [(0, "src".into()), (0, "Cargo.toml".into())]);

        tree.toggle(&root.join("src"));
        tree.toggle(&root.join("src/inner"));
        assert_eq!(
            names(&tree),
            [
                (0, "src".into()),
                (1, "inner".into()),
                (2, "deep.rs".into()),
                (1, "lib.rs".into()),
                (0, "Cargo.toml".into()),
            ]
        );

        // Collapsing a parent hides its subtree but remembers it.
        tree.toggle(&root.join("src"));
        assert_eq!(tree.rows().len(), 2);
        let saved: Vec<PathBuf> = tree.expanded().map(Path::to_path_buf).collect();
        assert_eq!(saved, [PathBuf::from("src/inner")]);

        let mut restored = FileTree::new(root.clone());
        restored.set_expanded([Path::new("src"), Path::new("src/inner"), Path::new("gone")]);
        assert_eq!(restored.rows().len(), 5);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
