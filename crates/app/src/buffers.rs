//! Open files as shared `core::Buffer`s: every view of a file and every agent
//! write go through the same buffer, so reviews and undo see one history.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use yaat_core::{
    buffer::{Author, Buffer, EditError},
    text_file::{self, Format},
};

/// `"files"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesSettings {
    /// What a file that is not UTF-8 (and has no BOM) is read as.
    pub encoding: String,
}

impl Default for FilesSettings {
    fn default() -> Self {
        Self { encoding: "windows-1252".into() }
    }
}

impl FilesSettings {
    /// The fallback encoding; an unknown name reads as windows-1252.
    pub fn fallback(&self) -> &'static encoding_rs::Encoding {
        text_file::encoding_for(&self.encoding).unwrap_or(encoding_rs::WINDOWS_1252)
    }
}

impl yaat_core::settings::Settings for FilesSettings {
    const NAMESPACE: &'static str = "files";
    const FIELDS: &'static [yaat_core::settings::Field] = &[yaat_core::settings::Field {
        key: "encoding",
        title: "Fallback encoding",
        help: "What a file that is not UTF-8 is read as: windows-1252 (Latin-1), iso-8859-15, shift_jis, gbk…",
        kind: yaat_core::settings::Kind::Text { placeholder: "windows-1252" },
    }];
}

pub struct FileBuffer {
    pub path: PathBuf,
    pub buffer: Buffer,
    /// How the file is stored: saving writes it back the same way.
    pub format: Format,
    /// Why the file could not be read as text (binary, no permission): its
    /// buffer stays empty and read-only, and is never saved over it.
    pub unreadable: Option<String>,
}

impl FileBuffer {
    /// A buffer with no file behind it: the agent prompt.
    pub fn scratch() -> Self {
        Self { path: PathBuf::new(), buffer: Buffer::new(""), format: Format::default(), unreadable: None }
    }

    /// A file's text, in its encoding (`fallback` when it is not UTF-8); a
    /// missing file is empty, to be created on save.
    pub fn load(path: &Path, fallback: &'static encoding_rs::Encoding) -> Self {
        let (text, format, unreadable) = match std::fs::read(path) {
            Ok(bytes) => match text_file::decode(&bytes, fallback) {
                Ok((text, format)) => (text, format, None),
                Err(why) => (String::new(), Format::default(), Some(why.to_string())),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (String::new(), Format::default(), None),
            Err(e) => (String::new(), Format::default(), Some(format!("This file cannot be read: {e}."))),
        };
        Self { path: path.to_path_buf(), buffer: Buffer::new(&text), format, unreadable }
    }

    /// A buffer for a file an agent just wrote, holding what it was before,
    /// so the write becomes a reviewable change.
    pub fn before_agent_write(path: &Path, before: Option<&str>) -> Self {
        Self {
            path: path.to_path_buf(),
            buffer: Buffer::new(before.unwrap_or("")),
            format: Format::default(),
            unreadable: None,
        }
    }

    /// Records an agent's write (already on disk) as its change.
    /// An unreadable file's buffer holds none of its text: nothing to record.
    pub fn apply_agent_write(&mut self, session: &str, before: Option<&str>, after: &str) -> Result<(), EditError> {
        if self.unreadable.is_some() {
            return Ok(());
        }
        self.buffer.apply_external(Author::Agent(session.to_string()), before.unwrap_or(""), after).map(|_| ())
    }

    /// Takes the file's text from disk again (git rewrote it), as one step
    /// the user can undo; unsaved changes go. A file now gone is left as is.
    pub fn reload(&mut self) {
        let Ok(bytes) = std::fs::read(&self.path) else { return };
        let Ok((text, _)) = text_file::decode_as(&bytes, self.format) else { return };
        let current = self.buffer.text();
        if current != text && self.buffer.apply_external(Author::User, &current, &text).is_err() {
            return;
        }
        self.buffer.mark_saved();
    }

    pub fn save(&mut self) -> std::io::Result<()> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(why) = &self.unreadable {
            return Err(std::io::Error::other(why.clone()));
        }
        let bytes = text_file::encode(&self.buffer.text(), self.format).map_err(|c| {
            std::io::Error::other(format!("{} has no byte for {c:?}; save it in another encoding", self.format.label()))
        })?;
        std::fs::write(&self.path, bytes)?;
        self.buffer.mark_saved();
        Ok(())
    }
}

#[test]
fn files_save_back_in_their_encoding_and_binary_is_never_saved_over() {
    let dir = std::env::temp_dir().join(format!("yaat-buffers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let latin1 = dir.join("latin1.txt");
    std::fs::write(&latin1, b"caf\xe9\r\n").unwrap();
    let mut f = FileBuffer::load(&latin1, encoding_rs::WINDOWS_1252);
    assert_eq!(f.buffer.text(), "caf\u{e9}\r\n");
    f.save().unwrap();
    assert_eq!(std::fs::read(&latin1).unwrap(), b"caf\xe9\r\n");

    let binary = dir.join("a.bin");
    std::fs::write(&binary, b"\x7fELF\0\0").unwrap();
    let mut f = FileBuffer::load(&binary, encoding_rs::WINDOWS_1252);
    assert!(f.unreadable.is_some());
    assert!(f.save().is_err());
    assert_eq!(std::fs::read(&binary).unwrap(), b"\x7fELF\0\0");

    let missing = FileBuffer::load(&dir.join("new.txt"), encoding_rs::WINDOWS_1252);
    assert!(missing.unreadable.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}
