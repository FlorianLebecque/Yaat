//! Project files on disk.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Lists a folder: folders first, then files, each sorted by name.
/// Hidden entries and `target` are left out.
pub fn list_dir(dir: &Path) -> Vec<Entry> {
    let mut entries: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "target" {
                return None;
            }
            let path = e.path();
            Some(Entry { is_dir: path.is_dir(), name, path })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_first_hidden_skipped() {
        let dir = std::env::temp_dir().join(format!("scroll-list-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["b_dir", "a_dir", ".hidden", "target"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["z.rs", "a.rs"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let names: Vec<_> = list_dir(&dir).into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a_dir", "b_dir", "a.rs", "z.rs"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
