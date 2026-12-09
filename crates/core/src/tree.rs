//! The file tree's model: which folders are expanded, and the flat list of
//! visible rows that the view draws. Folders are read lazily, on first expand,
//! listed folders first and without what `ListOptions` leaves out.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// What a folder listing leaves out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListOptions {
    /// Show names starting with a dot.
    pub show_hidden: bool,
    /// Names never shown.
    pub exclude: Vec<String>,
}

impl Default for ListOptions {
    fn default() -> Self {
        Self { show_hidden: false, exclude: vec!["target".into(), "node_modules".into()] }
    }
}

/// Lists a folder: folders first, then files, each sorted by name, without
/// what `options` leaves out.
pub fn list_dir(dir: &Path, options: &ListOptions) -> Vec<Entry> {
    let mut entries: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if (!options.show_hidden && name.starts_with('.')) || options.exclude.contains(&name) {
                return None;
            }
            let path = e.path();
            Some(Entry { is_dir: path.is_dir(), name, path })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries
}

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
    /// Each folder read, with its modified time when read: a folder's time
    /// changes when entries are added, removed or renamed in it.
    children: HashMap<PathBuf, (Option<SystemTime>, Vec<Entry>)>,
    rows: Vec<Row>,
    options: ListOptions,
    /// Counts rebuilds, so a watcher knows when [`Self::folders`] may have changed.
    generation: u64,
}

impl FileTree {
    pub fn new(root: PathBuf) -> Self {
        let mut tree = Self { root, expanded: BTreeSet::new(), children: HashMap::new(), rows: Vec::new(), options: ListOptions::default(), generation: 0 };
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

    /// Expands every folder between the root and `path`, so its row shows.
    /// Returns that row's index, or None when `path` is not under the root
    /// or is left out of listings.
    pub fn reveal(&mut self, path: &Path) -> Option<usize> {
        let relative = path.strip_prefix(&self.root).ok()?;
        let mut dir = self.root.clone();
        let mut changed = false;
        let parts: Vec<_> = relative.components().collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            dir.push(part);
            changed |= self.expanded.insert(dir.clone());
        }
        if changed {
            self.rebuild();
        }
        self.rows.iter().position(|r| r.entry.path == path)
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

    /// The folders read: the ones whose changes show in the rows.
    pub fn folders(&self) -> impl Iterator<Item = &Path> {
        self.children.keys().map(PathBuf::as_path)
    }

    /// Changes whenever the rows are rebuilt.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Re-reads the folders whose modified time changed since they were
    /// read (something was created, renamed or deleted in them, by Yaat or
    /// anything else). Returns whether any did.
    pub fn refresh_changed(&mut self) -> bool {
        let before = self.children.len();
        self.children.retain(|dir, (seen, _)| modified(dir) == *seen);
        let changed = self.children.len() != before;
        if changed {
            self.rebuild();
        }
        changed
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.push_children(&root, 0, &mut rows);
        self.rows = rows;
        self.generation += 1;
    }

    fn push_children(&mut self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        let entries = self
            .children
            .entry(dir.to_path_buf())
            .or_insert_with(|| (modified(dir), list_dir(dir, &self.options)))
            .1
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

fn modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("yaat-tree-{}", std::process::id()));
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

        // Revealing a file opens the folders above it and finds its row.
        let mut revealing = FileTree::new(root.clone());
        assert_eq!(revealing.reveal(&root.join("src/inner/deep.rs")), Some(2));
        assert_eq!(revealing.rows().len(), 5);
        assert_eq!(revealing.reveal(&root.join("elsewhere")), None);
        assert_eq!(revealing.reveal(Path::new("/not/under/root")), None);

        let mut restored = FileTree::new(root.clone());
        restored.set_expanded([Path::new("src"), Path::new("src/inner"), Path::new("gone")]);
        assert_eq!(restored.rows().len(), 5);

        // Changes on disk show once polled; nothing changed, nothing re-read.
        assert!(!restored.refresh_changed());
        std::fs::write(root.join("src/inner/new.rs"), "").unwrap();
        std::fs::remove_file(root.join("src/lib.rs")).unwrap();
        assert!(restored.refresh_changed());
        assert_eq!(
            names(&restored),
            [(0, "src".into()), (1, "inner".into()), (2, "deep.rs".into()), (2, "new.rs".into()), (0, "Cargo.toml".into())]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn folders_first_hidden_skipped() {
        let dir = std::env::temp_dir().join(format!("yaat-list-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["b_dir", "a_dir", ".hidden", "target"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["z.rs", "a.rs"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let names: Vec<_> = list_dir(&dir, &ListOptions::default()).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a_dir", "b_dir", "a.rs", "z.rs"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
