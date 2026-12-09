//! What a tab shows: a view behind the `Tab` trait, kept by the workspace as
//! an `Item` (the view and the handle it focuses).

use gpui::{AnyView, App, Entity, FocusHandle, Render};

/// A view shown in a tab.
pub trait Tab: Render {
    /// What takes the keyboard when the tab is brought up; none by default.
    fn focus_handle(&self, _cx: &App) -> Option<FocusHandle> {
        None
    }
}

/// A tab's view, as the workspace keeps it.
pub(crate) struct Item {
    pub view: AnyView,
    pub focus: Option<FocusHandle>,
}

impl Item {
    pub(crate) fn new<V: Tab>(entity: &Entity<V>, cx: &App) -> Item {
        let focus = Tab::focus_handle(entity.read(cx), cx);
        Item { view: entity.clone().into(), focus }
    }

    /// A view the workspace doesn't focus (a registered viewer's).
    pub(crate) fn any(view: AnyView) -> Item {
        Item { view, focus: None }
    }
}
