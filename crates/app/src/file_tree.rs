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
    const FIELDS: &'static [scroll_core::settings::Field] = {
        use scroll_core::settings::{Field, Kind};
        &[
            Field { key: "show_hidden", title: "Show hidden files", help: "Names starting with a dot.", kind: Kind::Toggle },
            Field { key: "exclude", title: "Exclude", help: "Names never shown, at any depth.", kind: Kind::List },
        ]
    };
}

pub struct FileTreeModule;

impl Module for FileTreeModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<FileTreeSettings>();
    }
}
use scroll_ui::{
    Theme,
    scroll::SmoothScroll,
    theme::{fonts, metrics},
};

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
    /// The view's height at the last paint, for revealing rows.
    view_h: std::rc::Rc<std::cell::Cell<f32>>,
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
            scroll: SmoothScroll::new(theme.style.row_h),
            view_h: Default::default(),
            theme,
        };
        view.update_bounds();
        view
    }

    pub fn expanded(&self) -> Vec<PathBuf> {
        self.tree.expanded().map(Path::to_path_buf).collect()
    }

    /// Opens the folders above `path`, glides its row into view and selects
    /// it.
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(ix) = self.tree.reveal(path) else { return };
        self.update_bounds();
        // A tree not drawn yet (just made) has no height: assume a screenful.
        let height = Some(self.view_h.get()).filter(|h| *h > 0.).unwrap_or(600.);
        let row_h = self.row_h();
        self.scroll.reveal(ix as f32 * row_h, height, row_h * 2., Instant::now());
        self.selected = Some(path.to_path_buf());
        cx.emit(FileTreeEvent::ExpandedChanged);
        cx.notify();
    }

    /// Re-reads the folders from disk (something was created, moved or
    /// trashed), keeping what is expanded.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.tree.refresh();
        self.update_bounds();
        cx.notify();
    }

    pub fn set_selected(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.selected != path {
            self.selected = path;
            cx.notify();
        }
    }

    /// A row's height: the theme's.
    fn row_h(&self) -> f32 {
        self.theme.style.row_h
    }

    fn update_bounds(&mut self) {
        self.scroll.set_line_height(self.row_h());
        self.scroll.set_max(self.tree.rows().len().saturating_sub(1) as f32 * self.row_h());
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
        let dy = -event.delta.pixel_delta(px(self.row_h())).y.as_f32();
        if dy != 0. {
            self.scroll.scroll_by(dy, event.delta.precise(), Instant::now());
        }
        if event.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
        }
        cx.notify();
    }
}

impl Render for FileTreeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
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
        let (pad, row_h, row_radius) = (t.style.row_inset, t.style.row_h, t.style.row_radius);
        let rows = self.tree.rows();
        let first = ((offset - pad) / row_h).floor().max(0.) as usize;
        let visible = (window.viewport_size().height.as_f32() / row_h).ceil() as usize + 2;
        let last = (first + visible).min(rows.len());
        let left = metrics::GAP;

        let items = (first..last).map(|ix| {
            let row = &rows[ix];
            let selected = self.selected.as_ref() == Some(&row.entry.path);
            let guides = (0..row.depth).map(|d| {
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(px(left - pad + d as f32 * INDENT + INDENT / 2. - 0.5))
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
                .h(px(row_h))
                .mx(px(pad))
                .rounded(px(row_radius))
                .flex()
                .items_center()
                .pl(px(left - pad + row.depth as f32 * INDENT))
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
                        .text_size(px(fonts::MICRO))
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
            .child({
                let view_h = self.view_h.clone();
                gpui::canvas(move |b, _, _| view_h.set(b.size.height.as_f32()), |_, _, _, _| {})
                    .absolute()
                    .size_full()
            })
            .font_family(t.style.font_ui)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
            .child(
                div()
                    .absolute()
                    .left(px(0.))
                    .right(px(0.))
                    .top(px(pad + first as f32 * row_h - offset))
                    .flex()
                    .flex_col()
                    .children(items),
            )
    }
}
