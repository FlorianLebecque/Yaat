//! The file tree tab: folders expand in place, with indent guides. Scrolls
//! with the same glide-and-snap as the editor, a row at a time.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{
    AnyElement, Context, ElementId, Entity, EventEmitter, Hsla, ScrollEvent, Subscription, TouchPhase, Window, div,
    prelude::*, px,
};
use yaat_core::tree::{FileTree, ListOptions};
use serde::{Deserialize, Serialize};

use crate::{
    git::Tint,
    shell::registry::{self, Module, Registry, TabKindDef},
    shell::tab::Item,
    shell::workspace::{MenuTarget, Origin},
};

/// The file tree's tab kind.
pub const FILE_TREE: &str = "file_tree";
/// The same tree over Claude Code's memory of the project, which Claude
/// writes on its own: the user sees each memory and can open, rename or
/// trash it.
pub const MEMORY: &str = "memory";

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

impl yaat_core::settings::Settings for FileTreeSettings {
    const NAMESPACE: &'static str = "file_tree";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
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
        r.tab_kind(TabKindDef {
            id: FILE_TREE,
            panel: true,
            shows_file: false,
            title: std::rc::Rc::new(|_, root, _| {
                root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()).into()
            }),
            build: std::rc::Rc::new(|w, tab, _, cx| {
                let (root, expanded, theme) = (w.root().to_path_buf(), w.layout().expanded.clone(), w.theme());
                let view = cx.new(|cx| FileTreeView::new(root, &expanded, theme, cx));
                let sub = cx.subscribe(&view, |this, view, event, cx| match event {
                    FileTreeEvent::Open(path) => {
                        this.set_origin(Origin::User);
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::ExpandedChanged => {
                        let expanded = view.read(cx).expanded();
                        this.edit_layout(|l| l.expanded = expanded, cx);
                    }
                    FileTreeEvent::ContextMenu { path, is_dir, position } => {
                        let target = MenuTarget::Entry { path: path.clone(), is_dir: *is_dir };
                        this.open_context_menu(target, *position, cx);
                    }
                    FileTreeEvent::Created { path, is_dir: false } => {
                        this.set_origin(Origin::User);
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::Created { .. } => {}
                    FileTreeEvent::Renamed { from, to } => this.moved(from, to, cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
        r.tab_kind(TabKindDef {
            id: MEMORY,
            panel: true,
            shows_file: false,
            title: std::rc::Rc::new(|_, _, _| "Memory".into()),
            build: std::rc::Rc::new(|w, tab, _, cx| {
                let dir = yaat_agent::claude::memory::dir(w.root())?;
                // Claude makes it on its first memory; made now, the tree
                // watches it from the start.
                let _ = std::fs::create_dir_all(&dir);
                let theme = w.theme();
                let view = cx.new(|cx| FileTreeView::new(dir, &[], theme, cx));
                // Flat, so nothing to keep of what is expanded.
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    FileTreeEvent::Open(path) | FileTreeEvent::Created { path, is_dir: false } => {
                        this.set_origin(Origin::User);
                        this.open_file(path, cx)
                    }
                    FileTreeEvent::ContextMenu { path, is_dir, position } => {
                        let target = MenuTarget::Entry { path: path.clone(), is_dir: *is_dir };
                        this.open_context_menu(target, *position, cx);
                    }
                    FileTreeEvent::Renamed { from, to } => this.moved(from, to, cx),
                    FileTreeEvent::Created { .. } | FileTreeEvent::ExpandedChanged => {}
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
    }
}
use yaat_ui::{
    Theme,
    components::{disclosure, entering, line, list_row},
    motion::Unfold,
    scroll::SmoothScroll,
    scrollbar::ScrollBar,
    theme::{fonts, metrics, space},
};

const INDENT: f32 = 14.;
/// A row's file or folder icon.
const ICON: f32 = 14.;

pub enum FileTreeEvent {
    Open(PathBuf),
    /// Folders were expanded or collapsed: the layout saves them.
    ExpandedChanged,
    /// A row was right-clicked, at this window position (the root: the
    /// empty space below the rows).
    ContextMenu { path: PathBuf, is_dir: bool, position: gpui::Point<gpui::Pixels> },
    /// A file or folder was made from the name field.
    Created { path: PathBuf, is_dir: bool },
    /// A file or folder was renamed from the name field.
    Renamed { from: PathBuf, to: PathBuf },
}

/// What the name field is for.
#[derive(Clone, Debug, PartialEq)]
enum Naming {
    /// A new file (or folder) in this folder.
    New { dir: PathBuf, is_dir: bool },
    Rename(PathBuf),
}

/// The name field shown in place of a row (rename) or as a new row under
/// its folder (new file or folder).
struct NameField {
    naming: Naming,
    field: Entity<crate::editor::Editor>,
    /// The last name tried could not be used: the field shows it.
    refused: bool,
    _events: Subscription,
    _blur: Subscription,
}

pub struct FileTreeView {
    tree: FileTree,
    /// The file shown in the last-used editor pane.
    selected: Option<PathBuf>,
    scroll: SmoothScroll,
    bar: ScrollBar,
    /// The view's height at the last paint, for revealing rows.
    view_h: std::rc::Rc<std::cell::Cell<f32>>,
    theme: Theme,
    naming: Option<NameField>,
    /// The folders read are watched for changes on disk; `watched` is the
    /// tree's generation they were last handed to the watch at.
    watch: crate::shell::watch::Watch,
    watched: u64,
    unfold: Unfold,
}

impl EventEmitter<FileTreeEvent> for FileTreeView {}
impl crate::shell::tab::Tab for FileTreeView {}

impl FileTreeView {
    pub fn new(root: PathBuf, expanded: &[PathBuf], theme: Theme, cx: &mut Context<Self>) -> Self {
        let mut tree = FileTree::new(root);
        tree.set_expanded(expanded.iter().map(PathBuf::as_path));
        // Files made, renamed or deleted outside Yaat (a terminal, an agent,
        // git) show as the system reports them.
        let watch = crate::shell::watch::watch(
            cx,
            |this: &mut Self, _| this.tree.folders().map(Path::to_path_buf).collect(),
            |this, cx| {
                if this.tree.refresh_changed() {
                    this.update_bounds();
                    cx.notify();
                }
            },
        );
        // Git's state of each file colours its name.
        if let Some(git) = crate::git::Git::global(cx) {
            cx.observe(&git, |_, _, cx| cx.notify()).detach();
        }
        let mut view = Self {
            tree,
            selected: None,
            scroll: SmoothScroll::new(theme.style.row_h),
            bar: ScrollBar::vertical(),
            view_h: Default::default(),
            theme,
            naming: None,
            watch,
            watched: 0,
            unfold: Unfold::default(),
        };
        view.update_bounds();
        view
    }

    /// Opens the name field for a new file (or folder) in `dir`.
    pub fn start_new(&mut self, dir: &Path, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        if dir != self.tree.root() {
            // Opens `dir` itself, not just the folders above it.
            self.tree.reveal(&dir.join("_"));
            cx.emit(FileTreeEvent::ExpandedChanged);
        }
        self.start_naming(Naming::New { dir: dir.to_path_buf(), is_dir }, "", window, cx);
    }

    /// Opens the name field over `path`'s row, its name selected up to the
    /// extension.
    pub fn start_rename(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { return };
        self.tree.reveal(path);
        self.start_naming(Naming::Rename(path.to_path_buf()), &name, window, cx);
    }

    fn start_naming(&mut self, naming: Naming, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match &naming {
            Naming::New { is_dir: true, .. } => "Folder name",
            Naming::New { .. } => "File name",
            Naming::Rename(_) => "New name",
        };
        let field = cx.new(|cx| {
            let mut field = crate::editor::Editor::new_field(self.theme, cx).with_placeholder(placeholder);
            field.insert(text, cx);
            field.select_range(0..stem_len(text), cx);
            field
        });
        let events = cx.subscribe_in(&field, window, |this, field, event, _, cx| match event {
            crate::editor::EditorEvent::Submit => {
                let name = field.read(cx).text(cx);
                this.commit_name(name.trim(), cx);
            }
            crate::editor::EditorEvent::Cancel => this.close_naming(cx),
            _ => {}
        });
        // A click away drops the field, as Escape does.
        let blur = cx.on_blur(&field.read(cx).focus_handle(), window, |this, _, cx| this.close_naming(cx));
        window.focus(&field.read(cx).focus_handle(), cx);
        self.naming = Some(NameField { naming, field, refused: false, _events: events, _blur: blur });
        self.update_bounds();
        cx.notify();
    }

    fn close_naming(&mut self, cx: &mut Context<Self>) {
        if self.naming.take().is_some() {
            self.update_bounds();
            cx.notify();
        }
    }

    /// Makes or renames the entry; a name that cannot be used (empty, taken,
    /// refused by the disk) keeps the field open, marked.
    fn commit_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(naming) = self.naming.as_ref().map(|n| n.naming.clone()) else { return };
        let result = match &naming {
            Naming::Rename(from) if from.file_name().is_some_and(|n| n == name) => {
                return self.close_naming(cx);
            }
            Naming::Rename(from) => rename(from, name).map(|to| FileTreeEvent::Renamed { from: from.clone(), to }),
            Naming::New { dir, is_dir } => create(dir, name, *is_dir).map(|path| FileTreeEvent::Created { path, is_dir: *is_dir }),
        };
        match result {
            Ok(event) => {
                self.naming = None;
                self.tree.refresh();
                let shown = match &event {
                    FileTreeEvent::Created { path, .. } | FileTreeEvent::Renamed { to: path, .. } => path.clone(),
                    _ => unreachable!(),
                };
                self.reveal(&shown, cx);
                cx.emit(event);
            }
            Err(e) => {
                eprintln!("scroll: cannot use the name {name:?}: {e}");
                if let Some(n) = &mut self.naming {
                    n.refused = true;
                }
                cx.notify();
            }
        }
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
        let rows = self.tree.rows().len() + usize::from(self.new_row().is_some());
        self.scroll.set_line_height(self.row_h());
        self.scroll.set_max(rows.saturating_sub(1) as f32 * self.row_h());
    }

    /// Where the new entry's field shows, while one is named: its index
    /// among the rows (first in its folder) and its depth.
    fn new_row(&self) -> Option<(usize, usize)> {
        let Naming::New { dir, .. } = &self.naming.as_ref()?.naming else { return None };
        if dir == self.tree.root() {
            return Some((0, 0));
        }
        let ix = self.tree.rows().iter().position(|r| &r.entry.path == dir)?;
        Some((ix + 1, self.tree.rows()[ix].depth + 1))
    }

    fn click(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(row) = self.tree.rows().get(ix) else { return };
        let path = row.entry.path.clone();
        // A click in the rename field is the field's.
        if self.naming.as_ref().is_some_and(|n| n.naming == Naming::Rename(path.clone())) {
            return;
        }
        if row.entry.is_dir {
            if !cx.reduce_motion() {
                self.unfold.toggled(&path, !row.expanded);
            }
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
        if self.watched != self.tree.generation() {
            self.watched = self.tree.generation();
            self.watch.resync();
        }
        self.update_bounds();
        if self.bar.apply(&mut self.scroll) {
            window.request_animation_frame();
        }
        if self.unfold.running() {
            window.request_animation_frame();
        }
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
        let new_row = self.new_row();
        let count = rows.len() + usize::from(new_row.is_some());
        let first = ((offset - pad) / row_h).floor().max(0.) as usize;
        let visible = (window.viewport_size().height.as_f32() / row_h).ceil() as usize + 2;
        let last = (first + visible).min(count);
        let left = metrics::GAP;
        let naming = self.naming.as_ref();
        let git = crate::git::Git::global(cx);

        let row_shell = |id: ElementId, depth: usize, selected: bool| {
            let guides = (0..depth).map(|d| {
                div()
                    .absolute()
                    .top(px(0.))
                    .bottom(px(0.))
                    .left(px(left - pad + d as f32 * INDENT + INDENT / 2. - 0.5))
                    .w(px(1.))
                    .bg(t.hairline)
            });
            list_row(&t, id, depth as f32 * INDENT, selected).relative().text_size(px(fonts::BODY)).children(guides)
        };
        let icon = |svg: &'static [u8], color: Hsla| {
            gpui::svg().data(svg).flex_none().size(px(ICON)).mr(px(space::S6)).text_color(color)
        };
        let field = |n: &NameField| -> AnyElement {
            div()
                .flex_1()
                .min_w_0()
                .px(px(space::S4))
                .rounded(px(row_radius))
                .border(px(t.style.border_width))
                .border_color(if n.refused { t.warning } else { t.accent })
                .bg(t.editor)
                .child(n.field.clone())
                .into_any_element()
        };

        let items = (first..last).map(|display| {
            // The new entry's field sits at `new_row`; rows after it shift down.
            let ix = match new_row {
                Some((at, depth)) if display == at => {
                    let n = naming.expect("a new row has a field");
                    let is_dir = matches!(n.naming, Naming::New { is_dir: true, .. });
                    let (svg, color) = if is_dir { (icons::FOLDER, t.text_muted) } else { (icons::FILE, t.text_faint) };
                    return row_shell(ElementId::Name("tree-new".into()), depth, false)
                        .child(div().w(px(INDENT)).flex_none())
                        .child(icon(svg, color))
                        .child(field(n))
                        .into_any_element();
                }
                Some((at, _)) if display > at => display - 1,
                _ => display,
            };
            let row = &rows[ix];
            let selected = self.selected.as_ref() == Some(&row.entry.path);
            let renaming = naming.filter(|n| n.naming == Naming::Rename(row.entry.path.clone()));
            let (svg, color) = icons::for_entry(&row.entry.name, row.entry.is_dir, row.expanded, &t);
            let tint = git.as_ref().and_then(|g| g.read(cx).tint(&row.entry.path)).map(|tint| match tint {
                Tint::Ignored => t.text_faint,
                Tint::Added => t.success,
                Tint::Modified => t.warning,
                Tint::Conflicted => t.ansi[5],
            });
            let shell = row_shell(ElementId::NamedInteger("tree-row".into(), ix as u64), row.depth, selected);
            entering(shell, self.unfold.enter(&row.entry.path))
                .text_color(if row.entry.is_dir { t.text } else { t.text_muted })
                .when(selected, |d| d.text_color(t.text))
                .when_some(tint, |d, c| d.text_color(c))
                .child(match row.entry.is_dir {
                    true => disclosure(&t, INDENT, self.unfold.turn(&row.entry.path, row.expanded)),
                    false => div().w(px(INDENT)).flex_none(),
                })
                .child(icon(svg, color))
                .child(match renaming {
                    Some(n) => field(n),
                    None => line(row.entry.name.clone()).into_any_element(),
                })
                .on_click(cx.listener(move |this, _, _, cx| this.click(ix, cx)))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(row) = this.tree.rows().get(ix) {
                            let (path, is_dir) = (row.entry.path.clone(), row.entry.is_dir);
                            cx.emit(FileTreeEvent::ContextMenu { path, is_dir, position: e.position });
                        }
                    }),
                )
                .into_any_element()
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
            // The rows' own height: the tree scrolls past its end, the bar does not.
            .children(self.bar.render("file-tree-bar", &t, offset, self.view_h.get(), count as f32 * row_h + 2. * pad))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
            // Below the rows: the project folder's menu (New File, …).
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                    let path = this.tree.root().to_path_buf();
                    cx.emit(FileTreeEvent::ContextMenu { path, is_dir: true, position: e.position });
                }),
            )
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

/// How much of a name the rename field selects: up to the extension
/// (`main` of `main.rs`), all of a dotfile or a name without one.
fn stem_len(name: &str) -> usize {
    match name.rfind('.') {
        Some(0) | None => name.len(),
        Some(dot) => dot,
    }
}

/// A name typed into the field, checked: one or more path parts (`a/b.rs`
/// makes the folder `a` too), never leaving `dir`.
fn checked(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    use std::{io::{Error, ErrorKind}, path::Component};
    let relative = Path::new(name);
    if name.is_empty() || !relative.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(Error::new(ErrorKind::InvalidInput, "not a name"));
    }
    let path = dir.join(relative);
    if path.symlink_metadata().is_ok() {
        return Err(Error::new(ErrorKind::AlreadyExists, "already exists"));
    }
    Ok(path)
}

/// Makes `name` (a file, or a folder) in `dir`, with any folders it names.
fn create(dir: &Path, name: &str, is_dir: bool) -> std::io::Result<PathBuf> {
    let path = checked(dir, name)?;
    if is_dir {
        std::fs::create_dir_all(&path)?;
    } else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::File::create_new(&path)?;
    }
    Ok(path)
}

/// Renames `from` to `name`, in the same folder (or one below it).
fn rename(from: &Path, name: &str) -> std::io::Result<PathBuf> {
    let to = checked(from.parent().unwrap_or(Path::new("/")), name)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(from, &to)?;
    Ok(to)
}

/// The tree's icons: Lucide (ISC), lucide-react 0.563.0.
mod icons {
    use gpui::Hsla;
    use yaat_ui::Theme;

    macro_rules! lucide {
        ($($body:literal),*) => {
            concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#, $($body,)* "</svg>").as_bytes()
        };
    }
    macro_rules! file {
        ($($body:literal),*) => {
            lucide!(r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>"# $(, $body)*)
        };
    }

    pub const FOLDER: &[u8] = lucide!(r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#);
    const FOLDER_OPEN: &[u8] = lucide!(r#"<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>"#);
    pub const FILE: &[u8] = file!();
    const CODE: &[u8] = file!(r#"<path d="m10 13-2 2 2 2"/>"#, r#"<path d="m14 17 2-2-2-2"/>"#);
    const TEXT: &[u8] = file!(r#"<path d="M10 9H8"/>"#, r#"<path d="M16 13H8"/>"#, r#"<path d="M16 17H8"/>"#);
    const DATA: &[u8] = file!(
        r#"<path d="M10 12a1 1 0 0 0-1 1v1a1 1 0 0 1-1 1 1 1 0 0 1 1 1v1a1 1 0 0 0 1 1"/>"#,
        r#"<path d="M14 18a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1 1 1 0 0 1-1-1v-1a1 1 0 0 0-1-1"/>"#
    );
    const IMAGE: &[u8] = file!(r#"<circle cx="10" cy="12" r="2"/>"#, r#"<path d="m20 17-1.296-1.296a2.41 2.41 0 0 0-3.408 0L9 22"/>"#);
    const LOCK: &[u8] = lucide!(r#"<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/>"#, r#"<path d="M7 11V7a5 5 0 0 1 10 0v4"/>"#);

    /// A row's icon and its tint: folders plain, files by what they hold.
    pub fn for_entry(name: &str, is_dir: bool, expanded: bool, t: &Theme) -> (&'static [u8], Hsla) {
        if is_dir {
            return (if expanded { FOLDER_OPEN } else { FOLDER }, t.text_muted);
        }
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "lock" => (LOCK, t.text_faint),
            "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "go" | "py" | "js" | "jsx" | "ts" | "tsx" | "java" | "kt" | "cs"
            | "rb" | "php" | "swift" | "zig" | "lua" | "sh" | "bash" | "zsh" | "fish" | "html" | "css" | "scss" | "vue"
            | "svelte" | "sql" | "wgsl" => (CODE, t.syntax.function),
            "json" | "jsonc" | "toml" | "yaml" | "yml" | "xml" | "ini" | "csv" => (DATA, t.syntax.string),
            "md" | "markdown" | "txt" | "rst" | "adoc" => (TEXT, t.syntax.keyword),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" => (IMAGE, t.syntax.constant),
            _ => (FILE, t.text_faint),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_checked_then_made_or_renamed() {
        assert_eq!(stem_len("main.rs"), 4);
        assert_eq!(stem_len(".gitignore"), 10);
        assert_eq!(stem_len("Makefile"), 8);

        let dir = std::env::temp_dir().join(format!("yaat-tree-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for bad in ["", "..", "../out", "/etc/x", "a/../../b"] {
            assert!(create(&dir, bad, false).is_err(), "{bad:?} was let through");
        }
        let file = create(&dir, "src/lib.rs", false).unwrap();
        assert!(file.is_file());
        assert!(create(&dir, "src", true).is_err(), "an existing name was let through");
        assert!(create(&dir, "docs", true).unwrap().is_dir());

        let moved = rename(&file, "main.rs").unwrap();
        assert_eq!(moved, dir.join("src/main.rs"));
        assert!(moved.is_file() && !file.exists());
        assert!(rename(&moved, "../escape.rs").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
