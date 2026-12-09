//! The Projects panel (Gitea #9), the Automatic Projects Bar VS Code
//! extension made part of Yaat: the projects opened lately, then every
//! project found under the `projects.roots` folders as a tree of the folders
//! holding them, each with its type's icon, version and branch; typing
//! filters them all. A project opens in this window, in place of the
//! current one, or in a new window (another Yaat). `yaat_core::projects`
//! finds them.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    time::Instant,
};

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, Hsla, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollEvent, SharedString, Subscription, Window, div, hsla, prelude::*, px,
};
use serde::{Deserialize, Serialize};
use yaat_core::projects::{
    self, Candidate, Node, ScanOptions,
    detect::{self, Exclude, Rule},
    tags::{self, Tags},
};
use yaat_ui::{
    Theme,
    components::{ChipTone, ScrollArea, chip, disclosure, entering, icon_button, line, Surfaces, list_row, list_row_base, field_box, section_header},
    theme::{fonts, space},
};

use crate::{
    editor::{Editor, EditorEvent},
    files::project_icons,
    shell::registry::{self, Module, Registry, RunCommand, TabKindDef},
    shell::tab::Item,
    shell::workspace::MenuTarget,
};

/// The Projects panel's tab kind.
pub const PROJECTS: &str = "projects";

/// Rows Page Up and Page Down move by.
const PAGE: isize = 10;
/// Recent projects listed above the tree; the filter searches them all.
const RECENT_SHOWN: usize = 5;
/// Each level of the tree's indent, as the file tree's.
const INDENT: f32 = 14.;
/// A project type's icon.
const TYPE_ICON: f32 = 14.;
/// A project's tooltip, at its widest.
const TIP_W: f32 = 420.;

/// Lucide `refresh-cw` and `app-window` (ISC).
const REFRESH_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/></svg>"#;
const NEW_WINDOW_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="4" width="20" height="16" rx="2"/><path d="M10 4v4"/><path d="M2 8h20"/><path d="M6 4v4"/></svg>"#;

/// What clicking a project does. Ctrl or Shift click (and Ctrl or Shift
/// Enter) opens it the other way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickAction {
    /// In a new window when this window shows a project, else here.
    #[default]
    Auto,
    /// Opens it in this window, in place of the current project.
    CurrentWindow,
    NewWindow,
    /// Only selects it: Enter, its button and its menu open it.
    None,
}

impl ClickAction {
    /// Whether a project opens in a new window (None: only selected), from
    /// a window showing a project or not, clicked or with Enter, `other`
    /// (Ctrl or Shift) or not.
    fn new_window(self, in_project: bool, click: bool, other: bool) -> Option<bool> {
        let new_window = match self {
            ClickAction::Auto => in_project,
            ClickAction::CurrentWindow => false,
            ClickAction::NewWindow => true,
            // Only selects: Ctrl click opens it in a new window, Enter here.
            ClickAction::None if click => return other.then_some(true),
            ClickAction::None => false,
        };
        Some(new_window != other)
    }
}

/// `"projects"` settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectsSettings {
    /// Folders searched for projects, `~` for the home folder.
    pub roots: Vec<String>,
    /// Folders never searched: a name, or a glob on the whole path.
    pub exclude: Vec<String>,
    /// How many folders down a base folder is searched, 1 to 10.
    pub max_depth: f64,
    pub show_hidden: bool,
    /// Project types turned off: built-in ids, or `custom-<id>`.
    pub disabled_detectors: Vec<String>,
    /// Project types of your own (`detect::Rule`).
    pub custom_detectors: Vec<Rule>,
    pub click: ClickAction,
    /// Tints the title bar with a colour from the project's name.
    pub title_bar_tint: bool,
}

impl Default for ProjectsSettings {
    fn default() -> Self {
        Self {
            roots: vec!["~/Repos".into()],
            exclude: ["**/node_modules/**", "**/.git/**", "**/dist/**", "**/build/**", "**/target/**", "**/.cache/**"]
                .map(String::from)
                .to_vec(),
            max_depth: 5.,
            show_hidden: false,
            disabled_detectors: Vec::new(),
            custom_detectors: Vec::new(),
            click: ClickAction::Auto,
            title_bar_tint: true,
        }
    }
}

impl ProjectsSettings {
    fn scan_options(&self) -> ScanOptions {
        let exclude: Vec<String> =
            self.exclude.iter().map(|p| projects::expand_home(p).to_string_lossy().into_owned()).collect();
        ScanOptions {
            roots: self.roots.iter().map(|r| projects::expand_home(r)).collect(),
            max_depth: self.max_depth.round().clamp(1., 10.) as usize,
            exclude: Exclude::new(&exclude),
            show_hidden: self.show_hidden,
            detectors: detect::detectors(&self.custom_detectors, &self.disabled_detectors),
        }
    }

