//! The projects to switch to (Gitea #9): the ones opened lately, then the
//! git repos found under base folders, filtered as the user types.

use std::{
    io,
    path::{Path, PathBuf},
};

/// How many recent projects are kept.
pub const RECENT_MAX: usize = 30;
/// How deep a base folder is searched for repos.
pub const SCAN_DEPTH: usize = 3;
/// Folders never searched for repos.
const SKIP: &[&str] = &["node_modules", "target", "build", "dist", "vendor", "__pycache__"];

/// A project the switcher lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    /// The folder's name, what is matched first.
    pub name: String,
    /// Opened lately (listed first), not just found under a base folder.
    pub recent: bool,
}

/// `~/x` as the home folder's `x`; other paths as they are.
pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ if path == "~" => std::env::var_os("HOME").map_or_else(|| path.into(), PathBuf::from),
        _ => path.into(),
    }
}

/// Puts `path` first in `recent`, once, keeping at most `RECENT_MAX`.
pub fn touch(recent: &mut Vec<PathBuf>, path: &Path) {
    recent.retain(|p| p != path);
    recent.insert(0, path.to_path_buf());
    recent.truncate(RECENT_MAX);
}

/// The recent projects saved in `file`, one path per line, newest first.
pub fn load_recent(file: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(file)
        .map(|s| s.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
        .unwrap_or_default()
}

pub fn save_recent(file: &Path, recent: &[PathBuf]) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text: String = recent.iter().map(|p| format!("{}\n", p.display())).collect();
    std::fs::write(file, text)
}

/// The git repos under `root`, at most `depth` folders down. A folder
/// holding `.git` (a folder, or a file as in a worktree) is one; what is
/// inside it is not searched. Hidden folders and build output are skipped.
pub fn scan(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    scan_into(root, depth, &mut out);
    out.sort();
    out
}

fn scan_into(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if dir.join(".git").exists() {
        out.push(dir.to_path_buf());
        return;
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Not following links: a link back up would loop.
        if name.starts_with('.') || SKIP.contains(&name.as_ref()) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        scan_into(&entry.path(), depth - 1, out);
    }
}

/// Recent projects first, newest first, then the scanned ones not already
/// listed. Recent folders that no longer exist are left out.
pub fn candidates(recent: &[PathBuf], scanned: &[PathBuf]) -> Vec<Candidate> {
    let make = |path: &PathBuf, recent: bool| Candidate {
        name: path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
        path: path.clone(),
        recent,
    };
    let mut out: Vec<Candidate> = recent.iter().filter(|p| p.is_dir()).map(|p| make(p, true)).collect();
    for path in scanned {
        if !recent.contains(path) {
            out.push(make(path, false));
        }
    }
    out
}

/// The candidates matching `query`, best first: its characters in order in
/// the name, or else in the path, ignoring case. Matching the name beats
/// matching the path; then fewer gaps, then the listed order.
pub fn filter(cands: &[Candidate], query: &str) -> Vec<usize> {
    let query: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if query.is_empty() {
        return (0..cands.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let by_name = gaps(&c.name, &query);
            let by_path = || gaps(&c.path.to_string_lossy(), &query).map(|g| 10_000 + g);
            Some((by_name.or_else(by_path)?, i))
        })
        .collect();
    scored.sort();
    scored.into_iter().map(|(_, i)| i).collect()
}

/// How many characters `text` skips between the query's characters, when
/// they all appear in it in order.
fn gaps(text: &str, query: &[char]) -> Option<u32> {
    let mut at = query.iter().peekable();
    let mut gaps = 0;
    let mut started = false;
    for c in text.to_lowercase().chars() {
        let Some(&&want) = at.peek() else { break };
        if c == want {
            at.next();
            started = true;
        } else if started {
            gaps += 1;
        }
    }
    at.peek().is_none().then_some(gaps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(path: &str, recent: bool) -> Candidate {
        let path = PathBuf::from(path);
        Candidate { name: path.file_name().unwrap().to_string_lossy().into(), path, recent }
    }

    #[test]
    fn touch_moves_to_front_once() {
        let mut recent = vec![PathBuf::from("/a"), PathBuf::from("/b")];
        touch(&mut recent, Path::new("/b"));
        assert_eq!(recent, [PathBuf::from("/b"), PathBuf::from("/a")]);
        for i in 0..40 {
            touch(&mut recent, Path::new(&format!("/p{i}")));
        }
        assert_eq!(recent.len(), RECENT_MAX);
        assert_eq!(recent[0], PathBuf::from("/p39"));
    }

    #[test]
    fn scan_finds_repos_but_not_inside_them() {
        let root = std::env::temp_dir().join(format!("yaat-projects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["a/.git", "a/sub/.git", "group/b/.git", "node_modules/c/.git", ".hidden/d/.git", "deep/1/2/3/e/.git"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        // A worktree's `.git` is a file.
        std::fs::create_dir_all(root.join("wt")).unwrap();
        std::fs::write(root.join("wt/.git"), "gitdir: elsewhere").unwrap();
        let found = scan(&root, SCAN_DEPTH);
        assert_eq!(found, [root.join("a"), root.join("group/b"), root.join("wt")]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn recent_first_then_scanned_without_repeats() {
        let dir = std::env::temp_dir();
        let recent = [dir.clone(), PathBuf::from("/no/such/folder")];
        let scanned = [PathBuf::from("/r/x"), dir.clone()];
        let c = candidates(&recent, &scanned);
        assert_eq!(c.iter().map(|c| (c.path.clone(), c.recent)).collect::<Vec<_>>(), [(dir, true), ("/r/x".into(), false)]);
    }

    #[test]
    fn filter_prefers_names_and_tight_matches() {
        let c = [cand("/r/yaat", true), cand("/r/ormi/web", false), cand("/r/your-app-tool", false), cand("/r/stele", false)];
        assert_eq!(filter(&c, ""), [0, 1, 2, 3]);
        // "yaat" in a name, tight first; in a path only, last.
        assert_eq!(filter(&c, "yaat"), [0]);
        assert_eq!(filter(&c, "YAT"), [0, 2]);
        assert_eq!(filter(&c, "ormi"), [1]);
        assert_eq!(filter(&c, "orweb"), [1]);
        assert!(filter(&c, "zzz").is_empty());
    }
}
