//! The projects to switch to (Gitea #9): the ones opened lately, then the
//! projects found under base folders (`detect` says what makes one, as a
//! tree of the folders holding them), filtered as the user types.

pub mod detect;
pub mod metadata;
pub mod tags;

use std::{
    cmp::Ordering,
    io,
    path::{Path, PathBuf},
};

use detect::{Detector, Entry, EntryKind, Exclude};
use metadata::Metadata;

/// How many recent projects are kept.
pub const RECENT_MAX: usize = 30;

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

/// What to search for projects, from the `projects` settings.
#[derive(Debug, Default)]
pub struct ScanOptions {
    /// Base folders, `~` expanded.
    pub roots: Vec<PathBuf>,
    /// How many folders down a base folder is searched.
    pub max_depth: usize,
    pub exclude: Exclude,
    /// Search folders whose name starts with a dot.
    pub show_hidden: bool,
    /// Highest priority first.
    pub detectors: Vec<Detector>,
}

/// A project type a folder matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
    pub id: String,
    pub name: String,
    pub icon: String,
}

/// A base folder, a folder holding projects, or a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub path: PathBuf,
    /// A project's types, the one giving its icon first; empty for a folder.
    pub kinds: Vec<Kind>,
    pub metadata: Metadata,
    /// A folder's folders and projects: folders first, then projects by
    /// type, then by name.
    pub children: Vec<Node>,
}

impl Node {
    pub fn is_project(&self) -> bool {
        !self.kinds.is_empty()
    }
}

/// The projects under the base folders, as a tree mirroring the folders.
/// A folder a rule matches is a project, not searched inside; another is
/// kept when it holds a project. Each base folder is a top node; one
/// reached twice (overlapping or linked) shows once. Links to folders are
/// followed, unless they lead back up.
pub fn scan(options: &ScanOptions) -> Vec<Node> {
    let mut seen = Vec::new();
    let mut out: Vec<Node> = Vec::new();
    for root in &options.roots {
        let Ok(real) = root.canonicalize() else { continue };
        if seen.contains(&real) {
            continue;
        }
        seen.push(real.clone());
        if let Some(node) = scan_dir(root, &real, 0, options) {
            out.push(node);
        }
    }
    out
}

fn scan_dir(dir: &Path, real: &Path, depth: usize, options: &ScanOptions) -> Option<Node> {
    let entries = list(dir)?;
    if let Some(project) = detect(dir, &entries, &options.detectors) {
        return Some(project);
    }
    if depth >= options.max_depth {
        return None;
    }
    let mut children: Vec<Node> = entries
        .iter()
        .filter(|e| e.kind != EntryKind::File && (options.show_hidden || !e.name.starts_with('.')))
        .filter_map(|e| {
            let path = dir.join(&e.name);
            if options.exclude.matches(&path, &e.name) {
                return None;
            }
            let child_real = match e.kind {
                EntryKind::Dir => real.join(&e.name),
                // A link: followed to a folder that is not this one or above it.
                _ => {
                    let target = path.canonicalize().ok().filter(|t| t.is_dir())?;
                    if real.starts_with(&target) {
                        return None;
                    }
                    target
                }
            };
            scan_dir(&path, &child_real, depth + 1, options)
        })
        .collect();
    if children.is_empty() {
        return None;
    }
    children.sort_by(|a, b| rank(a, options).cmp(&rank(b, options)).then_with(|| natural(&a.name, &b.name)));
    Some(Node { name: name_of(dir), path: dir.to_path_buf(), kinds: Vec::new(), metadata: Metadata::default(), children })
}

/// Folders first, then projects in the order of their main type's rule.
fn rank(node: &Node, options: &ScanOptions) -> isize {
    match node.kinds.first() {
        Some(kind) => options.detectors.iter().position(|d| d.id == kind.id).map_or(isize::MAX, |i| i as isize),
        None => -1,
    }
}

/// `dir` as a project, when a rule (not only supplementary ones) matches
/// it: its types and metadata.
pub fn inspect(dir: &Path, detectors: &[Detector]) -> Option<Node> {
    detect(dir, &list(dir)?, detectors)
}

