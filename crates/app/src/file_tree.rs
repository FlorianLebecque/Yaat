//! The file tree tab: folders expand in place, with indent guides. Scrolls
//! with the same glide-and-snap as the editor, a row at a time.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{
    Context, ElementId, EventEmitter, ScrollEvent, TouchPhase, Window, div, prelude::*, px,
};
use scroll_core::{project::ListOptions, tree::FileTree};
use serde::{Deserialize, Serialize};

use crate::registry::{self, Module, Registry};

/// `"file_tree"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileTreeSettings {
    /// Show names starting with a dot.
    pub show_hidden: bool,
    /// Names never shown, at any depth.
    pub exclude: Vec<String>,
}

impl Default for FileTreeSettings {
    fn default() -> Self {
        let d = ListOptions::default();
        Self { show_hidden: d.show_hidden, exclude: d.exclude }
    }
}

impl scroll_core::settings::Settings for FileTreeSettings {
    const NAMESPACE: &'static str = "file_tree";
}

pub struct FileTreeModule;

impl Module for FileTreeModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<FileTreeSettings>();
    }
}
use scroll_ui::{
    Theme,
    scroll::{self, SmoothScroll},
    theme::{fonts, metrics},
};

const ROW_H: f32 = 26.;
const INDENT: f32 = 14.;

pub enum FileTreeEvent {
    Open(PathBuf),
    /// Folders were expanded or collapsed: the layout saves them.
    ExpandedChanged,
    /// A row was right-clicked, at this window position.
    ContextMenu { path: PathBuf, is_dir: bool, position: gpui::Point<gpui::Pixels> },
}

pub struct FileTreeView {
    tree: FileTree,
    /// The file shown in the last-used editor pane.
    selected: Option<PathBuf>,
    scroll: SmoothScroll,
    scroll_generation: usize,
    theme: Theme,
}

impl EventEmitter<FileTreeEvent> for FileTreeView {}

impl FileTreeView {
    pub fn new(root: PathBuf, expanded: &[PathBuf], theme: Theme) -> Self {
        let mut tree = FileTree::new(root);
        tree.set_expanded(expanded.iter().map(PathBuf::as_path));
        let mut view = Self {
            tree,
            selected: None,
            scroll: SmoothScroll::new(ROW_H),
            scroll_generation: 0,
            theme,
        };
        view.update_bounds();
        view
    }

    pub fn expanded(&self) -> Vec<PathBuf> {
        self.tree.expanded().map(Path::to_path_buf).collect()
    }

    pub fn set_selected(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.selected != path {
            self.selected = path;
            cx.notify();
        }
    }

    fn update_bounds(&mut self) {
        self.scroll.set_max(self.tree.rows().len().saturating_sub(1) as f32 * ROW_H);
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.tree.rows().get(ix) else { return };
        let path = row.entry.path.clone();
        if row.entry.is_dir {
            self.tree.toggle(&path);
            self.update_bounds();
            cx.emit(FileTreeEvent::ExpandedChanged);
            cx.notify();
        } else {
            cx.emit(FileTreeEvent::Open(path));
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = -event.delta.pixel_delta(px(ROW_H)).y.as_f32();
        if dy != 0. {
            self.scroll.scroll_by(dy, event.delta.precise(), Instant::now());
        }
        self.scroll_generation += 1;
        if event.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
        } else {
            let generation = self.scroll_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(scroll::SETTLE_AFTER).await;
                this.update(cx, |this, cx| {
                    if this.scroll_generation == generation {
                        this.scroll.settle();
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }
}

impl Render for FileTreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings: FileTreeSettings = registry::settings(cx, None);
        self.tree.set_options(ListOptions { show_hidden: settings.show_hidden, exclude: settings.exclude });
        self.update_bounds();
        if self.scroll.tick(Instant::now()) {
            if cx.reduce_motion() {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        let t = self.theme;
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        let pad = metrics::ROW_INSET;
        let rows = self.tree.rows();
        let first = ((offset - pad) / ROW_H).floor().max(0.) as usize;
        let visible = (window.viewport_size().height.as_f32() / ROW_H).ceil() as usize + 2;
        let last = (first + visible).min(rows.len());
        let left = metrics::GAP;

        let items = (first..last).map(|ix| {
            let row = &rows[ix];
            let selected = self.selected.as_ref() == Some(&row.entry.path);
            let guides = (0..row.depth).map(|d| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(left - metrics::ROW_INSET + d as f32 * INDENT + INDENT / 2. - 0.5))
                    .w(px(1.))
                    .bg(t.hairline)
            });
            let chevron = match (row.entry.is_dir, row.expanded) {
                (true, true) => "▾",
                (true, false) => "▸",
                (false, _) => "",
            };
            div()
                .id(ElementId::NamedInteger("tree-row".into(), ix as u64))
                .relative()
                .h(px(ROW_H))
                .mx(px(metrics::ROW_INSET))
                .rounded(px(metrics::ROW_RADIUS))
                .flex()
                .items_center()
                .pl(px(left - metrics::ROW_INSET + row.depth as f32 * INDENT))
                .cursor_pointer()
                .text_size(px(fonts::BODY))
                .text_color(if row.entry.is_dir { t.text } else { t.text_muted })
                .hover(|d| d.bg(t.card_hover))
                .when(selected, |d| d.bg(t.accent_fill).text_color(t.text))
                .children(guides)
                .child(
                    div()
                        .w(px(INDENT))
                        .flex_none()
                        .text_size(px(10.))
                        .text_color(t.text_faint)
                        .child(chevron),
                )
                .child(div().whitespace_nowrap().child(row.entry.name.clone()))
                .on_click(cx.listener(move |this, _, _, cx| this.click(ix, cx)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        if let Some(row) = this.tree.rows().get(ix) {
                            let (path, is_dir) = (row.entry.path.clone(), row.entry.is_dir);
                            cx.emit(FileTreeEvent::ContextMenu { path, is_dir, position: e.position });
                        }
                    }),
                )
        });

        div()
            .id("file-tree")
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(fonts::UI)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(pad + first as f32 * ROW_H - offset))
                    .flex()
                    .flex_col()
                    .children(items),
            )
    }
}
