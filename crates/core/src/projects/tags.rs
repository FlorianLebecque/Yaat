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
mod tests;
