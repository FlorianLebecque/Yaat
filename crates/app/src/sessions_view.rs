//! The Agents tab: the open agent sessions, then the project's past ones,
//! Claude Code's and OpenCode's, newest first. A past one reopens in a new
//! agent tab.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use gpui::{Context, ElementId, EventEmitter, ScrollEvent, SharedString, Window, div, prelude::*, px};
use yaat_agent::{StoredSession, acp, claude::history};
use yaat_ui::{
    Theme,
    components::{PLUS_ICON, ScrollArea, icon_button},
    theme::{fonts, metrics, space},
};

use crate::{agent_view::Backend, layout::TabId};

/// An agent tab, as the workspace sees it.
#[derive(Clone, PartialEq)]
pub struct OpenAgent {
    pub tab: TabId,
    pub title: SharedString,
    pub session: Option<String>,
}

pub enum SessionsEvent {
    Focus(TabId),
    Reopen(String),
    New,
}

pub struct SessionsView {
    root: PathBuf,
    open: Vec<OpenAgent>,
    /// Keyed as saved (`agent_view::Backend::key`).
    stored: Vec<StoredSession>,
    scroll: ScrollArea,
    theme: Theme,
}

impl EventEmitter<SessionsEvent> for SessionsView {}

impl SessionsView {
    pub fn new(root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut view = Self { root, open: Vec::new(), stored: Vec::new(), scroll: ScrollArea::new(theme.style.row_h), theme };
        view.reload(cx);
        view
    }

    /// The agent tabs changed (one opened, closed, or started its session):
    /// the stored list may have too.
    pub fn set_open(&mut self, open: Vec<OpenAgent>, cx: &mut Context<Self>) {
        if self.open != open {
            self.open = open;
            self.reload(cx);
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let stored = cx
                .background_spawn(async move {
                    let mut all = history::sessions(&root);
                    all.extend(acp::opencode_sessions(&root).into_iter().map(|s| StoredSession {
                        id: Backend::OpenCode.key(&s.id),
                        ..s
                    }));
                    all.sort_by_key(|s| std::cmp::Reverse(s.modified));
                    all
                })
                .await;
            this.update(cx, |this, cx| {
                this.stored = stored;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn header(&self, label: &'static str) -> gpui::Div {
        div()
            .h(px(self.theme.style.row_h))
            .pl(px(metrics::GAP))
            // A button's edge lines up with the rows' hover fill.
            .pr(px(self.theme.style.row_inset))
            .flex()
            .justify_between()
            .items_center()
            .font_family(self.theme.style.font_label)
            .text_size(px(fonts::BODY - 1.))
            .text_color(self.theme.text_faint)
            .child(self.theme.style.label(label).into_owned())
    }

    fn row(&self, id: ElementId, title: SharedString, detail: SharedString) -> gpui::Stateful<gpui::Div> {
        let t = self.theme;
        div()
            .id(id)
            .h(px(t.style.row_h))
            .mx(px(t.style.row_inset))
            .px(px(metrics::GAP - t.style.row_inset))
            .rounded(px(t.style.row_radius))
            .flex()
            .items_center()
            .gap(px(space::S8))
            .cursor_pointer()
            .hover(|d| d.bg(t.card_hover))
            .child(div().flex_1().min_w_0().truncate().text_color(t.text).child(title))
            .child(div().flex_none().text_color(t.text_faint).child(detail))
    }
}

/// "now", "5m", "3h", "2d" ago.
fn ago(at: SystemTime) -> String {
    let s = SystemTime::now().duration_since(at).unwrap_or(Duration::ZERO).as_secs();
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        self.scroll.tick(window, cx.reduce_motion());
        let open = self.open.iter().map(|a| {
            let tab = a.tab;
            self.row(ElementId::NamedInteger("open-agent".into(), tab), a.title.clone(), "open".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Focus(tab))))
        });
        let past = self.stored.iter().filter(|s| !self.open.iter().any(|a| a.session.as_ref() == Some(&s.id)));
        let past = past.map(|s| {
            let id = s.id.clone();
            let title = s.title.lines().next().unwrap_or("").to_string();
            let detail = match Backend::from_key(&id).0 {
                Backend::Claude => ago(s.modified),
                b => format!("{} · {}", b.name(), ago(s.modified)),
            };
            self.row(ElementId::Name(format!("stored-{id}").into()), title.into(), detail.into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionsEvent::Reopen(id.clone()))))
        });
        let past: Vec<_> = past.collect();
        self.scroll
            .render(
                "sessions",
                window,
                div()
                    .py(px(self.theme.style.row_inset))
                    .flex()
                    .flex_col()
                    .child(self.header("Open").child(
                        icon_button(&self.theme, "new-agent", PLUS_ICON, self.theme.style.icon_button_small(), false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(SessionsEvent::New))),
                    ))
                    .children(open)
                    .child(self.header("History"))
                    .when(past.is_empty(), |d| {
                        d.child(div().px(px(metrics::GAP)).text_color(self.theme.text_faint).child("No past sessions"))
                    })
                    .children(past),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .font_family(self.theme.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_buckets() {
        let now = SystemTime::now();
        assert_eq!(ago(now), "now");
        assert_eq!(ago(now - Duration::from_secs(300)), "5m");
        assert_eq!(ago(now - Duration::from_secs(7200)), "2h");
        assert_eq!(ago(now - Duration::from_secs(3 * 86400)), "3d");
    }
}