    /// Whether going from `self` to `other` needs a new scan.
    fn scans_differently(&self, other: &Self) -> bool {
        let scan = |s: &Self| Self { click: ClickAction::default(), title_bar_tint: true, ..s.clone() };
        scan(self) != scan(other)
    }
}

impl yaat_core::settings::Settings for ProjectsSettings {
    const NAMESPACE: &'static str = "projects";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field {
                key: "roots",
                title: "Project folders",
                help: "Folders searched for projects, ~ for your home folder.",
                kind: Kind::List,
            },
            Field {
                key: "exclude",
                title: "Skipped folders",
                help: "A folder's name (archive), or a glob on its whole path (**/archive/**, ~/Repos/old/**).",
                kind: Kind::List,
            },
            Field {
                key: "max_depth",
                title: "Search depth",
                help: "How many folders down each project folder is searched.",
                kind: Kind::Number { min: 1., max: 10., step: 1., from: 5. },
            },
            Field {
                key: "show_hidden",
                title: "Hidden folders",
                help: "Search folders whose name starts with a dot.",
                kind: Kind::Toggle,
            },
            Field {
                key: "disabled_detectors",
                title: "Project types turned off",
                help: "git, npm, python, rust, go, docker, java, csharp, php, ruby, cpp, vscode; yours as custom-<id>. \
                       Add your own types as custom_detectors in the JSON.",
                kind: Kind::List,
            },
            Field {
                key: "click",
                title: "Clicking a project",
                help: "Opens it here, in a new window, or only selects it. Auto: a new window when this one \
                       shows a project, else here. Ctrl or Shift click opens it the other way.",
                kind: Kind::Choice(&["auto", "current_window", "new_window", "none"]),
            },
            Field {
                key: "title_bar_tint",
                title: "Tint the title bar",
                help: "A soft colour from the project's name, so each window looks different.",
                kind: Kind::Toggle,
            },
        ]
    };
}

pub struct ProjectsModule;

