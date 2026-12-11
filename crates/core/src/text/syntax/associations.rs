//! File type associations (`files.associations`): a language for files a glob
//! matches, before the one their extension gives, as `"*.ino: cpp"`.

use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::Language;

/// The associations a setting lists, compiled once when it is read. Lines are
/// `glob: language`, the language by its id (`cpp`), a name (`c++`) or an
/// extension (`hpp`). A glob with no `/` matches the file's name; one with a
/// `/` the whole path, or its end when it is relative (`src/**/*.h`). The
/// first line that matches wins. A line that names no known language, or no
/// glob, is skipped.
#[derive(Clone, Debug, Default)]
pub struct Associations {
    lines: Vec<String>,
    rules: Vec<(Regex, Language)>,
}

impl Associations {
    pub fn new(lines: Vec<String>) -> Self {
        let rules = lines.iter().filter_map(|line| rule(line)).collect();
        Self { lines, rules }
    }

    /// The language of the file at `path`: the first association that
    /// matches it, else the one its name or extension gives.
    pub fn language(&self, path: &Path) -> Option<Language> {
        if !self.rules.is_empty() {
            let full = path.to_string_lossy().replace('\\', "/");
            let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
            if let Some((_, language)) = self.rules.iter().find(|(re, _)| re.is_match(&full) || re.is_match(&name)) {
                return Some(*language);
            }
        }
        Language::for_path(path)
    }
}

fn rule(line: &str) -> Option<(Regex, Language)> {
    let (glob, language) = line.rsplit_once(':')?;
    let glob = glob.trim().replace('\\', "/");
    let language = language.trim();
    let language = Language::ALL.into_iter().find(|l| l.id() == language).or_else(|| Language::for_name(language))?;
    if glob.is_empty() {
        return None;
    }
    // A relative path matches wherever it ends the file's path.
    let glob = if glob.contains('/') && !glob.starts_with(['/', '*']) { format!("**/{glob}") } else { glob };
    Some((Regex::new(&crate::glob::to_regex(&glob)).ok()?, language))
}

impl PartialEq for Associations {
    fn eq(&self, other: &Self) -> bool {
        self.lines == other.lines
    }
}

impl Serialize for Associations {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.lines.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Associations {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<String>::deserialize(d).map(Self::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(lines: &[&str], path: &str) -> Option<Language> {
        Associations::new(lines.iter().map(|l| l.to_string()).collect()).language(Path::new(path))
    }

    #[test]
    fn a_glob_picks_the_language_before_the_extension() {
        let lines = ["*.ino: cpp", "*.h: c++", "Jakefile: javascript", "docs/**/*.txt: markdown", "/etc/*.conf: bash"];
        assert_eq!(of(&lines, "/r/sketch.ino"), Some(Language::Cpp));
        // Before the extension's own language (C).
        assert_eq!(of(&lines, "/r/a.h"), Some(Language::Cpp));
        assert_eq!(of(&lines, "/r/Jakefile"), Some(Language::JavaScript));
        assert_eq!(of(&lines, "/r/docs/guide/a.txt"), Some(Language::Markdown));
        assert_eq!(of(&lines, "/r/notes/a.txt"), None);
        assert_eq!(of(&lines, "/etc/x.conf"), Some(Language::Bash));
        assert_eq!(of(&lines, "/r/etc/x.conf"), None);
        // Nothing matches: the extension decides.
        assert_eq!(of(&lines, "/r/main.rs"), Some(Language::Rust));
    }

    #[test]
    fn lines_naming_no_language_are_skipped() {
        assert_eq!(of(&["*.rs: cobol", "*.rs python"], "/r/main.rs"), Some(Language::Rust));
        assert_eq!(of(&[": python"], "/r/main.rs"), Some(Language::Rust));
    }

    #[test]
    fn reads_and_writes_as_its_lines() {
        let a: Associations = serde_json::from_str(r#"["*.ino: cpp"]"#).unwrap();
        assert_eq!(a.language(Path::new("x.ino")), Some(Language::Cpp));
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"["*.ino: cpp"]"#);
    }
}
