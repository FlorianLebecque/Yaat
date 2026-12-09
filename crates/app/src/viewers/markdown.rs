//! The `.md` preview tab: the file's Markdown, rendered, following its open
//! buffer so unsaved edits show as you type (Stele: project/yaat/
//! architecture/markdown-and-mermaid).

use gpui::{App, Context, Entity, ScrollEvent, SharedString, Subscription, Window, div, prelude::*, px};
use yaat_ui::components::ScrollArea;
use yaat_core::rendered::markdown::{self, Doc};
use yaat_ui::{
    Theme,
    theme::{fonts, metrics},
};

use crate::{
    editor::buffers::FileBuffer,
    render::markdown::{Markdown, render},
    shell::registry::{Module, Registry},
    render::text_select::Selectable,
    viewers::ViewerHost,
};

pub struct MarkdownModule;

impl Module for MarkdownModule {
    fn register(&self, r: &mut Registry) {
        r.viewer("markdown", "Markdown Preview", &["md", "markdown"], true, |host, cx| {
            cx.new(|cx| MarkdownView::new(host, cx)).into()
        });
        // The preview and agent replies draw Mermaid: agents check theirs.
        yaat_mermaid::tools::register(r.mcp());
    }
}

/// A readable column, centred in wide panes.
const MAX_WIDTH: f32 = 780.;

pub struct MarkdownView {
    /// The file's folder: its relative links are from there.
    dir: std::path::PathBuf,
    buffer: Option<Entity<FileBuffer>>,
    /// The buffer was asked for (it may still be None: the file is unreadable).
    attached: bool,
    src: String,
    doc: Doc,
    /// The buffer version `doc` was parsed from.
    version: Option<u64>,
    scroll: ScrollArea,
    select: Selectable,
    theme: Theme,
    _observe: Option<Subscription>,
}

impl MarkdownView {
    pub fn new(host: ViewerHost, cx: &mut Context<Self>) -> Self {
        // The workspace is building this tab: ask it for the buffer after.
        let me = cx.entity().downgrade();
        let theme = host.theme;
        let dir = host.path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        cx.defer(move |cx| {
            let buffer = host.buffer(cx);
            me.update(cx, |this, cx| this.attach(buffer, cx)).ok();
        });
        Self {
            dir,
            buffer: None,
            attached: false,
            src: String::new(),
            doc: Doc::default(),
            version: None,
            scroll: ScrollArea::new(22.),
            select: Selectable::new(cx),
            theme,
            _observe: None,
        }
    }

    fn attach(&mut self, buffer: Option<Entity<FileBuffer>>, cx: &mut Context<Self>) {
        self._observe = buffer.as_ref().map(|b| cx.observe(b, |this, _, cx| this.reparse(cx)));
        self.buffer = buffer;
        self.attached = true;
        self.reparse(cx);
        cx.notify();
    }

    fn reparse(&mut self, cx: &mut Context<Self>) {
        let Some(buffer) = &self.buffer else { return };
        let b = &buffer.read(cx).buffer;
        if self.version == Some(b.version()) {
            return;
        }
        self.version = Some(b.version());
        self.src = b.text();
        self.doc = markdown::parse(&self.src);
        cx.notify();
    }
}

impl Render for MarkdownView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        self.scroll.tick(window, cx);
        self.select.edge_scroll(&mut self.scroll, window);
        self.select.begin_frame(self.scroll.scroll.offset(), self.scroll.view_height(), window, cx);
        let pieces = self.select.group(0);
        let md = Markdown {
            src: &self.src,
            doc: &self.doc,
            theme: t,
            size: fonts::BODY + 1.,
            reveal: None,
            id: SharedString::from("md"),
            select: Some(&pieces),
            base: Some(&self.dir),
        };
        let body = render(&md, cx as &mut App);
        self.scroll
            .render(
                "markdown-preview",
                window,
                div()
                    .flex()
                    .justify_center()
                    .px(px(metrics::GAP * 3.))
                    .py(px(metrics::GAP * 2.5))
                    .child(div().w_full().max_w(px(MAX_WIDTH)).child(body))
                    .when(self.attached && self.buffer.is_none(), |d| d.child("This file could not be opened.")),
            )
            .child(self.select.mouse_layer(cx.entity_id()))
            .key_context(self.select.key_context())
            .track_focus(&self.select.focus_handle())
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .bg(t.editor)
            .font_family(t.style.font_ui)
            .text_color(t.text)
    }
}
