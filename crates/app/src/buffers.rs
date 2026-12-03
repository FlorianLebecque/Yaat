//! Open files as shared `core::Buffer`s: every view of a file and every agent
//! write go through the same buffer, so reviews and undo see one history.

use std::path::{Path, PathBuf};

use scroll_core::buffer::{Author, Buffer, EditError};

pub struct FileBuffer {
    pub path: PathBuf,
    pub buffer: Buffer,
}

impl FileBuffer {
    /// A buffer with no file behind it: the agent prompt.
    pub fn scratch() -> Self {
        Self { path: PathBuf::new(), buffer: Buffer::new("") }
    }

    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self { path: path.to_path_buf(), buffer: Buffer::new(&text) }
    }

    /// A buffer for a file an agent just wrote, holding what it was before,
    /// so the write becomes a reviewable change.
    pub fn before_agent_write(path: &Path, before: Option<&str>) -> Self {
        Self { path: path.to_path_buf(), buffer: Buffer::new(before.unwrap_or("")) }
    }

    /// Records an agent's write (already on disk) as its change.
    pub fn apply_agent_write(&mut self, session: &str, before: Option<&str>, after: &str) -> Result<(), EditError> {
        self.buffer.apply_external(Author::Agent(session.to_string()), before.unwrap_or(""), after).map(|_| ())
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        std::fs::write(&self.path, self.buffer.text())?;
        self.buffer.mark_saved();
        Ok(())
    }
}
