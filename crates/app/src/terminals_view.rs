//! The Terminals tab: the open terminals, wherever their tabs are. A row shows
//! and focuses its terminal; the plus opens a new one.

use gpui::{Context, ElementId, EventEmitter, ScrollEvent, SharedString, Window, div, prelude::*, px};
use scroll_ui::{
    Theme,
    components::{PLUS_ICON, ScrollArea, icon_button},
    theme::{fonts, metrics, space},
};

use crate::layout::TabId;

/// A terminal tab, as the workspace sees it.
#[derive(Clone, PartialEq)]
pub struct OpenTerminal {
    pub tab: TabId,
    pub title: SharedString,
    /// Where its tab is: "editor", "left", "right" or "bottom".
    pub place: SharedString,
}

pub enum TerminalsEvent {
    Focus(TabId),
    New,
}

pub struct TerminalsView {
    open: Vec<OpenTerminal>,
    scroll: ScrollArea,
}

impl EventEmitter<TerminalsEvent> for TerminalsView {}

impl TerminalsView {
    pub fn new(theme: Theme) -> Self {
        Self { open: Vec::new(), scroll: ScrollArea::new(theme.style.row_h) }
    }

    pub fn set_open(&mut self, open: Vec<OpenTerminal>, cx: &mut Context<Self>) {
        if self.open != open {
            self.open = open;
            cx.notify();
        }
    }
}

impl Render for TerminalsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx.reduce_motion());
        let header = div()
            .h(px(t.style.row_h))
            .pl(px(metrics::GAP))
            // A button's edge lines up with the rows' hover fill.
            .pr(px(t.style.row_inset))
            .flex()
            .justify_between()
            .items_center()
            .font_family(t.style.font_label)
            .text_size(px(fonts::BODY - 1.))
            .text_color(t.text_faint)
            .child(t.style.label("Open").into_owned())
            .child(
                icon_button(&t, "new-terminal", PLUS_ICON, t.style.icon_button_small(), false)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TerminalsEvent::New))),
            );
        let rows: Vec<_> = self
            .open
            .iter()
            .map(|term| {
                let tab = term.tab;
                div()
                    .id(ElementId::NamedInteger("open-terminal".into(), tab))
                    .h(px(t.style.row_h))
                    .mx(px(t.style.row_inset))
                    .px(px(metrics::GAP - t.style.row_inset))
                    .rounded(px(t.style.row_radius))
                    .flex()
                    .items_center()
                    .gap(px(space::S8))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover))
                    .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(term.title.clone()))
                    .child(div().flex_none().text_color(t.text_faint).child(term.place.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(TerminalsEvent::Focus(tab))))
            })
            .collect();
        self.scroll
            .render(
                "terminals",
                window,
                div()
                    .py(px(t.style.row_inset))
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(rows.is_empty(), |d| {
                        d.child(div().px(px(metrics::GAP)).text_color(t.text_faint).child("No terminals"))
                    })
                    .children(rows),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}
