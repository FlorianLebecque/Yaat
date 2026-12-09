//! Text and editing it: the buffer with authored transactions, selections and
//! the edits made through them, text inserted or deleted a moment ago, review
//! of agent changes, files as text (encodings, line endings), and syntax.

pub mod buffer;
pub mod editing;
pub mod fresh;
pub mod review;
pub mod syntax;
pub mod text_file;
