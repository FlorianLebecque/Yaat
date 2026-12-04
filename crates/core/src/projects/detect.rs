//! What makes a folder a project: rules matched against the folder's
//! entries, built in or from the `projects.custom_detectors` setting, and
//! the globs of folders never searched.

use std::{collections::HashSet, path::Path};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// How a rule's `file_patterns` match an entry's name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchType {
    /// The pattern anywhere in the name, ignoring case.
    #[default]
    Substring,
    /// A regular expression, ignoring case.
    Regex,
}

/// A detection rule: the folder holds one of `files`, one of `folders`, or
/// an entry whose name matches one of `file_patterns`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    /// The project type's name, as the details show it.
    pub name: String,
    /// One of the panel's icons (`project_icons.rs`); a generic one when unset or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// When several rules match a folder, the highest gives its icon and its
    /// place among its siblings. Built-in rules go from 5 (Git) to 9 (Node.js).
    #[serde(default = "default_priority")]
    pub priority: i32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_patterns: Vec<String>,
    #[serde(default)]
    pub match_type: MatchType,
    /// Only tags a folder another rule made a project; never makes one itself.
    #[serde(default)]
    pub supplementary: bool,
}

fn default_priority() -> i32 {
    5
}

impl Rule {
    fn new(id: &str, name: &str, icon: &str, priority: i32) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon: Some(icon.into()),
            priority,
            files: Vec::new(),
            folders: Vec::new(),
            file_patterns: Vec::new(),
            match_type: MatchType::Substring,
            supplementary: false,
        }
    }

    fn files(mut self, files: &[&str]) -> Self {
        self.files = files.iter().map(|f| f.to_string()).collect();
        self
    }

    fn folders(mut self, folders: &[&str]) -> Self {
        self.folders = folders.iter().map(|f| f.to_string()).collect();
        self
    }

    fn regex(mut self, patterns: &[&str]) -> Self {
        self.file_patterns = patterns.iter().map(|p| p.to_string()).collect();
        self.match_type = MatchType::Regex;
        self
    }
}

/// The built-in rules, most specific first; among equal priorities the one
/// listed first wins. Markers are precise: a grouping folder is unlikely to
/// hold any of them.
pub fn builtin() -> Vec<Rule> {
    vec![
        Rule::new("npm", "Node.js", "npm", 9).files(&["package.json"]),
        Rule::new("python", "Python", "python", 8).files(&[
            "requirements.txt",
            "setup.py",
            "pyproject.toml",
            "Pipfile",
            "poetry.lock",
            "setup.cfg",
        ]),
        Rule::new("rust", "Rust", "rust", 8).files(&["Cargo.toml"]),
        Rule::new("go", "Go", "go", 8).files(&["go.mod"]),
        Rule::new("java", "Java", "java", 7).files(&[
            "pom.xml",
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
        ]),
        Rule::new("csharp", "C#", "csharp", 7).regex(&[r"\.(csproj|sln|fsproj|vbproj)$"]),
        Rule::new("php", "PHP", "php", 7).files(&["composer.json"]),
        Rule::new("ruby", "Ruby", "ruby", 7).files(&["Gemfile", "Gemfile.lock"]).regex(&[r"\.gemspec$"]),
        Rule::new("cpp", "C/C++", "cpp", 6).files(&["CMakeLists.txt", "Makefile", "makefile", "meson.build"]),
        Rule::new("docker", "Docker", "docker", 6).files(&[
            "Dockerfile",
            "docker-compose.yml",
            "docker-compose.yaml",
            "compose.yml",
            "compose.yaml",
        ]),
        // `.git` is a file in worktrees and submodules.
        Rule::new("git", "Git", "git", 5).folders(&[".git"]).files(&[".git"]),
        // Any folder an editor opened may get one: it only tags.
        Rule { supplementary: true, ..Rule::new("vscode", "VS Code", "vscode", 5).folders(&[".vscode"]) },
    ]
}

/// A folder entry, as rules see it. A link counts as a file and as a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: EntryKind,
}

#[derive(Debug)]
enum Patterns {
    Substring(Vec<String>),
    Regex(Vec<Regex>),
}

/// A rule ready to match.
#[derive(Debug)]
pub struct Detector {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub priority: i32,
    pub supplementary: bool,
    files: HashSet<String>,
    folders: HashSet<String>,
    patterns: Patterns,
}

impl Detector {
    pub fn new(rule: &Rule) -> Self {
        let patterns = match rule.match_type {
            MatchType::Substring => Patterns::Substring(rule.file_patterns.iter().map(|p| p.to_lowercase()).collect()),
            MatchType::Regex => Patterns::Regex(
                rule.file_patterns
                    .iter()
                    .filter_map(|p| match RegexBuilder::new(p).case_insensitive(true).build() {
                        Ok(re) => Some(re),
                        Err(e) => {
                            eprintln!("yaat: detector {}: ignoring the pattern {p}: {e}", rule.id);
                            None
                        }
                    })
                    .collect(),
            ),
        };
        Self {
            id: rule.id.clone(),
            name: rule.name.clone(),
            icon: rule.icon.clone().unwrap_or_default(),
            priority: rule.priority,
            supplementary: rule.supplementary,
            files: rule.files.iter().cloned().collect(),
            folders: rule.folders.iter().cloned().collect(),
            patterns,
        }
    }

