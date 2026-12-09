//! Code actions (Gitea #1): Ctrl . asks the language server for the fixes
//! and refactorings at the selection, given the problems under it, and lists
//! them in a menu at the caret, the server's preferred fix first. Picking one
//! makes its edits through the workspace, as a rename does, then runs its
//! command, whose own edits come back as the server's `workspace/applyEdit`.

use std::{cell::RefCell, rc::Rc};

use gpui::{Context, Entity, Subscription, Window, point, prelude::*, px};
use yaat_lsp::{CodeAction, Range};
use yaat_ui::{
    menu::{At, MenuEvent, MenuRow, MenuStack},
    theme::space,
};

use super::{Editor, EditorEvent};
use crate::lang::lsp::Lsp;

const MENU: &str = "code-actions";

/// The menu, made the first time actions are asked for, and what it lists.
pub(super) struct Actions {
    menu: Entity<MenuStack>,
    /// None while the server is asked.
    shown: Rc<RefCell<Option<Vec<CodeAction>>>>,
    _events: Subscription,
}

/// The order they are listed in: the preferred fix, other fixes, then
/// refactorings and source actions; disabled ones last.
fn rank(a: &CodeAction) -> (bool, bool, u8) {
    let kind = a.kind.as_deref().unwrap_or("");
    let group = if kind.starts_with("quickfix") {
        0
    } else if kind.starts_with("refactor") {
        1
    } else if kind.starts_with("source") {
        2
    } else {
        1
    };
    (a.disabled.is_some(), !a.preferred, group)
}

/// A row: its title, and what kind it is on the right (or why it is off).
fn row(a: &CodeAction) -> MenuRow {
    let kind = a.kind.as_deref().unwrap_or("");
    let label = match kind.split('.').next() {
        Some("quickfix") => "fix",
        Some("refactor") => "refactor",
        Some("source") => "source",
        _ => "",
    };
    match &a.disabled {
        Some(why) => MenuRow::note(a.title.clone()).keys(Some(why.clone())),
        None => MenuRow::new(a.title.clone()).keys((!label.is_empty()).then_some(label)),
    }
}

impl Editor {
    /// Ctrl .: asks for the actions at the selection and lists them at the caret.
    pub(super) fn code_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let encoding = client.encoding();
        let sel = self.edit.primary();
        let (from, to) = (sel.anchor.min(sel.head), sel.anchor.max(sel.head));
        let text = self.buffer.read(cx).buffer.text();
        let range = Range {
            start: yaat_lsp::to_position(&text, from, encoding),
            end: yaat_lsp::to_position(&text, to, encoding),
        };
        // The problems the selection touches, for the server's fixes.
        let problems: Vec<_> = Lsp::global(cx)
            .map(|lsp| {
                let lsp = lsp.read(cx);
                lsp.diagnostics(&path).iter().filter(|d| d.range.start <= range.end && range.start <= d.range.end).cloned().collect()
            })
            .unwrap_or_default();
        let Some(bounds) = self.offset_bounds(sel.head, window, cx) else { return };
        let at = bounds.bottom_left() + point(-px(space::S6), px(space::S4));
        self.hide_hover(cx);
        let actions = self.actions_menu(window, cx);
        *actions.shown.borrow_mut() = None;
        actions.menu.update(cx, |m, cx| m.open(MENU, At::Point(at), cx));
        let (menu, shown) = (actions.menu.clone(), actions.shown.clone());
        cx.spawn(async move |_, cx| {
            let mut found = client.code_actions(&path, range, &problems).await.unwrap_or_default();
            found.sort_by_key(rank);
            *shown.borrow_mut() = Some(found);
            menu.update(cx, |m, cx| {
                m.highlight_first(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The menu, made once per editor.
    fn actions_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) -> &Actions {
        if self.actions.is_none() {
            let shown: Rc<RefCell<Option<Vec<CodeAction>>>> = Rc::default();
            let rows = shown.clone();
            let menu = cx.new(|cx| {
                MenuStack::new(
                    move |_, _| match &*rows.borrow() {
                        None => vec![vec![MenuRow::note("Asking the language server…")]],
                        Some(found) if found.is_empty() => vec![vec![MenuRow::note("No code actions here")]],
                        Some(found) => vec![found.iter().map(row).collect()],
                    },
                    cx,
                )
            });
            let events = cx.subscribe_in(&menu, window, |e, _, event, window, cx| {
                match event {
                    MenuEvent::Chosen { row, .. } => {
                        let chosen = e.actions.as_ref().and_then(|a| a.shown.borrow().as_ref()?.get(*row).cloned());
                        if let Some(action) = chosen.filter(|a| a.disabled.is_none()) {
                            e.apply_code_action(action, cx);
                        }
                    }
                    MenuEvent::Dismissed | MenuEvent::Sideways { .. } => {}
                }
                // The keys come back to the text.
                window.focus(&e.focus, cx);
            });
            self.actions = Some(Actions { menu, shown, _events: events });
        }
        self.actions.as_ref().unwrap()
    }

    /// Makes `action`'s edits (asked for first if the server left them
    /// out), then has the server run its command.
    fn apply_code_action(&mut self, action: CodeAction, cx: &mut Context<Self>) {
        let path = self.buffer.read(cx).path.clone();
        let Some(client) = Lsp::global(cx).and_then(|lsp| lsp.read(cx).client(&path)) else { return };
        let encoding = client.encoding();
        cx.spawn(async move |this, cx| {
            let Ok(action) = client.resolve_code_action(action).await else { return };
            if !action.edits.is_empty() {
                let files = action.edits.clone();
                if this.update(cx, |_, cx| cx.emit(EditorEvent::ApplyEdits { files, encoding })).is_err() {
                    return;
                }
            }
            if let Some(command) = &action.command
                && let Err(e) = client.execute_command(command).await
            {
                eprintln!("yaat: code action {:?}: {e:#}", action.title);
            }
        })
        .detach();
    }

    /// The menu's element, drawn over everything while open.
    pub(super) fn render_actions(&self) -> Option<Entity<MenuStack>> {
        self.actions.as_ref().map(|a| a.menu.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn action(title: &str, kind: &str, preferred: bool, disabled: bool) -> CodeAction {
        CodeAction {
            title: title.into(),
            kind: Some(kind.into()),
            preferred,
            disabled: disabled.then(|| "no".to_string()),
            edits: Vec::new(),
            command: None,
            raw: Value::Null,
        }
    }

    #[test]
    fn the_preferred_fix_leads_and_disabled_actions_trail() {
        let mut all = vec![
            action("off", "quickfix", true, true),
            action("organize", "source.organizeImports", false, false),
            action("extract", "refactor.extract", false, false),
            action("fix", "quickfix", false, false),
            action("best", "quickfix", true, false),
        ];
        all.sort_by_key(rank);
        let titles: Vec<&str> = all.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["best", "fix", "extract", "organize", "off"]);
        assert_eq!(row(&all[2]).keys.as_deref(), Some("refactor"));
        assert!(!row(&all[4]).enabled);
    }
}
