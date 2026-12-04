//! Open files as shared `core::Buffer`s: every view of a file and every agent
//! write go through the same buffer, so reviews and undo see one history.

use std::path::{Path, PathBuf};

use yaat_core::buffer::{Author, Buffer, EditError};

pub struct FileBuffer {
    pub path: PathBuf,
    pub buffer: Buffer,
    /// Why the file could not be read as text (not UTF-8, no permission):
    /// its buffer stays empty and read-only, and is never saved over it.
    pub unreadable: Option<String>,
}

impl FileBuffer {
    /// A buffer with no file behind it: the agent prompt.
    pub fn scratch() -> Self {
        Self { path: PathBuf::new(), buffer: Buffer::new(""), unreadable: None }
    }

    /// A file's text; a missing file is empty, to be created on save.
    pub fn load(path: &Path) -> Self {
        let (text, unreadable) = match std::fs::read(path).map(String::from_utf8) {
            Ok(Ok(text)) => (text, None),
            Ok(Err(_)) => (String::new(), Some("This file is not UTF-8 text.".to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), None),
            Err(e) => (String::new(), Some(format!("This file cannot be read: {e}."))),
        };
        Self { path: path.to_path_buf(), buffer: Buffer::new(&text), unreadable }
    }

    /// A buffer for a file an agent just wrote, holding what it was before,
    /// so the write becomes a reviewable change.
    pub fn before_agent_write(path: &Path, before: Option<&str>) -> Self {
        Self { path: path.to_path_buf(), buffer: Buffer::new(before.unwrap_or("")), unreadable: None }
    }

    /// Records an agent's write (already on disk) as its change.
    /// An unreadable file's buffer holds none of its text: nothing to record.
    pub fn apply_agent_write(&mut self, session: &str, before: Option<&str>, after: &str) -> Result<(), EditError> {
        if self.unreadable.is_some() {
            return Ok(());
        }
        self.buffer.apply_external(Author::Agent(session.to_string()), before.unwrap_or(""), after).map(|_| ())
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(why) = &self.unreadable {
            return Err(std::io::Error::other(why.clone()));
        }
        std::fs::write(&self.path, self.buffer.text())?;
        self.buffer.mark_saved();
        Ok(())
    }
}

#[test]
fn a_file_that_is_not_utf8_is_never_saved_over() {
    let dir = std::env::temp_dir().join(format!("yaat-buffers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let latin1 = dir.join("latin1.txt");
    std::fs::write(&latin1, b"caf\xe9\n").unwrap();
    let mut f = FileBuffer::load(&latin1);
    assert!(f.unreadable.is_some());
    assert!(f.save().is_err());
    assert_eq!(std::fs::read(&latin1).unwrap(), b"caf\xe9\n");

    let missing = FileBuffer::load(&dir.join("new.txt"));
    assert!(missing.unreadable.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}
