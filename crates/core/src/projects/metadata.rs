//! What a project says about itself: its description, version and git
//! branch, read from the files its project types name (`package.json`,
//! `Cargo.toml`, `.git/HEAD`, …). Read leniently: a file that does not parse
//! gives nothing.

use std::path::Path;

use regex::Regex;
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub description: Option<String>,
    pub version: Option<String>,
    /// The checked out branch, or a detached HEAD's short hash.
    pub branch: Option<String>,
    pub dependencies: Option<usize>,
    pub scripts: Option<usize>,
    /// Anything else worth showing, as (label, value).
    pub extra: Vec<(String, String)>,
}

impl Metadata {
    /// Fills what is still unset from `other`: earlier sources win.
    fn merge(&mut self, other: Metadata) {
        self.description = self.description.take().or(other.description);
        self.version = self.version.take().or(other.version);
        self.branch = self.branch.take().or(other.branch);
        self.dependencies = self.dependencies.or(other.dependencies);
        self.scripts = self.scripts.or(other.scripts);
        for (label, value) in other.extra {
            if !self.extra.iter().any(|(l, _)| *l == label) {
                self.extra.push((label, value));
            }
        }
    }

    /// The short line after a project's name: "v1.2.0 (main)".
    pub fn describe(&self) -> Option<String> {
        let version = self.version.as_ref().map(|v| {
            if v.starts_with('v') || v.starts_with("Go ") || v.starts_with("Ruby ") { v.clone() } else { format!("v{v}") }
        });
        let branch = self.branch.as_ref().map(|b| format!("({b})"));
        let parts: Vec<String> = version.into_iter().chain(branch).collect();
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

/// The metadata of the project in `dir`, whose entries are `names`, from
/// each of its project types in turn (`ids`, highest priority first).
pub fn extract(dir: &Path, names: &[String], ids: &[&str]) -> Metadata {
    let mut out = Metadata::default();
    for id in ids {
        out.merge(match *id {
            "git" => git(dir),
            "npm" => npm(dir),
            "python" => python(dir),
            "rust" => rust(dir),
            "go" => go(dir),
            "java" => java(dir),
            "csharp" => csharp(dir, names),
            "php" => php(dir),
            "ruby" => ruby(dir, names),
            "cpp" => cpp(names),
            _ => Metadata::default(),
        });
    }
    out
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn read_json(path: &Path) -> Option<serde_json::Map<String, Value>> {
    match serde_json::from_str(&read(path)?).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn string(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string)
}

fn keys(v: Option<&Value>) -> usize {
    v.and_then(Value::as_object).map_or(0, |m| m.len())
}

fn capture(re: &str, text: &str) -> Option<String> {
    Regex::new(re).ok()?.captures(text)?.get(1).map(|m| m.as_str().to_string())
}

/// The body of TOML table `table` (`[package]`), up to the next header.
fn toml_table(content: &str, table: &str) -> Option<String> {
    let header = Regex::new(r"^\s*\[\[?\s*([^\]]+?)\s*\]\]?\s*(#.*)?$").ok()?;
    let mut body = Vec::new();
    let (mut found, mut inside) = (false, false);
    for line in content.lines() {
        if let Some(c) = header.captures(line) {
            if inside {
                break;
            }
            inside = &c[1] == table;
            found |= inside;
        } else if inside {
            body.push(line);
        }
    }
    found.then(|| body.join("\n"))
}

/// The string in `key = "…"` at the start of a line.
fn assignment(content: &str, key: &str) -> Option<String> {
    capture(&format!(r#"(?m)^\s*{}\s*=\s*["']([^"']*)["']"#, regex::escape(key)), content)
}

fn xml_tag(content: &str, tag: &str) -> Option<String> {
    capture(&format!(r"<{tag}>\s*([^<]+?)\s*</{tag}>"), content)
}

fn git_head(dir: &Path) -> Option<String> {
    let dot_git = dir.join(".git");
    if let Some(head) = read(&dot_git.join("HEAD")) {
        return Some(head);
    }
    // Worktrees and submodules: `.git` is a file naming the git folder.
    let git_dir = capture(r"(?m)^gitdir:\s*(.+)$", &read(&dot_git)?)?;
    read(&dir.join(git_dir.trim()).join("HEAD"))
}

fn git(dir: &Path) -> Metadata {
    let Some(head) = git_head(dir) else { return Metadata::default() };
    let head = head.trim();
    let branch = match head.strip_prefix("ref:").map(str::trim).and_then(|r| r.strip_prefix("refs/heads/")) {
        Some(branch) => Some(branch.to_string()),
        // Detached: the short hash.
        None if head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit()) => Some(head[..7].to_string()),
        None => None,
    };
    Metadata { branch, ..Default::default() }
}

fn npm(dir: &Path) -> Metadata {
    let Some(p) = read_json(&dir.join("package.json")) else { return Metadata::default() };
    Metadata {
        description: string(p.get("description")),
        version: string(p.get("version")),
        scripts: Some(keys(p.get("scripts"))),
        dependencies: Some(keys(p.get("dependencies")) + keys(p.get("devDependencies"))),
        ..Default::default()
    }
}

fn python(dir: &Path) -> Metadata {
    let mut out = Metadata::default();
    if let Some(pyproject) = read(&dir.join("pyproject.toml"))
        && let Some(table) = toml_table(&pyproject, "project").or_else(|| toml_table(&pyproject, "tool.poetry"))
    {
        out.version = assignment(&table, "version");
        out.description = assignment(&table, "description").filter(|d| !d.is_empty()).or_else(|| assignment(&table, "name"));
    }
    if out.version.is_none() {
        out.version = read(&dir.join("setup.py")).and_then(|s| capture(r#"\bversion\s*=\s*["']([^"']+)["']"#, &s));
    }
    out
}

fn rust(dir: &Path) -> Metadata {
    let Some(cargo) = read(&dir.join("Cargo.toml")) else { return Metadata::default() };
    let Some(table) = toml_table(&cargo, "package").or_else(|| toml_table(&cargo, "workspace.package")) else {
        return Metadata::default();
    };
    Metadata {
        version: assignment(&table, "version"),
        description: assignment(&table, "description").filter(|d| !d.is_empty()).or_else(|| assignment(&table, "name")),
        ..Default::default()
    }
}

fn go(dir: &Path) -> Metadata {
    let Some(go_mod) = read(&dir.join("go.mod")) else { return Metadata::default() };
    Metadata {
        description: capture(r"(?m)^module\s+(\S+)", &go_mod),
        version: capture(r"(?m)^go\s+(\S+)", &go_mod).map(|v| format!("Go {v}")),
        ..Default::default()
    }
}

fn java(dir: &Path) -> Metadata {
    let Some(pom) = read(&dir.join("pom.xml")) else { return Metadata::default() };
    // Without the blocks whose <version> and <artifactId> are other artifacts'.
    let mut own = pom;
    for block in ["parent", "dependencies", "dependencyManagement", "build", "profiles", "plugins", "reporting"] {
        if let Ok(re) = Regex::new(&format!(r"(?s)<{block}>.*?</{block}>")) {
            own = re.replace_all(&own, "").into_owned();
        }
    }
    Metadata {
        version: xml_tag(&own, "version"),
        description: xml_tag(&own, "description").or_else(|| xml_tag(&own, "artifactId")),
        ..Default::default()
    }
}

fn csharp(dir: &Path, names: &[String]) -> Metadata {
    let Some(csproj) = names.iter().find(|n| n.ends_with(".csproj")) else { return Metadata::default() };
    let mut out = Metadata { description: Some(csproj.trim_end_matches(".csproj").to_string()), ..Default::default() };
    if let Some(content) = read(&dir.join(csproj)) {
        out.version = xml_tag(&content, "Version");
        if let Some(fw) = xml_tag(&content, "TargetFramework").or_else(|| xml_tag(&content, "TargetFrameworks")) {
            out.extra.push(("Target framework".into(), fw));
        }
    }
    out
}

fn php(dir: &Path) -> Metadata {
    let Some(c) = read_json(&dir.join("composer.json")) else { return Metadata::default() };
    Metadata {
        description: string(c.get("description")).or_else(|| string(c.get("name"))),
        version: string(c.get("version")),
        dependencies: Some(keys(c.get("require")) + keys(c.get("require-dev"))),
        ..Default::default()
    }
}

fn ruby(dir: &Path, names: &[String]) -> Metadata {
    let version = read(&dir.join("Gemfile"))
        .and_then(|g| capture(r#"(?m)^\s*ruby\s+["']([^"']+)["']"#, &g))
        .map(|v| format!("Ruby {v}"));
    let description = names.iter().find(|n| n.ends_with(".gemspec")).map(|n| n.trim_end_matches(".gemspec").to_string());
    Metadata { version, description, ..Default::default() }
}

fn cpp(names: &[String]) -> Metadata {
    let has = |n: &str| names.iter().any(|x| x == n);
    let kind = if has("CMakeLists.txt") {
        "CMake project"
    } else if has("meson.build") {
        "Meson project"
    } else {
        "Makefile project"
    };
    Metadata { description: Some(kind.into()), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yaat-meta-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

    #[test]
    fn toml_tables_and_assignments() {
        let cargo = "[workspace]\nmembers = []\n\n[package]\nname = \"yaat\"\nversion = \"0.3.0\" # x\n\n[dependencies]\nversion = \"9\"\n";
        let table = toml_table(cargo, "package").unwrap();
        assert_eq!(assignment(&table, "version").as_deref(), Some("0.3.0"));
        assert_eq!(assignment(&table, "name").as_deref(), Some("yaat"));
        assert!(toml_table(cargo, "lib").is_none());
    }

    #[test]
    fn reads_branch_version_and_counts() {
        let d = dir(
            "npm",
            &[
                (".git/HEAD", "ref: refs/heads/feat/x\n"),
                ("package.json", r#"{ "version": "1.2.0", "scripts": { "a": "", "b": "" }, "dependencies": { "x": "1" } }"#),
                ("Cargo.toml", "[package]\nname = \"r\"\nversion = \"9.9.9\"\n"),
            ],
        );
        let names = vec!["package.json".to_string(), "Cargo.toml".to_string()];
        let m = extract(&d, &names, &["npm", "rust", "git"]);
        // The higher priority type's version wins.
        assert_eq!(m.version.as_deref(), Some("1.2.0"));
        assert_eq!(m.description.as_deref(), Some("r"));
        assert_eq!(m.branch.as_deref(), Some("feat/x"));
        assert_eq!((m.scripts, m.dependencies), (Some(2), Some(1)));
        assert_eq!(m.describe().as_deref(), Some("v1.2.0 (feat/x)"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn worktrees_and_detached_heads() {
        let d = dir("wt", &[("real/HEAD", "0123456789abcdef\n"), ("wt/.git", "gitdir: ../real\n")]);
        assert_eq!(git(&d.join("wt")).branch.as_deref(), Some("0123456"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn go_versions_keep_their_prefix() {
        let m = Metadata { version: Some("Go 1.22".into()), ..Default::default() };
        assert_eq!(m.describe().as_deref(), Some("Go 1.22"));
        assert_eq!(Metadata::default().describe(), None);
    }
}
