//! Open files as shared `core::Buffer`s: every view of a file and every agent
//! write go through the same buffer, so reviews and undo see one history.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use gpui::App;
use yaat_core::{
    text::buffer::{Author, Buffer, EditError, diff_changes},
    text::syntax::{Associations, Language},
    text::text_file::{self, Format},
};

use crate::shell::registry;

/// `"files"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilesSettings {
    /// What a file that is not UTF-8 (and has no BOM) is read as.
    pub encoding: String,
    /// `"*.ino: cpp"`: a language for files a glob matches.
    pub associations: Associations,
}

impl Default for FilesSettings {
    fn default() -> Self {
        Self { encoding: "windows-1252".into(), associations: Associations::default() }
    }
}

/// The language of the file at `path`: the associations' (`files.associations`),
/// else the one its name or extension gives.
pub fn language_of(path: &Path, cx: &App) -> Option<Language> {
    registry::settings::<FilesSettings>(cx, None).associations.language(path)
}

impl FilesSettings {
    /// The fallback encoding; an unknown name reads as windows-1252.
    pub fn fallback(&self) -> &'static encoding_rs::Encoding {
        text_file::encoding_for(&self.encoding).unwrap_or(encoding_rs::WINDOWS_1252)
    }
}

impl yaat_core::settings::Settings for FilesSettings {
    const NAMESPACE: &'static str = "files";
    const FIELDS: &'static [yaat_core::settings::Field] = &[
        yaat_core::settings::Field {
            key: "encoding",
            title: "Fallback encoding",
            help: "What a file that is not UTF-8 is read as: windows-1252 (Latin-1), iso-8859-15, shift_jis, gbk…",
            kind: yaat_core::settings::Kind::Text { placeholder: "windows-1252" },
        },
        yaat_core::settings::Field {
            key: "associations",
            title: "File types",
            help: "A language for files a glob matches, as \"*.ino: cpp\" or \"docs/**/*.txt: markdown\"; the first that matches wins.",
            kind: yaat_core::settings::Kind::List,
        },
    ];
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

    /// Puts back unsaved text kept from a session that closed: one user
    /// edit over the file's text, so it shows unsaved and undo goes back to
    /// what is on disk.
    pub fn restore(&mut self, text: &str) {
        if self.unreadable.is_some() {
            return;
        }
        let current = self.buffer.text();
        if current != text {
            let _ = self.buffer.edit(Author::User, diff_changes(&current, text));
        }
    }
}

/// The unsaved text of a project's files, kept so closing Yaat (or a crash)
/// loses nothing (Florian, 2026-12-08): written a moment after each change,
/// and on quit; read when the project opens, each file's put back when its
/// buffer is first loaded.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Backups(pub BTreeMap<PathBuf, String>);

impl Backups {
    /// Where `root`'s are kept, in Yaat's state folder.
    pub fn path(root: &Path) -> Option<PathBuf> {
        let name = root.to_string_lossy().replace('/', "%");
        Some(crate::shell::workspace::state_dir()?.join("unsaved").join(format!("{name}.json")))
    }

    pub fn load(file: &Path) -> Self {
        std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Writes them, or removes the file when nothing is unsaved.
    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if self.0.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(file, serde_json::to_vec(&self.0)?)
    }
}

#[test]
fn unsaved_text_comes_back_as_an_edit_to_undo() {
    let dir = std::env::temp_dir().join(format!("yaat-backups-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("a.rs");
    std::fs::write(&path, "fn a() {}\n").unwrap();
    let kept = dir.join("unsaved/p.json");
    let mut backups = Backups::default();
    backups.0.insert(path.clone(), "fn a() { b() }\n".into());
    backups.save(&kept).unwrap();
    let mut file = FileBuffer::load(&path, encoding_rs::WINDOWS_1252);
    file.restore(&Backups::load(&kept).0[&path]);
    assert_eq!(file.buffer.text(), "fn a() { b() }\n");
    assert!(file.buffer.is_dirty());
    file.buffer.undo(&Author::User).unwrap();
    assert_eq!(file.buffer.text(), "fn a() {}\n");
    // Nothing unsaved: the file goes.
    Backups::default().save(&kept).unwrap();
    assert!(!kept.exists());
    std::fs::remove_dir_all(dir).ok();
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
