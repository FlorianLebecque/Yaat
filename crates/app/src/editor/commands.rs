//! The editor's commands and their keys, each run on the focused text field,
//! and the caret's position in the status bar.

use gpui::{Context, Window, div, prelude::*};
use yaat_core::text::editing::{Delete, Motion};

use super::{Editor, EditorEvent, EditorSettings, Mode, active, focused};
use crate::{
    shell::registry::{self, Module, Registry, StatusSide, TabKindDef},
    shell::tab::Item,
};

/// A file in the text editor: its path relative to the project root.
pub const FILE: &str = "file";

pub struct EditorModule;

impl Module for EditorModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<EditorSettings>();
        r.settings::<crate::editor::buffers::FilesSettings>();
        r.tab_kind(TabKindDef {
            id: FILE,
            panel: false,
            shows_file: true,
            title: std::rc::Rc::new(|kind, _, _| {
                kind.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
            }),
            build: std::rc::Rc::new(|w, tab, kind, cx| {
                let buffer = w.buffer_for(w.root().join(kind.path.as_deref()?), cx);
                let theme = w.theme();
                let editor = cx.new(|cx| Editor::new(buffer, theme, cx));
                if let Some(folds) = w.layout().folds.get(&tab) {
                    editor.update(cx, |e, _| e.restore_folds(folds));
                }
                let sub = cx.subscribe(&editor, move |this, _, event, cx| match event {
                    // Go to definition in another file opens it there.
                    EditorEvent::OpenAt { path, at, encoding } => this.open_file_at(path, *at, *encoding, cx),
                    EditorEvent::Folds(lines) => this.edit_layout(
                        |l| {
                            if lines.is_empty() {
                                l.folds.remove(&tab);
                            } else {
                                l.folds.insert(tab, lines.clone());
                            }
                        },
                        cx,
                    ),
                    EditorEvent::References { symbol, found, encoding } => {
                        this.show_references(symbol, found, *encoding, cx)
                    }
                    EditorEvent::ApplyEdits { files, encoding } => this.apply_server_edits(files, *encoding, cx),
                    _ => {}
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&editor, cx))
            }),
        });
        // Where the caret is, in the file shown: "Ln 12, Col 5", with what is selected.
        r.status_item("editor.position", StatusSide::Right, |_, cx| {
            let editor = active(cx)?;
            let e = editor.read(cx);
            let b = &e.buffer.read(cx).buffer;
            let head = e.edit.primary().head;
            let line = b.line_of(head);
            let col = b.slice(b.line_start(line)..head).chars().count();
            let selected: usize = e.edit.selections().iter().map(|s| b.slice(s.range()).chars().count()).sum();
            let n = e.edit.selections().len();
            let mut label = if n > 1 { format!("{n} selections") } else { format!("Ln {}, Col {}", line + 1, col + 1) };
            if selected > 0 {
                label.push_str(&format!(" ({selected} selected)"));
            }
            Some(div().child(label).into_any_element())
        })
        .order(30)
        .command("edit.go_to_line");
        // Editing commands act on the focused text field; their keys are
        // bound in its `TextEdit` key context only.
        let motions: [(&str, &str, &str, Motion); 12] = [
            ("left", "Left", "left", Motion::Left),
            ("right", "Right", "right", Motion::Right),
            ("up", "Up", "up", Motion::Up),
            ("down", "Down", "down", Motion::Down),
            ("word_left", "Word Left", "ctrl-left", Motion::WordLeft),
            ("word_right", "Word Right", "ctrl-right", Motion::WordRight),
            ("line_start", "Line Start", "home", Motion::LineStart),
            ("line_end", "Line End", "end", Motion::LineEnd),
            ("doc_start", "Document Start", "ctrl-home", Motion::DocStart),
            ("doc_end", "Document End", "ctrl-end", Motion::DocEnd),
            ("page_up", "Page Up", "pageup", Motion::PageUp(0)),
            ("page_down", "Page Down", "pagedown", Motion::PageDown(0)),
        ];
        for (id, title, key, m) in motions {
            edit_command(r, &format!("edit.move_{id}"), &format!("Move {title}"), key, move |e, _, cx| e.motion(m, false, cx));
            edit_command(r, &format!("edit.select_{id}"), &format!("Select {title}"), &format!("shift-{key}"), move |e, _, cx| {
                e.motion(m, true, cx)
            });
        }
        let deletes: [(&str, &str, &str, Delete); 4] = [
            ("backspace", "Delete Back", "backspace", Delete::Back),
            ("delete", "Delete Forward", "delete", Delete::Forward),
            ("delete_word_back", "Delete Word Back", "ctrl-backspace", Delete::WordBack),
            ("delete_word_forward", "Delete Word Forward", "ctrl-delete", Delete::WordForward),
        ];
        for (id, title, key, d) in deletes {
            edit_command(r, &format!("edit.{id}"), title, key, move |e, _, cx| e.delete(d, cx));
        }
        edit_command(r, "edit.newline", "New Line", "enter", |e, _, cx| e.enter(cx));
        edit_command(r, "edit.newline_always", "New Line", "shift-enter", |e, _, cx| e.newline(cx));
        edit_command(r, "edit.cancel", "Cancel", "escape", |e, _, cx| e.escape(cx));
        edit_command(r, "edit.tab", "Indent", "tab", |e, window, cx| e.tab(window, cx));
        edit_command(r, "edit.tab_back", "Outdent", "shift-tab", |e, window, cx| e.tab_back(window, cx));
        edit_command(r, "edit.toggle_comment", "Toggle Line Comment", "ctrl-/", |e, _, cx| e.toggle_comment(cx));
        edit_command(r, "edit.copy", "Copy", "ctrl-c", |e, _, cx| e.copy(false, cx));
        edit_command(r, "edit.cut", "Cut", "ctrl-x", |e, _, cx| e.copy(true, cx));
        edit_command(r, "edit.paste", "Paste", "ctrl-v", |e, _, cx| e.paste(cx));
        edit_command(r, "edit.select_all", "Select All", "ctrl-a", |e, _, cx| e.select_all(cx));
        // More carets: each edits like the first.
        edit_command(r, "edit.add_caret_above", "Add Caret Above", "ctrl-alt-up", |e, _, cx| e.add_carets(|s, b| s.add_caret_vertical(b, false), cx));
        edit_command(r, "edit.add_caret_below", "Add Caret Below", "ctrl-alt-down", |e, _, cx| e.add_carets(|s, b| s.add_caret_vertical(b, true), cx));
        edit_command(r, "edit.select_next_occurrence", "Select Next Occurrence", "ctrl-d", |e, _, cx| {
            e.add_carets(|s, b| s.select_next_occurrence(b), cx)
        });
        edit_command(r, "edit.select_all_occurrences", "Select All Occurrences", "ctrl-shift-l", |e, _, cx| {
            e.add_carets(|s, b| {
                s.select_all_occurrences(b);
                None
            }, cx)
        });
        edit_command(r, "edit.undo", "Undo", "ctrl-z", |e, _, cx| e.undo(false, cx));
        edit_command(r, "edit.redo", "Redo", "ctrl-shift-z", |e, _, cx| e.undo(true, cx));
        edit_command(r, "edit.redo_alt", "Redo", "ctrl-y", |e, _, cx| e.undo(true, cx));
        edit_command(r, "file.save", "Save", "ctrl-s", |e, _, cx| {
            let settings: EditorSettings = registry::settings(cx, e.language);
            if settings.format_on_save { e.format(true, cx) } else { e.save(cx) }
        });
        edit_command(r, "edit.format", "Format Document", "ctrl-shift-i", |e, _, cx| e.format(false, cx));
        // From the keyboard in a file, or a click on the caret's position in the status bar.
        r.command("edit.go_to_line", "Go to Line", |_, window, cx| {
            let editor = focused(window, cx).filter(|e| e.read(cx).mode == Mode::File).or_else(|| active(cx));
            if let Some(editor) = editor {
                editor.update(cx, |e, cx| e.open_go_to_line(window, cx));
            }
        })
        .key("ctrl-g");
        edit_command(r, "edit.fold", "Fold", "ctrl-{", |e, _, cx| e.fold(cx));
        edit_command(r, "edit.unfold", "Unfold", "ctrl-}", |e, _, cx| e.unfold(cx));
        edit_command(r, "edit.fold_all", "Fold All", "ctrl-k ctrl-0", |e, _, cx| e.fold_all(true, cx));
        edit_command(r, "edit.unfold_all", "Unfold All", "ctrl-k ctrl-j", |e, _, cx| e.fold_all(false, cx));
        edit_command(r, "edit.go_to_definition", "Go to Definition", "f12", |e, _, cx| {
            let at = e.edit.primary().head;
            e.definition_at(at, cx)
        });
        edit_command(r, "edit.rename", "Rename Symbol", "f2", |e, window, cx| {
            let at = e.edit.primary().head;
            e.rename_at(at, window, cx)
        });
        edit_command(r, "edit.complete", "Suggest Completions", "ctrl-space", |e, _, cx| e.request_completion(None, cx));
        edit_command(r, "edit.code_actions", "Code Actions…", "ctrl-.", |e, window, cx| {
            if e.mode == Mode::File {
                e.code_actions(window, cx)
            }
        });
        edit_command(r, "edit.find_references", "Find References", "shift-f12", |e, _, cx| {
            let at = e.edit.primary().head;
            e.references_at(at, cx)
        });
    }
}

/// Registers a command run on the focused text field.
fn edit_command(
    r: &mut Registry,
    id: &str,
    title: &str,
    key: &str,
    run: impl Fn(&mut Editor, &mut Window, &mut Context<Editor>) + 'static,
) {
    r.command(id, title, move |_, window, cx| {
        if let Some(editor) = focused(window, cx) {
            editor.update(cx, |e, cx| run(e, window, cx));
        }
    })
    .key(key)
    .key_context("TextEdit");
}
