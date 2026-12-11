//! Claude Code's memory of a project: `memory/` beside its sessions, an
//! index (`MEMORY.md`) and one Markdown file per memory. Claude writes
//! there on its own; Yaat shows the folder so the user sees what was kept.

use std::path::{Path, PathBuf};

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

#[cfg(test)]
mod tests {
    use super::*;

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