impl Module for ProjectsModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<ProjectsSettings>();
        r.command("workspace.switch_project", "Switch Project…", |w, _, cx| w.show_projects(cx))
            .key("ctrl-alt-p");
        r.menu_command("app.file", "workspace.switch_project").group("0_project");
        r.command("projects.refresh", "Refresh Projects", |w, _, cx| w.refresh_projects(cx));
        r.command("projects.open", "Open", |w, _, cx| w.open_target_project(false, cx))
            .when("project.path && project.is_project");
        r.command("projects.open_new_window", "Open in New Window", |w, _, cx| w.open_target_project(true, cx))
            .when("project.path");
        r.menu_command("projects.entry", "projects.open").group("1_open").order(0);
        r.menu_command("projects.entry", "projects.open_new_window").group("1_open").order(1);
        r.command("projects.edit_tags", "Tags…", |w, window, cx| w.edit_project_tags(window, cx))
            .when("project.path && project.is_project");
        r.menu_command("projects.entry", "projects.edit_tags").group("1_tags");
        r.menu_command("projects.entry", "file.reveal_in_file_manager").group("2_reveal");
        r.menu_command("projects.entry", "file.copy_path").group("3_path");
        r.tab_kind(TabKindDef {
            id: PROJECTS,
            panel: true,
            shows_file: false,
            title: std::rc::Rc::new(|_, _, _| "Projects".into()),
            build: std::rc::Rc::new(|w, tab, _, cx| {
                let (root, theme) = (w.root().to_path_buf(), w.theme());
                let view = cx.new(|cx| ProjectsView::new(root, theme, cx));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    // The project chosen opens in this window in place of
                    // this one, whose layout is saved first.
                    ProjectsEvent::Open { path, new_window } => this.open_project(path, *new_window, cx),
                    ProjectsEvent::ContextMenu { path, is_project, position } => {
                        let target = MenuTarget::Project { path: path.clone(), is_project: *is_project };
                        this.open_context_menu(target, *position, cx);
                    }
                    ProjectsEvent::Dismiss => this.focus_workspace(cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
    }
}

/// Yaat's state folder, next to the saved layouts.
fn state_file(name: &str) -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(state.join("yaat").join(name))
}

/// Where the recent projects are kept.
fn recent_path() -> Option<PathBuf> {
    state_file("recent-projects")
}

/// Puts `root` first among the recent projects.
pub fn remember(root: &Path) {
    let Some(file) = recent_path() else { return };
    let mut recent = projects::load_recent(&file);
    projects::touch(&mut recent, root);
    if let Err(e) = projects::save_recent(&file, &recent) {
        eprintln!("yaat: cannot save the recent projects: {e}");
    }
}

/// Where the projects' tags are kept.
fn tags_path() -> Option<PathBuf> {
    state_file("project-tags.json")
}

/// The folders folded in the tree, kept for every window and project.
fn collapsed_path() -> Option<PathBuf> {
    state_file("projects-collapsed")
}

/// Opens `path` in a new window: another Yaat, so each window keeps its own
/// project-wide state (settings, language servers).
pub fn open_in_new_window(path: &Path) {
    let child = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg(path).spawn());
    match child {
        // Reaped when it exits, so it leaves no zombie behind.
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("yaat: cannot open {} in a new window: {e}", path.display()),
    }
}

/// The title bar's colours for the project at `root` (background, text):
/// a soft pastel on light themes, a muted chalkboard tint on dark ones,
/// dimmer while the window is inactive. The hue is the VS Code extension's
/// for the same folder name.
pub fn title_tint(root: &Path, dark: bool, active: bool) -> (Hsla, Hsla) {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let hash = name.encode_utf16().fold(0u32, |h, c| h.wrapping_mul(31).wrapping_add(c as u32));
    let hue = (hash % 360) as f32 / 360.;
    let c = |s: f32, l: f32| hsla(hue, s / 100., l / 100., 1.);
    match (dark, active) {
        (true, true) => (c(22., 25.), c(30., 90.)),
        (true, false) => (c(12., 22.), c(10., 62.)),
        (false, true) => (c(30., 74.), c(30., 16.)),
        (false, false) => (c(18., 66.), c(15., 28.)),
    }
}

pub enum ProjectsEvent {
    Open { path: PathBuf, new_window: bool },
    ContextMenu { path: PathBuf, is_project: bool, position: Point<Pixels> },
    /// Escape in an empty filter: focus goes back to the workspace.
    Dismiss,
}

#[derive(Clone)]
enum Row {
    Header(&'static str),
    /// A line of text: scanning, nothing found.
    Note(SharedString),
    Folder { path: PathBuf, name: String, depth: usize, open: bool },
    /// `node`: what the scan found there (without children); a plain node
    /// for a recent project no rule matches.
    Project { node: Node, depth: usize, detail: Option<String> },
}

impl Row {
    fn path(&self) -> Option<&Path> {
        match self {
            Row::Folder { path, .. } => Some(path),
            Row::Project { node, .. } => Some(&node.path),
            _ => None,
        }
    }
}

pub struct ProjectsView {
    /// The project this window shows.
    current: PathBuf,
    /// Whether `current` is a project, not just a folder: projects then
    /// open in a new window by default.
    in_project: bool,
    field: Entity<Editor>,
    /// The filter last applied, so redraws of the field keep the cursor.
    query: String,
    /// The settings the tree was scanned with.
    settings: ProjectsSettings,
    tree: Vec<Node>,
    /// Every project found, by path: the tree's and recent ones outside it.
    found: HashMap<PathBuf, Node>,
    scanning: bool,
    /// Bumped per scan, so an older scan finishing late is dropped.
    generation: u64,
    /// Newest first, without the current project.
    recent: Vec<PathBuf>,
    collapsed: BTreeSet<PathBuf>,
    unfold: yaat_ui::motion::Unfold,
    /// What the filter searches, and the ones it keeps.
    candidates: Vec<Candidate>,
    shown: Vec<usize>,
    rows: Vec<Row>,
    /// The row Enter acts on.
    cursor: Option<usize>,
    /// Each project's tags, and the field editing one's.
    tags: Tags,
    tagging: Option<TagField>,
    scroll: ScrollArea,
    _subscriptions: Vec<Subscription>,
}

/// The field under a project's row that edits its tags.
struct TagField {
    path: PathBuf,
    field: Entity<Editor>,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<ProjectsEvent> for ProjectsView {}

impl crate::shell::tab::Tab for ProjectsView {
    fn focus_handle(&self, cx: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(ProjectsView::focus_handle(self, cx))
    }
}

impl ProjectsView {
    pub fn new(current: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| Editor::new_field(theme, cx).with_placeholder("Search projects…"));
        let subscriptions = vec![
            cx.observe(&field, |this, _, cx| this.refilter(cx)),
            cx.subscribe(&field, |this, field, event, cx| match event {
                EditorEvent::Submit => this.activate(false, cx),
                EditorEvent::Cancel if field.read(cx).text(cx).is_empty() => cx.emit(ProjectsEvent::Dismiss),
                EditorEvent::Cancel => field.update(cx, |f, cx| f.clear(cx)),
                _ => {}
            }),
            // A settings change that finds projects differently scans again.
            cx.observe_global::<Registry>(|this, cx| {
                let settings = registry::settings::<ProjectsSettings>(cx, None);
                if settings.scans_differently(&this.settings) {
                    this.scan(cx);
                } else {
                    cx.notify();
                }
            }),
        ];
        let recent: Vec<PathBuf> =
            recent_path().map(|f| projects::load_recent(&f)).unwrap_or_default().into_iter().filter(|p| *p != current).collect();
        let collapsed = collapsed_path().map(|f| projects::load_recent(&f).into_iter().collect()).unwrap_or_default();
        let settings = registry::settings::<ProjectsSettings>(cx, None);
        let detectors = detect::detectors(&settings.custom_detectors, &settings.disabled_detectors);
        let in_project = projects::inspect(&current, &detectors).is_some();
        let mut this = Self {
            in_project,
            current,
            field,
            query: String::new(),
            settings: ProjectsSettings::default(),
            tree: Vec::new(),
            found: HashMap::new(),
            scanning: false,
            generation: 0,
            recent,
            collapsed,
            unfold: Default::default(),
            candidates: Vec::new(),
            shown: Vec::new(),
            rows: Vec::new(),
            cursor: None,
            tags: tags_path().map(|f| Tags::load(&f)).unwrap_or_default(),
            tagging: None,
            scroll: ScrollArea::new(theme.style.row_h),
            _subscriptions: subscriptions,
        };
        this.scan(cx);
        this
    }

    /// The filter field, which the panel focuses when shown by its key.
    pub fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.field.read(cx).focus_handle()
    }

    /// Searches the project folders again, off the UI thread.
    pub fn scan(&mut self, cx: &mut Context<Self>) {
        self.settings = registry::settings::<ProjectsSettings>(cx, None);
        self.generation += 1;
        self.scanning = true;
        let (generation, settings, recent) = (self.generation, self.settings.clone(), self.recent.clone());
        let task = cx.background_executor().spawn(async move {
            let options = settings.scan_options();
            let tree = projects::scan(&options);
            let mut found: HashMap<PathBuf, Node> =
                projects::flatten(&tree).into_iter().map(|n| (n.path.clone(), n.clone())).collect();
            for path in recent {
                if !found.contains_key(&path)
                    && let Some(node) = projects::inspect(&path, &options.detectors)
                {
                    found.insert(path, node);
                }
            }
            (tree, found)
        });
        cx.spawn(async move |this, cx| {
            let (tree, found) = task.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.scanning = false;
                this.tree = tree;
                this.found = found;
                this.prune_collapsed();
                this.rebuild(cx);
            })
            .ok();
        })
        .detach();
        self.rebuild(cx);
    }

    /// Forgets folded folders the tree no longer has.
    fn prune_collapsed(&mut self) {
        fn folders(nodes: &[Node], out: &mut BTreeSet<PathBuf>) {
            for n in nodes.iter().filter(|n| !n.is_project()) {
                out.insert(n.path.clone());
                folders(&n.children, out);
            }
        }
        let mut all = BTreeSet::new();
        folders(&self.tree, &mut all);
        let before = self.collapsed.len();
        self.collapsed.retain(|p| all.contains(p));
        if self.collapsed.len() != before {
            self.save_collapsed();
        }
    }

    fn save_collapsed(&self) {
        let Some(file) = collapsed_path() else { return };
        let list: Vec<PathBuf> = self.collapsed.iter().cloned().collect();
        if let Err(e) = projects::save_recent(&file, &list) {
            eprintln!("yaat: cannot save the folded project folders: {e}");
        }
    }

    /// Opens the field editing `path`'s tags under its row, focused.
    pub fn edit_tags(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = tags::join(self.tags.of(path));
        let field = cx.new(|cx| {
            let mut field = Editor::new_field(*cx.global::<Theme>(), cx).with_placeholder("Tags, separated by commas");
            field.insert(&text, cx);
            field.select_range(0..text.len(), cx);
            field
        });
        let events = cx.subscribe(&field, |this, field, event, cx| match event {
            EditorEvent::Submit => {
                let text = field.read(cx).text(cx);
                this.commit_tags(&text, cx);
            }
            EditorEvent::Cancel => this.close_tags(cx),
            _ => {}
        });
        // A click away drops the field, as Escape does.
        let blur = cx.on_blur(&field.read(cx).focus_handle(), window, |this, _, cx| this.close_tags(cx));
        window.focus(&field.read(cx).focus_handle(), cx);
        self.tagging = Some(TagField { path: path.to_path_buf(), field, _subscriptions: [events, blur] });
        cx.notify();
    }

    fn commit_tags(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(tagging) = self.tagging.take() else { return };
        self.tags.set(&tagging.path, tags::parse(text));
        if let Some(file) = tags_path()
            && let Err(e) = self.tags.save(&file)
        {
            eprintln!("yaat: cannot save the project tags: {e}");
        }
        self.rebuild(cx);
    }

    fn close_tags(&mut self, cx: &mut Context<Self>) {
        if self.tagging.take().is_some() {
            cx.notify();
        }
    }

    /// A tag chip over the list: filters by it, or stops.
    fn toggle_tag(&mut self, tag: &str, window: &mut Window, cx: &mut Context<Self>) {
        let query = tags::toggle_in_query(&self.field.read(cx).text(cx), tag);
        let query = if query.is_empty() { query } else { format!("{query} ") };
        self.field.update(cx, |f, cx| {
            f.clear(cx);
            f.insert(&query, cx);
        });
        window.focus(&self.field.read(cx).focus_handle(), cx);
    }

    /// Filters again when the field's text changed.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.field.read(cx).text(cx);
        if query != self.query {
            self.query = query;
            self.scroll.scroll.reset();
            self.cursor = None;
            self.rebuild(cx);
        }
    }

    /// The node to show for a project at `path`.
    fn node(&self, path: &Path) -> Node {
        self.found.get(path).cloned().unwrap_or_else(|| Node {
            name: path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()),
            path: path.to_path_buf(),
            kinds: Vec::new(),
            metadata: Default::default(),
            children: Vec::new(),
        })
    }

    /// Lays out the rows again, keeping the cursor on its row.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let at = self.cursor.and_then(|i| self.rows.get(i)).and_then(Row::path).map(Path::to_path_buf);
        let mut scanned: Vec<PathBuf> = projects::flatten(&self.tree).into_iter().map(|n| n.path.clone()).collect();
        scanned.retain(|p| *p != self.current);
        self.candidates = projects::candidates(&self.recent, &scanned);
        let mut rows = Vec::new();
        if !self.query.is_empty() {
            // `#work` words keep the projects tagged so; the rest filters as typed.
            let (wanted, text) = tags::split_query(&self.query);
            self.shown = projects::filter(&self.candidates, &text);
            self.shown.retain(|&i| tags::has_all(self.tags.of(&self.candidates[i].path), &wanted));
            let home = std::env::var("HOME").unwrap_or_default();
            for &i in &self.shown {
                let node = self.node(&self.candidates[i].path);
                let parent = node.path.parent().map(|p| tilde(p, &home)).unwrap_or_default();
                let detail = match node.metadata.describe() {
                    Some(d) => format!("{d} · {parent}"),
                    None => parent,
                };
                rows.push(Row::Project { node, depth: 0, detail: Some(detail) });
            }
            if rows.is_empty() {
                rows.push(Row::Note("No project matches".into()));
            }
        } else {
            let recent: Vec<&PathBuf> = self.recent.iter().filter(|p| p.is_dir()).take(RECENT_SHOWN).collect();
            if !recent.is_empty() {
                rows.push(Row::Header("Recent"));
                for path in recent {
                    let node = self.node(path);
                    let detail = node.metadata.describe();
                    rows.push(Row::Project { node, depth: 0, detail });
                }
                rows.push(Row::Header("All projects"));
            }
            if self.tree.is_empty() {
                rows.push(Row::Note(if self.scanning {
                    "Looking for projects…".into()
                } else {
                    format!("No projects in {}", self.settings.roots.join(", ")).into()
                }));
            }
            self.tree_rows(&self.tree, 0, &mut rows);
        }
        self.rows = rows;
        self.cursor = match at {
            Some(at) => self.rows.iter().position(|r| r.path() == Some(&at)),
            None => None,
        }
        // A filter puts the cursor on its best match, for Enter.
        .or_else(|| (!self.query.is_empty()).then(|| self.selectable(0, 1)).flatten());
        cx.notify();
    }

    fn tree_rows(&self, nodes: &[Node], depth: usize, rows: &mut Vec<Row>) {
        for node in nodes {
            if node.is_project() {
                let detail = node.metadata.describe();
                rows.push(Row::Project { node: Node { children: Vec::new(), ..node.clone() }, depth, detail });
            } else {
                let open = !self.collapsed.contains(&node.path);
                rows.push(Row::Folder { path: node.path.clone(), name: node.name.clone(), depth, open });
                if open {
                    self.tree_rows(&node.children, depth + 1, rows);
                }
            }
        }
    }

    /// The first row from `from` on, going by `step`, that the cursor can be on.
    fn selectable(&self, from: usize, step: isize) -> Option<usize> {
        let mut i = from as isize;
        while i >= 0 && (i as usize) < self.rows.len() {
            if self.rows[i as usize].path().is_some() {
                return Some(i as usize);
            }
            i += step;
        }
        None
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        let step = by.signum();
        let target = match self.cursor {
            None if by > 0 => self.selectable(0, 1),
            None => self.selectable(self.rows.len().saturating_sub(1), -1),
            Some(at) => {
                let goal = (at as isize + by).clamp(0, self.rows.len() as isize - 1) as usize;
                self.selectable(goal, step).or_else(|| self.selectable(goal, -step))
            }
        };
        if let Some(target) = target {
            self.cursor = Some(target);
            let row_h = cx.global::<Theme>().style.row_h;
            let height = self.scroll.view_height();
            self.scroll.scroll.reveal(target as f32 * row_h, height, row_h, Instant::now());
            cx.notify();
        }
    }

    fn toggle(&mut self, path: &Path, open: bool, cx: &mut Context<Self>) {
        let changed = if open { self.collapsed.remove(path) } else { self.collapsed.insert(path.to_path_buf()) };
        if changed {
            if !cx.reduce_motion() {
                self.unfold.toggled(path, open);
            }
            self.save_collapsed();
            self.rebuild(cx);
        }
    }

    /// Whether a project opens in a new window (None: it is only selected),
    /// clicked or with Enter; `other`: with Ctrl or Shift, the other way.
    fn new_window(&self, click: bool, other: bool, cx: &App) -> Option<bool> {
        registry::settings::<ProjectsSettings>(cx, None).click.new_window(self.in_project, click, other)
    }

    /// Enter: opens the project under the cursor as a click would (`other`:
    /// Ctrl or Shift Enter, the other way), or folds its folder.
    fn activate(&mut self, other: bool, cx: &mut Context<Self>) {
        match self.cursor.and_then(|i| self.rows.get(i)).cloned() {
            Some(Row::Project { node, .. }) => {
                if let Some(new_window) = self.new_window(false, other, cx) {
                    cx.emit(ProjectsEvent::Open { path: node.path, new_window });
                }
            }
            Some(Row::Folder { path, open, .. }) => self.toggle(&path, !open, cx),
            _ => {}
        }
    }

    fn click(&mut self, ix: usize, other: bool, cx: &mut Context<Self>) {
        self.cursor = Some(ix);
        match self.rows.get(ix).cloned() {
            Some(Row::Folder { path, open, .. }) => self.toggle(&path, !open, cx),
            Some(Row::Project { node, .. }) => match self.new_window(true, other, cx) {
                Some(new_window) => cx.emit(ProjectsEvent::Open { path: node.path, new_window }),
                None => cx.notify(),
            },
            _ => {}
        }
    }

    fn render_row(&self, ix: usize, t: &Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let row = &self.rows[ix];
        let base = |depth: usize| list_row_base(t, depth as f32 * INDENT);
        let lit = self.cursor == Some(ix);
        match row {
            Row::Header(label) => section_header(t, label).into_any_element(),
            Row::Note(text) => base(0).text_color(t.text_faint).child(line(text.clone())).into_any_element(),
            Row::Folder { path, name, depth, open } => {
                let (path, open) = (path.clone(), *open);
                let tip = Tip { title: name.clone(), path: path.clone(), fields: Vec::new() };
                let row = list_row(t, ("projects-row", ix), *depth as f32 * INDENT, lit);
                entering(row, self.unfold.enter(&path))
                    .text_color(t.text)
                    .child(disclosure(t, INDENT, self.unfold.turn(&path, open)))
                    .child(line(name.clone()))
                    .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| this.click(ix, other(e.modifiers()), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                            let path = path.clone();
                            cx.emit(ProjectsEvent::ContextMenu { path, is_project: false, position: e.position })
                        }),
                    )
                    .into_any_element()
            }
            Row::Project { node, depth, detail } => {
                let current = node.path == self.current;
                let icon = project_icons::icon(node.kinds.first().map_or("", |k| k.icon.as_str()));
                let group: SharedString = format!("projects-row-{ix}").into();
                let tip = Tip::of(node);
                let path = node.path.clone();
                let (menu_path, window_path) = (path.clone(), path.clone());
                let row = list_row(t, ("projects-row", ix), *depth as f32 * INDENT, lit);
                entering(row, self.unfold.enter(&path))
                    .group(group.clone())
                    .gap(px(space::S6))
                    // Projects in the tree line up with their folders' names.
                    .when(*depth > 0 || self.query.is_empty() && !self.tree.is_empty(), |d| {
                        d.child(div().w(px(INDENT - space::S6)).flex_none())
                    })
                    .child(
                        gpui::svg()
                            .data(icon)
                            .flex_none()
                            .size(px(TYPE_ICON))
                            .text_color(if current { t.accent } else { t.text_faint }),
                    )
                    .child(line(node.name.clone()).flex_none().max_w_full().text_color(t.text))
                    .children(self.tags.of(&node.path).iter().map(|tag| {
                        chip(t, ChipTone::Neutral).flex_none().text_size(px(fonts::CAPTION)).child(tag.clone())
                    }))
                    .child(
                        line(detail.clone().unwrap_or_default())
                            .flex_1()
                            .text_size(px(fonts::CAPTION))
                            .text_color(t.text_faint),
                    )
                    .child(
                        icon_button(t, ("projects-new-window", ix), NEW_WINDOW_ICON, t.style.icon_button_small(), false)
                            .opacity(0.)
                            .group_hover(group, |s| s.opacity(1.))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(ProjectsEvent::Open { path: window_path.clone(), new_window: true });
                            })),
                    )
                    .tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| this.click(ix, other(e.modifiers()), cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, e: &MouseDownEvent, _, cx| {
                            let path = menu_path.clone();
                            cx.emit(ProjectsEvent::ContextMenu { path, is_project: true, position: e.position })
                        }),
                    )
                    .into_any_element()
            }
        }
    }
}

