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
    let mut out: Vec<(usize, String)> = Vec::new();
    // Sorted by file and position: each file's occurrences are together.
    let mut occurrences = model.occurrences(id);
    while let Some(last) = occurrences.pop() {
        match out.last_mut() {
            Some((file, text)) if *file == last.file => text.replace_range(last.span, new_name),
            _ => {
                let mut text = sources[last.file].1.clone();
                text.replace_range(last.span, new_name);
                out.push((last.file, text));
            }
        }
    }
    out.reverse();
    Ok(out)
}

/// A name the lexer reads as exactly one identifier.
fn is_name(name: &str) -> bool {
    matches!(lex(name).as_slice(), [Token { tok: Tok::Ident(n), span, .. }] if n == name && span.len() == name.len())
}

#[cfg(test)]
mod tests;
