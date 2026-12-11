//! Renames an element across the sources of a workspace: its declaration
//! and every reference that names it (`Model::occurrences`), nothing else.

use std::path::PathBuf;

use crate::{
    lexer::{Tok, Token, lex},
    model::Model,
    parse,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenameError {
    /// No element has this full name.
    NotFound,
    /// Not a name the language reads: letters, digits, `_` and `-`, not
    /// starting with a digit or `-`.
    InvalidName,
    /// The element's parent (or the top level) already has a child of that
    /// name.
    Collision,
    /// The renamed texts would break the model: the new problems' messages,
    /// or a line for each relation that would join other elements.
    Breaks(Vec<String>),
}

/// Renames the element `fqn` (its last segment only) to `new_name` in
/// `sources`: every occurrence is replaced by `new_name`. Returns `(index
/// into sources, new text)` for each source whose text changes, in index
/// order. Problems elsewhere in the model do not stop a rename.
pub fn rename(sources: &[(PathBuf, String)], fqn: &str, new_name: &str) -> Result<Vec<(usize, String)>, RenameError> {
    let model = Model::build(sources.iter().map(|(path, text)| (path.clone(), parse::parse(text))).collect());
    let id = model.element(fqn).ok_or(RenameError::NotFound)?;
    let element = &model.elements[id];
    if element.name == new_name {
        return Ok(Vec::new());
    }
    if !is_name(new_name) {
        return Err(RenameError::InvalidName);
    }
    let siblings: Vec<_> = match element.parent {
        Some(p) => model.elements[p].children.iter().map(|c| &model.elements[*c]).collect(),
        None => model.elements.iter().filter(|e| e.parent.is_none()).collect(),
    };
    if siblings.iter().any(|e| e.name == new_name) {
        return Err(RenameError::Collision);
    }
    // Edits as (file, start, end, text). An instance written without a name
    // takes the element's name, so it gets that name written out.
    let mut edits: Vec<(usize, usize, usize, String)> =
        model.occurrences(id).into_iter().map(|o| (o.file, o.span.start, o.span.end, new_name.to_string())).collect();
    for (file, at, old) in model.unnamed_instances(id) {
        edits.push((file, at, at, format!("{old} = ")));
    }
    edits.sort();
    let mut out: Vec<(usize, String)> = Vec::new();
    while let Some((file, start, end, text)) = edits.pop() {
        match out.last_mut() {
            Some((f, t)) if *f == file => t.replace_range(start..end, &text),
            _ => {
                let mut t = sources[file].1.clone();
                t.replace_range(start..end, &text);
                out.push((file, t));
            }
        }
    }
    out.reverse();
    let broken = breaks(&model, sources, &out, &element.fqn, new_name);
    if broken.is_empty() { Ok(out) } else { Err(RenameError::Breaks(broken)) }
}

/// What the renamed texts break: problems the old model did not have (told
/// apart by file and line, since messages hold names), and relations whose
/// endpoints are not the old ones renamed.
fn breaks(old: &Model, sources: &[(PathBuf, String)], changes: &[(usize, String)], fqn: &str, new_name: &str) -> Vec<String> {
    let mut texts: Vec<(PathBuf, String)> = sources.to_vec();
    for (i, text) in changes {
        texts[*i].1 = text.clone();
    }
    let new = Model::build(texts.iter().map(|(path, text)| (path.clone(), parse::parse(text))).collect());
    let mut out = Vec::new();
    let mut known: Vec<(usize, u32)> = old.problems.iter().map(|p| (p.source.file, p.source.line)).collect();
    for p in &new.problems {
        match known.iter().position(|k| *k == (p.source.file, p.source.line)) {
            Some(i) => {
                known.swap_remove(i);
            }
            None => out.push(p.message.clone()),
        }
    }
    let renamed = |id: usize| {
        let f = &old.elements[id].fqn;
        let parent = fqn.rsplit_once('.').map_or(String::new(), |(p, _)| format!("{p}."));
        match f.strip_prefix(fqn) {
            Some("") => format!("{parent}{new_name}"),
            Some(rest) if rest.starts_with('.') => format!("{parent}{new_name}{rest}"),
            _ => f.clone(),
        }
    };
    let ends = |m: &Model, r: &crate::model::Relation| (m.elements[r.source].fqn.clone(), m.elements[r.target].fqn.clone());
    for (i, r) in old.relations.iter().enumerate() {
        let want = (renamed(r.source), renamed(r.target));
        let got = new.relations.get(i).map(|n| ends(&new, n));
        if got.as_ref() != Some(&want) {
            let now = got.map_or_else(|| "none".to_string(), |(a, b)| format!("{a} -> {b}"));
            out.push(format!("relation {} -> {} (line {}) would become {now}, not {} -> {}", old.elements[r.source].fqn, old.elements[r.target].fqn, r.at.line, want.0, want.1));
        }
    }
    out
}

/// A name the lexer reads as exactly one identifier.
fn is_name(name: &str) -> bool {
    matches!(lex(name).as_slice(), [Token { tok: Tok::Ident(n), span, .. }] if n == name && span.len() == name.len())
}

#[cfg(test)]
mod tests;