/// `path` with the home folder as `~`.
fn tilde(path: &Path, home: &str) -> String {
    let path = path.display().to_string();
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => path,
    }
}

impl Render for ProjectsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx);
        if self.unfold.running() {
            window.request_animation_frame();
        }
        let mut rows: Vec<_> = (0..self.rows.len()).map(|ix| self.render_row(ix, &t, cx)).collect();
        // The tags being edited: a field under the project's (first) row.
        if let Some(tagging) = &self.tagging
            && let Some(ix) = self.rows.iter().position(|r| matches!(r, Row::Project { node, .. } if node.path == tagging.path))
        {
            let focused = tagging.field.read(cx).focus_handle().is_focused(window);
            let depth = match &self.rows[ix] {
                Row::Project { depth, .. } => *depth,
                _ => 0,
            };
            rows.insert(
                ix + 1,
                div()
                    .pl(px(t.style.row_inset + (depth + 1) as f32 * INDENT))
                    .pr(px(t.style.row_inset))
                    .py(px(space::S2))
                    .child(field_box(&t, focused).child(tagging.field.clone()))
                    .into_any_element(),
            );
        }
        // Every tag in use, to filter by with a click.
        let (wanted, _) = tags::split_query(&self.query);
        let all = self.tags.all();
        let tag_bar = (!all.is_empty()).then(|| {
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .gap(px(space::S4))
                .mx(px(t.style.row_inset))
                .mb(px(t.style.row_inset))
                .text_size(px(fonts::CAPTION))
                .children(all.into_iter().enumerate().map(|(i, tag)| {
                    let on = wanted.iter().any(|w| w.eq_ignore_ascii_case(&tag));
                    chip(&t, if on { ChipTone::Accent } else { ChipTone::Neutral })
                        .id(("projects-tag", i))
                        .cursor_pointer()
                        .child(tag.clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.toggle_tag(&tag, window, cx)))
                }))
        });
        let focused = self.field.read(cx).focus_handle().is_focused(window);
        let field = field_box(&t, focused).flex_1().min_w_0().child(self.field.clone());
        let top = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(space::S4))
            .mx(px(t.style.row_inset))
            .my(px(t.style.row_inset))
            .child(field)
            .child(
                icon_button(&t, "projects-refresh", REFRESH_ICON, t.style.icon_button_small(), self.scanning)
                    .on_click(cx.listener(|this, _, _, cx| this.scan(cx))),
            );
        let list = self
            .scroll
            .render("projects", window, div().pb(px(t.style.row_inset)).flex().flex_col().children(rows))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .flex_1()
            .min_h_0();
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            // The field's moves, before the editor runs them (keys arrive
            // as commands): up and down go through the list; with no
            // filter, left and right fold and unfold.
            .capture_action(cx.listener(|this, action: &RunCommand, window, cx| {
                // Keys in the tags field are its own.
                if !this.field.read(cx).focus_handle().is_focused(window) {
                    return;
                }
                let fold = |this: &mut Self, open: bool, cx: &mut Context<Self>| {
                    if let Some(Row::Folder { path, .. }) = this.cursor.and_then(|i| this.rows.get(i)).cloned() {
                        this.toggle(&path, open, cx);
                    }
                };
                match action.id.as_ref() {
                    "edit.move_up" => this.move_cursor(-1, cx),
                    "edit.move_down" => this.move_cursor(1, cx),
                    "edit.move_page_up" => this.move_cursor(-PAGE, cx),
                    "edit.move_page_down" => this.move_cursor(PAGE, cx),
                    "edit.move_left" if this.query.is_empty() => fold(this, false, cx),
                    "edit.move_right" if this.query.is_empty() => fold(this, true, cx),
                    "edit.newline_always" => this.activate(true, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            // Ctrl Enter, which nothing in the field takes (Shift Enter
            // comes as a command, above).
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "enter"
                    && e.keystroke.modifiers.control
                    && this.field.read(cx).focus_handle().is_focused(window)
                {
                    this.activate(true, cx);
                    cx.stop_propagation();
                }
            }))
            .child(top)
            .children(tag_bar)
            .child(list)
    }
}