fn detect(dir: &Path, entries: &[Entry], detectors: &[Detector]) -> Option<Node> {
    let matched: Vec<&Detector> = detectors.iter().filter(|d| d.matches(entries)).collect();
    let primary = *matched.iter().find(|d| !d.supplementary)?;
    let ordered = std::iter::once(primary).chain(matched.iter().copied().filter(|d| !std::ptr::eq(*d, primary)));
    let kinds: Vec<Kind> =
        ordered.map(|d| Kind { id: d.id.clone(), name: d.name.clone(), icon: d.icon.clone() }).collect();
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let ids: Vec<&str> = kinds.iter().map(|k| k.id.as_str()).collect();
    let metadata = metadata::extract(dir, &names, &ids);
    Some(Node { name: name_of(dir), path: dir.to_path_buf(), kinds, metadata, children: Vec::new() })
}

fn list(dir: &Path) -> Option<Vec<Entry>> {
    let entries = std::fs::read_dir(dir).ok()?;
    Some(
        entries
            .flatten()
            .filter_map(|e| {
                let t = e.file_type().ok()?;
                let kind = if t.is_symlink() {
                    EntryKind::Link
                } else if t.is_dir() {
                    EntryKind::Dir
                } else {
                    EntryKind::File
                };
                Some(Entry { name: e.file_name().to_string_lossy().into_owned(), kind })
            })
            .collect(),
    )
}

fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Every project of a tree, depth first.
pub fn flatten(nodes: &[Node]) -> Vec<&Node> {
    let mut out = Vec::new();
    for node in nodes {
        if node.is_project() {
            out.push(node);
        } else {
            out.extend(flatten(&node.children));
        }
    }
    out
}

/// Compares names as people sort them: ignoring case, numbers by value
/// ("v2" before "v10").
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s
                };
                let (x, y) = (number(&mut a), number(&mut b));
                let (tx, ty) = (x.trim_start_matches('0'), y.trim_start_matches('0'));
                let ord = tx.len().cmp(&ty.len()).then_with(|| tx.cmp(ty));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                a.next();
                b.next();
            }
        }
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

    fn options(root: &Path) -> ScanOptions {
        ScanOptions {
            roots: vec![root.to_path_buf(), root.to_path_buf()],
            max_depth: 3,
            exclude: Exclude::new(&["**/node_modules/**".into()]),
            show_hidden: false,
            detectors: detect::detectors(&[], &[]),
        }
    }

    #[test]
    fn scan_builds_a_tree_of_projects() {
        let root = std::env::temp_dir().join(format!("yaat-projects-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for dir in ["a/.git", "a/sub/.git", "group/b/.git", "node_modules/c/.git", ".hidden/d/.git", "deep/1/2/3/e/.git", "empty/x"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::write(root.join("group/z.txt"), "").unwrap();
        // A worktree's `.git` is a file; a Rust crate sorts before plain repos.
        for (file, text) in [("wt/.git", "gitdir: elsewhere"), ("group/r10/Cargo.toml", ""), ("group/r9/Cargo.toml", "")] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), text).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("group/loop")).unwrap();
        let tree = scan(&options(&root));
        // The base folder twice shows once.
        assert_eq!(tree.len(), 1);
        let names = |n: &Node| n.children.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&tree[0]), ["group", "a", "wt"]);
        assert_eq!(names(&tree[0].children[0]), ["r9", "r10", "b"]);
        assert_eq!(tree[0].children[0].children[0].kinds[0].id, "rust");
        let found: Vec<PathBuf> = flatten(&tree).iter().map(|n| n.path.clone()).collect();
        assert_eq!(found, [root.join("group/r9"), root.join("group/r10"), root.join("group/b"), root.join("a"), root.join("wt")]);
        assert!(inspect(&root.join("empty"), &options(&root).detectors).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn natural_order() {
        let mut v = ["v10", "V2", "b", "a1", "a01b"];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v, ["a1", "a01b", "b", "V2", "v10"]);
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