    pub fn matches(&self, entries: &[Entry]) -> bool {
        entries.iter().any(|e| {
            let (file, dir) = match e.kind {
                EntryKind::File => (true, false),
                EntryKind::Dir => (false, true),
                EntryKind::Link => (true, true),
            };
            (file && self.files.contains(&e.name))
                || (dir && self.folders.contains(&e.name))
                || match &self.patterns {
                    Patterns::Substring(p) => {
                        let name = e.name.to_lowercase();
                        p.iter().any(|p| name.contains(p.as_str()))
                    }
                    Patterns::Regex(p) => p.iter().any(|re| re.is_match(&e.name)),
                }
        })
    }
}

/// The rules in use: the built-in ones and `custom` (ids become
/// `custom-<id>`; of two with one id the last wins), less the `disabled`
/// ids, highest priority first, equal ones in the order listed.
pub fn detectors(custom: &[Rule], disabled: &[String]) -> Vec<Detector> {
    let mut rules: Vec<Rule> = builtin();
    for rule in custom {
        let rule = Rule { id: format!("custom-{}", rule.id), ..rule.clone() };
        match rules.iter_mut().find(|r| r.id == rule.id) {
            Some(slot) => *slot = rule,
            None => rules.push(rule),
        }
    }
    let mut out: Vec<Detector> = rules.iter().filter(|r| !disabled.contains(&r.id)).map(Detector::new).collect();
    out.sort_by_key(|d| std::cmp::Reverse(d.priority));
    out
}

/// Folders never searched: a glob matched against the whole path (`**` any
/// folders, `*` within a name, `?` one character) or against the name alone.
#[derive(Debug, Default)]
pub struct Exclude(Vec<Regex>);

impl Exclude {
    /// `patterns` with `~` already expanded.
    pub fn new(patterns: &[String]) -> Self {
        Self(
            patterns
                .iter()
                .filter_map(|p| Regex::new(&glob_to_regex(&p.replace('\\', "/"))).ok())
                .collect(),
        )
    }

    pub fn matches(&self, path: &Path, name: &str) -> bool {
        let path = path.to_string_lossy().replace('\\', "/");
        self.0.iter().any(|re| re.is_match(&path) || re.is_match(name))
    }
}

/// An anchored regex for `glob`.
fn glob_to_regex(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut re = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            let at_segment_start = i == 0 || chars[i - 1] == '/';
            if at_segment_start && chars.get(i + 2) == Some(&'/') {
                // `**/`: no folders or any.
                re.push_str("(?:.*/)?");
                i += 3;
                continue;
            } else if i > 0 && chars[i - 1] == '/' && i + 2 == chars.len() {
                // A trailing `/**`: the folder itself or anything in it.
                re.pop();
                re.push_str("(?:/.*)?");
            } else {
                re.push_str(".*");
            }
            i += 2;
            continue;
        }
        match c {
            '*' => re.push_str("[^/]*"),
            '?' => re.push_str("[^/]"),
            c => re.push_str(&regex::escape(&c.to_string())),
        }
        i += 1;
    }
    re.push('$');
    re
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(files: &[&str], dirs: &[&str]) -> Vec<Entry> {
        let file = files.iter().map(|n| Entry { name: n.to_string(), kind: EntryKind::File });
        file.chain(dirs.iter().map(|n| Entry { name: n.to_string(), kind: EntryKind::Dir })).collect()
    }

    #[test]
    fn rules_match_files_folders_and_patterns() {
        let all = detectors(&[], &[]);
        let ids = |e: &[Entry]| all.iter().filter(|d| d.matches(e)).map(|d| d.id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids(&entries(&["Cargo.toml"], &[".git"])), ["rust", "git"]);
        // `.git` as a file (a worktree) still counts; a `.gitignore` does not.
        assert_eq!(ids(&entries(&[".git"], &[])), ["git"]);
        assert!(ids(&entries(&[".gitignore"], &[])).is_empty());
        // A folder named like a file is not that file.
        assert!(ids(&entries(&[], &["package.json"])).is_empty());
        assert_eq!(ids(&entries(&["App.CSPROJ"], &[])), ["csharp"]);
        assert_eq!(ids(&entries(&["x.gemspec"], &[])), ["ruby"]);
    }

    #[test]
    fn custom_rules_join_by_priority_and_rules_can_be_disabled() {
        let flutter: Rule = serde_json::from_str(r#"{ "id": "flutter", "name": "Flutter", "priority": 10, "files": ["pubspec.yaml"], "file_patterns": ["FLUT"] }"#).unwrap();
        let all = detectors(&[flutter], &["git".into(), "docker".into()]);
        assert_eq!(all[0].id, "custom-flutter");
        assert!(all.iter().all(|d| d.id != "git" && d.id != "docker"));
        assert!(all[0].matches(&entries(&["my-flutter-notes"], &[])));
        // A rule without a name is refused, so the setting shows a problem.
        assert!(serde_json::from_str::<Rule>(r#"{ "id": "x" }"#).is_err());
    }

    #[test]
    fn globs_match_paths_or_names() {
        let ex = Exclude::new(&["**/node_modules/**".into(), "/home/me/old/**".into(), "tmp-*".into(), "a?c".into()]);
        assert!(ex.matches(Path::new("/r/app/node_modules"), "node_modules"));
        assert!(ex.matches(Path::new("/r/app/node_modules/x"), "x"));
        assert!(ex.matches(Path::new("/home/me/old"), "old"));
        assert!(ex.matches(Path::new("/home/me/old/deep/er"), "er"));
        assert!(!ex.matches(Path::new("/home/me/older"), "older"));
        assert!(ex.matches(Path::new("/r/tmp-1"), "tmp-1"));
        assert!(ex.matches(Path::new("/r/abc"), "abc"));
        assert!(!ex.matches(Path::new("/r/a/c"), "c"));
        assert!(!ex.matches(Path::new("/r/app"), "app"));
    }
}
