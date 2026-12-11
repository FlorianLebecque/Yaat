//! Claude Code's memory of a project: `memory/` beside its sessions, an
//! index (`MEMORY.md`) and one Markdown file per fact, each opening with a
//! front matter block (`name`, `description`, and `type` at the top or
//! under `metadata:`). Claude writes there on its own; Yaat lists it so the
//! user sees what was kept.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The index Claude keeps of its memories.
pub const INDEX: &str = "MEMORY.md";

/// One memory file.
#[derive(Clone, Debug, PartialEq)]
pub struct Memory {
    pub path: PathBuf,
    /// Its `name`, else the file's stem.
    pub name: String,
    pub description: Option<String>,
    /// `user`, `feedback`, `project` or `reference`, as Claude typed it.
    pub kind: Option<String>,
    pub modified: SystemTime,
}

/// The memory folder of the project at `cwd` (it may not exist yet).
pub fn dir(cwd: &Path) -> Option<PathBuf> {
    Some(super::history::dir(cwd)?.join("memory"))
}

/// Whether `path` is a file in some project's Claude memory.
pub fn is_memory(path: &Path) -> bool {
    super::history::projects_dir().is_some_and(|projects| in_memory(path, &projects))
}

/// Whether `path` is `<projects>/<project>/memory/<file>`, exactly: an
/// agent's write elsewhere must not pass for a memory.
fn in_memory(path: &Path, projects: &Path) -> bool {
    use std::path::Component;
    let Ok(rest) = path.strip_prefix(projects) else { return false };
    let parts: Vec<_> = rest.components().collect();
    matches!(parts.as_slice(), [Component::Normal(_), Component::Normal(m), Component::Normal(_)] if *m == "memory")
}

/// The project's memories, newest first, the index left out.
pub fn list(cwd: &Path) -> Vec<Memory> {
    let Some(dir) = dir(cwd) else { return Vec::new() };
    let mut all: Vec<Memory> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && !p.ends_with(INDEX))
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            Some(read(path, &text, modified))
        })
        .collect();
    all.sort_by_key(|m| std::cmp::Reverse(m.modified));
    all
}

/// A memory from its file's text.
fn read(path: PathBuf, text: &str, modified: SystemTime) -> Memory {
    let (mut name, mut description, mut kind) = (None, None, None);
    let mut lines = text.lines();
    if lines.next().is_some_and(|l| l.trim() == "---") {
        for l in lines.take_while(|l| l.trim() != "---") {
            let Some((key, value)) = l.trim().split_once(':') else { continue };
            let value = value.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
            let slot = match key.trim() {
                "name" => &mut name,
                "description" => &mut description,
                "type" => &mut kind,
                _ => continue,
            };
            if !value.is_empty() {
                *slot = Some(value);
            }
        }
    }
    let name = name.unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    Memory { path, name, description, kind, modified }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn front_matter_top_level_or_under_metadata() {
        let at = SystemTime::UNIX_EPOCH;
        let m = read(
            "/m/a.md".into(),
            "---\nname: tabs\ndescription: \"Use tabs: always\"\nmetadata:\n  type: feedback\n---\nBody: no\n",
            at,
        );
        assert_eq!((m.name.as_str(), m.description.as_deref(), m.kind.as_deref()), ("tabs", Some("Use tabs: always"), Some("feedback")));
        let m = read("/m/plain-note.md".into(), "Just text\nname: not front matter\n", at);
        assert_eq!((m.name.as_str(), m.description, m.kind), ("plain-note", None, None));
    }

    #[test]
    fn memory_paths() {
        let projects = Path::new("/h/.claude/projects");
        assert!(in_memory(Path::new("/h/.claude/projects/-p/memory/x.md"), projects));
        // Alike in shape, but not Claude's: shown as the write it is.
        assert!(!in_memory(Path::new("/h/code/projects/app/memory/run.rs"), projects));
        assert!(!in_memory(Path::new("/h/.claude/projects/-p/memory/../../../../code/x.rs"), projects));
        assert!(!in_memory(Path::new("/h/.claude/projects/-p/memory/sub/x.md"), projects));
        assert!(!in_memory(Path::new("/h/.claude/projects/-p/x.md"), projects));
    }
}