/// Ctrl or Shift held: open a project the other way.
fn other(m: Modifiers) -> bool {
    m.control || m.shift
}

/// A row's details on hover: name, path, then what is known of the project.
#[derive(Clone)]
struct Tip {
    title: String,
    path: PathBuf,
    fields: Vec<(String, String)>,
}

impl Tip {
    fn of(node: &Node) -> Self {
        let m = &node.metadata;
        let mut fields = Vec::new();
        let mut add = |label: &str, value: Option<String>| {
            if let Some(v) = value.filter(|v| !v.is_empty()) {
                fields.push((label.to_string(), v));
            }
        };
        add("Types", Some(node.kinds.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", ")));
        add("Description", m.description.clone());
        add("Version", m.version.clone());
        add("Branch", m.branch.clone());
        add("Dependencies", m.dependencies.filter(|n| *n > 0).map(|n| format!("{n} packages")));
        add("Scripts", m.scripts.filter(|n| *n > 0).map(|n| format!("{n} available")));
        for (label, value) in &m.extra {
            add(label, Some(value.clone()));
        }
        Self { title: node.name.clone(), path: node.path.clone(), fields }
    }
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        let home = std::env::var("HOME").unwrap_or_default();
        div()
            .max_w(px(TIP_W))
            .p(px(space::S8))
            .flex()
            .flex_col()
            .gap(px(space::S4))
            .raised(&t)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::SECONDARY))
            .text_color(t.text)
            .child(div().font_weight(gpui::FontWeight::MEDIUM).child(self.title.clone()))
            .child(div().text_color(t.text_faint).child(tilde(&self.path, &home)))
            .children(self.fields.iter().map(|(label, value)| {
                div()
                    .flex()
                    .gap(px(space::S6))
                    .child(div().flex_none().text_color(t.text_muted).child(format!("{label}:")))
                    .child(div().min_w_0().child(value.clone()))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_is_stable_and_follows_the_theme() {
        let (light, _) = title_tint(Path::new("/r/yaat"), false, true);
        let (dark, _) = title_tint(Path::new("/x/yaat"), true, true);
        // Same name, same hue, wherever it is.
        assert_eq!(light.h, dark.h);
        assert!(light.l > dark.l);
        // "a" is 97: hue 97.
        assert!((title_tint(Path::new("/a"), false, true).0.h - 97. / 360.).abs() < 1e-6);
    }

    #[test]
    fn auto_opens_a_new_window_from_a_project_and_modifiers_flip_it() {
        let auto = ClickAction::Auto;
        assert_eq!(auto.new_window(true, true, false), Some(true));
        assert_eq!(auto.new_window(true, true, true), Some(false));
        assert_eq!(auto.new_window(false, true, false), Some(false));
        assert_eq!(auto.new_window(false, false, true), Some(true));
        assert_eq!(ClickAction::CurrentWindow.new_window(true, true, true), Some(true));
        // Only selecting: a click selects, Ctrl click opens a new window, Enter here.
        assert_eq!(ClickAction::None.new_window(true, true, false), None);
        assert_eq!(ClickAction::None.new_window(true, true, true), Some(true));
        assert_eq!(ClickAction::None.new_window(true, false, false), Some(false));
    }

    #[test]
    fn click_and_tint_do_not_rescan() {
        let base = ProjectsSettings::default();
        let other = ProjectsSettings { click: ClickAction::NewWindow, title_bar_tint: false, ..base.clone() };
        assert!(!base.scans_differently(&other));
        assert!(base.scans_differently(&ProjectsSettings { show_hidden: true, ..base.clone() }));
    }
}
