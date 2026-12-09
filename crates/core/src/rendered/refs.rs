//! References in rendered text (agent replies, Markdown): file paths and
//! issue numbers are found by pattern alone, as links; a link's target is
//! read only when clicked, and a path looked for on disk only then.

use std::{
    ops::Range,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use regex::Regex;

/// Extensions a bare file name (no folder) must have to count as a path,
/// so `cx.notify` or `e.g` stay text.
const BARE_EXTS: &str = "rs|toml|md|json|jsonc|yaml|yml|lock|txt|ts|tsx|js|jsx|mjs|py|go|c|h|cc|cpp|hpp|cs|java|kt|swift|rb|php|lua|sh|zsh|fish|css|scss|html|xml|sql|c4|png|jpg|jpeg|gif|webp|svg|pdf";

/// A path: folders then a name with an extension (`crates/a/b.rs`,
/// `./x.md`, `~/n.txt`, `/abs/p.rs`), or a bare name with a known
/// extension; then `:line`, `:line:col` or `#Lline`.
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r#"(?:^|[\s(\[<'"`])((?:(?:~|\.{{1,2}})?/)?(?:[\w.@+-]+/)+[\w.@+-]*\.\w+|[\w@+-][\w.@+-]*\.(?:{BARE_EXTS}))((?::\d+){{1,2}}|#L\d+)?\b"#
    ))
    .unwrap()
});

/// `#51`, not inside a word, a URL fragment or an HTML entity.
static ISSUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^\w&/#])(#\d+)\b").unwrap());

/// The references in `text`: (range, link target). Issues only when the
/// project has an issue tracker.
pub fn find(text: &str, issues: bool) -> Vec<(Range<usize>, String)> {
    let mut out: Vec<(Range<usize>, String)> = Vec::new();
    for c in PATH.captures_iter(text) {
        let (name, at) = (c.get(1).unwrap(), c.get(2));
        // `x.y.z` version numbers and URLs' hosts look like paths.
        if text[..name.start()].ends_with("://")
            || name
                .as_str()
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == '.')
        {
            continue;
        }
        let end = at.map_or(name.end(), |m| m.end());
        out.push((name.start()..end, text[name.start()..end].to_string()));
    }
    if issues {
        for c in ISSUE.captures_iter(text) {
            let m = c.get(1).unwrap();
            if !out.iter().any(|(r, _)| r.contains(&m.start())) {
                out.push((m.range(), m.as_str().to_string()));
            }
        }
        out.sort_by_key(|(r, _)| r.start);
    }
    out
}

/// What a link points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A web page, an email: the system opens it.
    Url(String),
    /// An issue (or pull request) of the project's tracker.
    Issue(u64),
    /// A file, as written (relative or not), with a 1-based line and column.
    Path {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
    },
}

impl Target {
    pub fn parse(link: &str) -> Target {
        let link = link.trim();
        if let Some(n) = link.strip_prefix('#').and_then(|n| n.parse().ok()) {
            return Target::Issue(n);
        }
        let file = link.strip_prefix("file://");
        if file.is_none() && link.contains("://") || link.starts_with("mailto:") {
            return Target::Url(link.to_string());
        }
        let link = file.unwrap_or(link);
        // `p.rs#L12`, `p.rs:12`, `p.rs:12:3`.
        let (path, at) = match link.rsplit_once("#L") {
            Some((p, l)) if l.parse::<u32>().is_ok() => (p, vec![l]),
            _ => {
                let mut parts: Vec<&str> = link.split(':').collect();
                let mut at = Vec::new();
                while parts.len() > 1
                    && at.len() < 2
                    && parts.last().unwrap().parse::<u32>().is_ok()
                {
                    at.insert(0, parts.pop().unwrap());
                }
                (&link[..parts.join(":").len()], at)
            }
        };
        let num = |i: usize| at.get(i).and_then(|n: &&str| n.parse().ok());
        Target::Path {
            path: path.to_string(),
            line: num(0),
            column: num(1),
        }
    }
}

/// The file `path` names, looked for from `base` (the folder of the text it
/// is in), then the project `root`, then as the end of a path of `files`
/// (the project's, relative to `root`): agents often name a file by its
/// last parts. None when nothing matches.
pub fn resolve(
    path: &str,
    base: &Path,
    root: &Path,
    files: impl FnOnce() -> Vec<String>,
) -> Option<PathBuf> {
    let path = match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME")?).join(rest),
        None => PathBuf::from(path),
    };
    if path.is_absolute() {
        return path.exists().then_some(path);
    }
    for dir in [base, root] {
        if dir.join(&path).exists() {
            return Some(dir.join(&path));
        }
    }
    let tail = path.to_string_lossy().trim_start_matches("./").to_string();
    // The shortest match: the least nested file of that name.
    files()
        .into_iter()
        .filter(|f| f == &tail || f.ends_with(&format!("/{tail}")))
        .min_by_key(|f| f.len())
        .map(|f| root.join(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<String> {
        find(text, true)
            .into_iter()
            .map(|(r, t)| {
                assert_eq!(&text[r], t);
                t
            })
            .collect()
    }

    #[test]
    fn finds_paths_and_issues() {
        assert_eq!(
            found("See crates/app/src/x.rs:12, `editor.rs:355:4` and ./a/b.md#L3 (#51)."),
            [
                "crates/app/src/x.rs:12",
                "editor.rs:355:4",
                "./a/b.md#L3",
                "#51"
            ]
        );
        assert_eq!(
            found("Open ~/notes/todo.txt or /etc/hosts.conf"),
            ["~/notes/todo.txt", "/etc/hosts.conf"]
        );
        assert_eq!(found("![shot](docs/shot.png)"), ["docs/shot.png"]);
    }

    #[test]
    fn leaves_other_text_alone() {
        assert!(
            found("call cx.notify() and e.g. v1.2.3, see https://x.y/a/b.rs#1 &#39; a#2")
                .is_empty()
        );
        assert!(find("fixes #51", false).is_empty());
    }

    #[test]
    fn parses_targets() {
        assert_eq!(Target::parse("#51"), Target::Issue(51));
        assert_eq!(
            Target::parse("https://x.y/a"),
            Target::Url("https://x.y/a".into())
        );
        let path = |p: &str, line, column| Target::Path {
            path: p.into(),
            line,
            column,
        };
        assert_eq!(
            Target::parse("a/b.rs:12:3"),
            path("a/b.rs", Some(12), Some(3))
        );
        assert_eq!(Target::parse("a/b.rs:12"), path("a/b.rs", Some(12), None));
        assert_eq!(
            Target::parse("file:///a/b.rs#L7"),
            path("/a/b.rs", Some(7), None)
        );
        assert_eq!(Target::parse("b.md"), path("b.md", None, None));
    }

    #[test]
    fn resolves_by_the_end_of_a_path() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert_eq!(
            resolve("src/rendered/refs.rs", root, root, Vec::new),
            Some(root.join("src/rendered/refs.rs"))
        );
        let files = || {
            vec![
                "crates/app/src/editor.rs".into(),
                "x/editor.rs".into(),
                "a/b.rs".into(),
            ]
        };
        assert_eq!(
            resolve("editor.rs", root, root, files),
            Some(root.join("x/editor.rs"))
        );
        assert_eq!(
            resolve("src/editor.rs", root, root, files),
            Some(root.join("crates/app/src/editor.rs"))
        );
        assert_eq!(resolve("nope.rs", root, root, files), None);
    }
}
