//! The file shown's encoding and line ending, in the status bar: a click on
//! the encoding reopens or saves the file in another, a click on the line
//! ending switches LF and CRLF.

use gpui::{App, IntoElement, ParentElement, div};
use yaat_core::{
    text::buffer::Author,
    text::text_file::{self, Format, LineEnding},
};

use crate::{
    editor,
    shell::registry::{Module, Registry, StatusSide},
};

/// The encodings offered: id (a WHATWG label), title, with a BOM.
const ENCODINGS: &[(&str, &str, bool)] = &[
    ("utf-8", "UTF-8", false),
    ("utf-8-bom", "UTF-8 with BOM", true),
    ("utf-16le", "UTF-16 LE", true),
    ("utf-16be", "UTF-16 BE", true),
    ("windows-1252", "Western (windows-1252)", false),
    ("iso-8859-15", "Western (ISO 8859-15)", false),
    ("iso-8859-2", "Central European (ISO 8859-2)", false),
    ("windows-1251", "Cyrillic (windows-1251)", false),
    ("koi8-r", "Cyrillic (KOI8-R)", false),
    ("shift_jis", "Japanese (Shift JIS)", false),
    ("euc-jp", "Japanese (EUC-JP)", false),
    ("gbk", "Chinese Simplified (GBK)", false),
    ("big5", "Chinese Traditional (Big5)", false),
    ("euc-kr", "Korean (EUC-KR)", false),
];

pub struct EncodingModule;

impl Module for EncodingModule {
    fn register(&self, r: &mut Registry) {
        r.status_item("files.encoding", StatusSide::Right, |_, cx| {
            let f = shown(cx)?;
            Some(div().child(f.0.label()).into_any_element())
        })
        .order(20)
        .command("files.encoding_menu");
        r.status_item("files.line_ending", StatusSide::Right, |_, cx| {
            let f = shown(cx)?;
            Some(div().child(f.1.label()).into_any_element())
        })
        .order(10)
        .command("files.toggle_line_ending");

        r.command("files.encoding_menu", "Change Encoding", |w, window, cx| w.open_status_menu("status.encoding", window, cx));
        r.submenu("status.encoding", "encoding.reopen", "Reopen with Encoding").group("1");
        r.submenu("status.encoding", "encoding.save", "Save with Encoding").group("2");
        for (order, &(id, title, bom)) in ENCODINGS.iter().enumerate() {
            let encoding = text_file::encoding_for(id.trim_end_matches("-bom")).expect("a known label");
            let format = Format { encoding, bom };
            r.command(&format!("files.reopen_as.{id}"), title, move |_, _, cx| reopen(format, cx));
            r.menu_command("encoding.reopen", &format!("files.reopen_as.{id}")).order(order as i32);
            r.command(&format!("files.save_as.{id}"), title, move |_, _, cx| save_as(format, cx));
            r.menu_command("encoding.save", &format!("files.save_as.{id}")).order(order as i32);
        }
        r.command("files.toggle_line_ending", "Switch Line Endings (LF / CRLF)", |_, _, cx| toggle_line_ending(cx));
    }
}

/// The format and line ending of the file shown; None without one.
fn shown(cx: &App) -> Option<(Format, LineEnding)> {
    let editor = editor::active(cx)?;
    let f = editor.read(cx).buffer().read(cx);
    if f.path.as_os_str().is_empty() {
        return None;
    }
    Some((f.format, text_file::line_ending(&f.buffer.text())))
}

/// Reads the file shown again from disk as `format`'s encoding. Unsaved
/// changes are replaced, as one step the user can undo.
fn reopen(format: Format, cx: &mut App) {
    let Some(editor) = editor::active(cx) else { return };
    editor.read(cx).buffer().clone().update(cx, |f, cx| {
        let decoded = std::fs::read(&f.path).map_err(|e| e.to_string()).and_then(|bytes| {
            text_file::decode_with(&bytes, format.encoding).map_err(|e| e.to_string())
        });
        match decoded {
            Ok((text, format)) => {
                let current = f.buffer.text();
                if current != text
                    && let Err(e) = f.buffer.apply_external(Author::User, &current, &text)
                {
                    return eprintln!("yaat: cannot reopen {}: {e:?}", f.path.display());
                }
                f.format = format;
                f.unreadable = None;
                cx.notify();
            }
            Err(e) => eprintln!("yaat: cannot reopen {} as {}: {e}", f.path.display(), format.label()),
        }
    });
}

/// Saves the file shown in `format`; it stays in it after.
fn save_as(format: Format, cx: &mut App) {
    let Some(editor) = editor::active(cx) else { return };
    editor.read(cx).buffer().clone().update(cx, |f, cx| {
        let before = std::mem::replace(&mut f.format, format);
        if let Err(e) = f.save() {
            f.format = before;
            eprintln!("yaat: cannot save {} as {}: {e}", f.path.display(), format.label());
        }
        cx.notify();
    });
}

/// Rewrites every line break of the file shown as the other kind.
fn toggle_line_ending(cx: &mut App) {
    let Some(editor) = editor::active(cx) else { return };
    editor.read(cx).buffer().clone().update(cx, |f, cx| {
        if f.unreadable.is_some() {
            return;
        }
        let current = f.buffer.text();
        let to = match text_file::line_ending(&current) {
            LineEnding::Lf => LineEnding::Crlf,
            LineEnding::Crlf => LineEnding::Lf,
        };
        let changes = text_file::line_ending_changes(&current, to);
        if !changes.is_empty()
            && let Err(e) = f.buffer.edit(Author::User, changes)
        {
            eprintln!("yaat: cannot change line endings of {}: {e:?}", f.path.display());
        }
        cx.notify();
    });
}
