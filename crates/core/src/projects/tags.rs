//! Projects' tags (Personal, Work, …): set per project in the Projects
//! panel, kept for every window in Yaat's state folder, and searched as
//! `#work` in the panel's filter.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

/// Each tagged project's tags, in the order given.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags(BTreeMap<PathBuf, Vec<String>>);

impl Tags {
    /// The tags kept in `file` (JSON: path to tags); none when it is
    /// missing or unreadable.
    pub fn load(file: &Path) -> Self {
        let map = std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        Self(map)
    }

    pub fn save(&self, file: &Path) -> io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_vec_pretty(&self.0)?)
    }

    /// The project's tags, none when it has none.
    pub fn of(&self, project: &Path) -> &[String] {
        self.0.get(project).map_or(&[], Vec::as_slice)
    }

    /// Gives the project `tags` (none: forgets it).
    pub fn set(&mut self, project: &Path, tags: Vec<String>) {
        if tags.is_empty() {
            self.0.remove(project);
        } else {
            self.0.insert(project.to_path_buf(), tags);
        }
    }

    /// Every tag in use, each once (the first spelling met), by name.
    pub fn all(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for tag in self.0.values().flatten() {
            if !out.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                out.push(tag.clone());
            }
        }
        out.sort_by_key(|t| t.to_lowercase());
        out
    }
}

/// Tags as typed: separated by commas, trimmed, a leading `#` dropped,
/// each once whatever its case.
pub fn parse(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in text.split(',').map(|t| t.trim().trim_start_matches('#').trim()) {
        if !tag.is_empty() && !out.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            out.push(tag.to_string());
        }
    }
    out
}

/// Tags as the field shows them, for editing.
pub fn join(tags: &[String]) -> String {
    tags.join(", ")
}

/// A filter's `#tag` words, and the rest of its text: `#work yaat` is the
/// tag `work` and the text `yaat`. A lone `#` is no tag yet.
pub fn split_query(query: &str) -> (Vec<String>, String) {
    let (mut tags, mut rest) = (Vec::new(), Vec::new());
    for word in query.split_whitespace() {
        match word.strip_prefix('#') {
            Some(tag) if !tag.is_empty() => tags.push(tag.to_string()),
            Some(_) => {}
            None => rest.push(word),
        }
    }
    (tags, rest.join(" "))
}

/// Whether a project tagged `tags` has every `wanted` one; a wanted tag
/// still being typed matches the start of a tag, ignoring case.
pub fn has_all(tags: &[String], wanted: &[String]) -> bool {
    wanted.iter().all(|w| {
        let w = w.to_lowercase();
        tags.iter().any(|t| t.to_lowercase().starts_with(&w))
    })
}

/// The filter with the tag `tag` added, or taken out when it is there.
pub fn toggle_in_query(query: &str, tag: &str) -> String {
    let word = format!("#{tag}");
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
        words.into_iter().filter(|w| !w.eq_ignore_ascii_case(&word)).collect::<Vec<_>>().join(" ")
    } else {
        // Tags first, so the text typed after them stays at the end.
        let (tags, rest): (Vec<&str>, Vec<&str>) = words.into_iter().partition(|w| w.starts_with('#'));
        tags.into_iter().chain(std::iter::once(word.as_str())).chain(rest).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comma_separated_tags_once_each() {
        assert_eq!(parse(" Work, #personal ,work,, Side project "), ["Work", "personal", "Side project"]);
        assert!(parse(" , #").is_empty());
        assert_eq!(join(&parse("a, b")), "a, b");
    }

    #[test]
    fn set_forgets_untagged_projects_and_all_lists_each_tag_once() {
        let mut tags = Tags::default();
        tags.set(Path::new("/r/yaat"), vec!["Work".into(), "rust".into()]);
        tags.set(Path::new("/r/site"), vec!["work".into(), "Personal".into()]);
        assert_eq!(tags.of(Path::new("/r/yaat")), ["Work", "rust"]);
        assert_eq!(tags.all(), ["Personal", "rust", "work"]);
        tags.set(Path::new("/r/site"), Vec::new());
        assert!(tags.of(Path::new("/r/site")).is_empty());
        assert_eq!(tags.all(), ["rust", "Work"]);
    }

    #[test]
    fn saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("yaat-tags-{}", std::process::id()));
        let file = dir.join("state/project-tags.json");
        let mut tags = Tags::default();
        tags.set(Path::new("/r/yaat"), vec!["Work".into()]);
        tags.save(&file).unwrap();
        assert_eq!(Tags::load(&file), tags);
        assert_eq!(Tags::load(&dir.join("missing")), Tags::default());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn splits_tags_from_the_filter_text() {
        assert_eq!(split_query("#work yaat #Rust"), (vec!["work".into(), "Rust".into()], "yaat".into()));
        assert_eq!(split_query("# ya at"), (vec![], "ya at".into()));
    }

    #[test]
    fn a_project_needs_every_wanted_tag_by_its_start() {
        let tags = vec!["Work".to_string(), "rust".to_string()];
        assert!(has_all(&tags, &["wo".into(), "RUST".into()]));
        assert!(!has_all(&tags, &["work".into(), "personal".into()]));
        assert!(has_all(&tags, &[]));
    }

    #[test]
    fn toggling_a_tag_adds_it_before_the_text_or_takes_it_out() {
        assert_eq!(toggle_in_query("yaat", "work"), "#work yaat");
        assert_eq!(toggle_in_query("#rust yaat", "work"), "#rust #work yaat");
        assert_eq!(toggle_in_query("#Work yaat", "work"), "yaat");
    }
}
