//! The panel system's model (Stele: project/yaat/architecture/panel-system):
//! every tab lives in a pane. The editor area and each of the three docks is
//! a region: a tree of splits whose leaves are panes. The editor area splits
//! both ways; side docks only stack (column), the bottom dock only goes side
//! by side (row). Plain data, no GPUI, saved as JSON per project.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    agent::view::{AGENT, AGENTS},
    editor::FILE,
    files::{projects::PROJECTS, tree::FILE_TREE},
    git::{DiffOf, GIT_DIFF, GIT_GRAPH, GIT_HISTORY, SOURCE_CONTROL, issues::ISSUE},
    lang::lsp::{PROBLEMS, REFERENCES},
    shell::workspace::VIEWER,
    terminal::view::{TERMINAL, TERMINALS},
};

pub type TabId = u64;
pub type PaneId = u64;

/// What a tab shows: a kind registered by the module that owns it
/// (`Registry::tab_kind`; its id is the `tab.kind` context key), and a path
/// relative to the project root and a detail, as the kind reads them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct TabKind {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl TabKind {
    /// A tab of kind `kind`, with no path or detail.
    pub fn of(kind: &str) -> TabKind {
        TabKind { kind: kind.to_string(), path: None, detail: None }
    }

    /// A tab of kind `kind` on `path`, relative to the project root.
    pub fn with_path(kind: &str, path: impl Into<PathBuf>) -> TabKind {
        TabKind { path: Some(path.into()), ..TabKind::of(kind) }
    }

    pub fn with_detail(self, detail: impl Into<String>) -> TabKind {
        TabKind { detail: Some(detail.into()), ..self }
    }

    pub fn is(&self, kind: &str) -> bool {
        self.kind == kind
    }
}

/// A tab kind as read from disk: as it is saved now, or as the closed enum
/// layouts were saved in before kinds were registered.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Now {
        kind: String,
        #[serde(default)]
        path: Option<PathBuf>,
        #[serde(default)]
        detail: Option<String>,
    },
    Before(Legacy),
}

#[derive(Deserialize)]
enum Legacy {
    FileTree,
    File(PathBuf),
    Agent,
    Agents,
    Terminal,
    Terminals,
    Projects,
    References,
    Problems,
    Viewer { viewer: String, path: PathBuf },
    GitDiff { path: PathBuf, of: DiffOf },
    SourceControl,
    GitHistory(PathBuf),
    GitGraph(PathBuf),
    Issue(u64),
}

impl From<Stored> for TabKind {
    fn from(stored: Stored) -> TabKind {
        let legacy = match stored {
            Stored::Now { kind, path, detail } => return TabKind { kind, path, detail },
            Stored::Before(legacy) => legacy,
        };
        match legacy {
            Legacy::FileTree => TabKind::of(FILE_TREE),
            Legacy::File(path) => TabKind::with_path(FILE, path),
            Legacy::Agent => TabKind::of(AGENT),
            Legacy::Agents => TabKind::of(AGENTS),
            Legacy::Terminal => TabKind::of(TERMINAL),
            Legacy::Terminals => TabKind::of(TERMINALS),
            Legacy::Projects => TabKind::of(PROJECTS),
            Legacy::References => TabKind::of(REFERENCES),
            Legacy::Problems => TabKind::of(PROBLEMS),
            Legacy::Viewer { viewer, path } => TabKind::with_path(VIEWER, path).with_detail(viewer),
            Legacy::GitDiff { path, of } => TabKind::with_path(GIT_DIFF, path).with_detail(of.detail()),
            Legacy::SourceControl => TabKind::of(SOURCE_CONTROL),
            Legacy::GitHistory(path) => TabKind::with_path(GIT_HISTORY, path),
            Legacy::GitGraph(path) => TabKind::with_path(GIT_GRAPH, path),
            Legacy::Issue(number) => TabKind::of(ISSUE).with_detail(number.to_string()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub tabs: Vec<TabId>,
    pub active: usize,
}

impl Pane {
    pub fn active_tab(&self) -> Option<TabId> {
        self.tabs.get(self.active).copied()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    pub const ALL: [DockSide; 3] = [DockSide::Left, DockSide::Right, DockSide::Bottom];
}

/// The editor area or one dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Region {
    Center,
    Dock(DockSide),
}

impl Region {
    pub const ALL: [Region; 4] = [
        Region::Center,
        Region::Dock(DockSide::Left),
        Region::Dock(DockSide::Right),
        Region::Dock(DockSide::Bottom),
    ];

    /// The one axis a dock splits along, following its free space; the
    /// editor area splits both ways (`None`).
    pub fn split_axis(self) -> Option<Axis> {
        match self {
            Region::Center => None,
            Region::Dock(DockSide::Bottom) => Some(Axis::Row),
            Region::Dock(_) => Some(Axis::Column),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    pub root: Node,
    /// Width for side docks, height for the bottom dock, in pixels.
    pub size: f32,
    pub open: bool,
}

/// `Row`: children side by side. `Column`: stacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    Row,
    Column,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Pane(PaneId),
    /// `sizes` are fractions of the split, one per child, summing to 1.
    Split { axis: Axis, children: Vec<Node>, sizes: Vec<f32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    /// The axis a split on this edge runs along.
    pub fn axis(self) -> Axis {
        match self {
            Edge::Left | Edge::Right => Axis::Row,
            Edge::Top | Edge::Bottom => Axis::Column,
        }
    }
}

/// Where a dragged tab lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Into a pane's tab strip, before `index` (None: at the end).
    Pane { pane: PaneId, index: Option<usize> },
    /// A new pane beside `pane`, on an edge its region splits along.
    Split { pane: PaneId, edge: Edge },
    /// Into a hidden dock, opening it.
    Dock(DockSide),
}

pub const MIN_DOCK: f32 = 160.;
pub const MIN_SPLIT: f32 = 0.1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub tabs: BTreeMap<TabId, TabKind>,
    pub panes: BTreeMap<PaneId, Pane>,
    pub left: Dock,
    pub right: Dock,
    pub bottom: Dock,
    pub center: Node,
    /// The editor-area pane files open in: the last one used.
    pub active_center: PaneId,
    /// File tree folders that are expanded, relative to the root.
    #[serde(default)]
    pub expanded: Vec<PathBuf>,
    /// The Claude Code session each agent tab shows, reopened on restart.
    #[serde(default)]
    pub sessions: BTreeMap<TabId, String>,
    /// The folded blocks of each file tab, by opening line.
    #[serde(default)]
    pub folds: BTreeMap<TabId, Vec<usize>>,
    next_id: u64,
}

impl Default for Layout {
    /// File tree in the left dock, an agent in the right dock (closed), one
    /// empty editor pane.
    fn default() -> Self {
        let mut layout = Self {
            tabs: BTreeMap::new(),
            panes: BTreeMap::new(),
            left: Dock { root: Node::Pane(0), size: 260., open: true },
            right: Dock { root: Node::Pane(0), size: 380., open: false },
            bottom: Dock { root: Node::Pane(0), size: 240., open: false },
            center: Node::Pane(0),
            active_center: 0,
            expanded: Vec::new(),
            sessions: BTreeMap::new(),
            folds: BTreeMap::new(),
            next_id: 1,
        };
        for side in DockSide::ALL {
            layout.dock_mut(side).root = Node::Pane(layout.new_pane());
        }
        let center = layout.new_pane();
        layout.center = Node::Pane(center);
        layout.active_center = center;
        layout.add_tab(TabKind::of(FILE_TREE), layout.dock_pane(DockSide::Left));
        layout.add_tab(TabKind::of(AGENT), layout.dock_pane(DockSide::Right));
        layout
    }
}

impl Layout {
    fn next(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn new_pane(&mut self) -> PaneId {
        let id = self.next();
        self.panes.insert(id, Pane::default());
        id
    }

    pub fn dock(&self, side: DockSide) -> &Dock {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }

    pub fn dock_mut(&mut self, side: DockSide) -> &mut Dock {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }

    pub fn root(&self, region: Region) -> &Node {
        match region {
            Region::Center => &self.center,
            Region::Dock(side) => &self.dock(side).root,
        }
    }

    fn root_mut(&mut self, region: Region) -> &mut Node {
        match region {
            Region::Center => &mut self.center,
            Region::Dock(side) => &mut self.dock_mut(side).root,
        }
    }

    pub fn panes_in(&self, region: Region) -> Vec<PaneId> {
        let mut out = Vec::new();
        collect_panes(self.root(region), &mut out);
        out
    }

    pub fn region_of(&self, pane: PaneId) -> Option<Region> {
        Region::ALL.into_iter().find(|r| self.panes_in(*r).contains(&pane))
    }

    pub fn dock_of(&self, pane: PaneId) -> Option<DockSide> {
        match self.region_of(pane)? {
            Region::Dock(side) => Some(side),
            Region::Center => None,
        }
    }

    /// The dock's first pane: where a tab dropped on the hidden dock goes.
    pub fn dock_pane(&self, side: DockSide) -> PaneId {
        self.panes_in(Region::Dock(side))[0]
    }

    pub fn dock_is_empty(&self, side: DockSide) -> bool {
        self.panes_in(Region::Dock(side)).iter().all(|p| self.panes[p].tabs.is_empty())
    }

    /// Shown: open and holding at least one tab.
    pub fn dock_visible(&self, side: DockSide) -> bool {
        self.dock(side).open && !self.dock_is_empty(side)
    }

    /// On screen: the active tab of its pane, in the editor area or an open dock.
    pub fn shows(&self, tab: TabId) -> bool {
        self.pane_of(tab).is_some_and(|p| {
            self.panes[&p].active_tab() == Some(tab) && self.dock_of(p).is_none_or(|side| self.dock_visible(side))
        })
    }

    pub fn pane_of(&self, tab: TabId) -> Option<PaneId> {
        self.panes.iter().find(|(_, p)| p.tabs.contains(&tab)).map(|(id, _)| *id)
    }

    pub fn find_tab(&self, kind: &TabKind) -> Option<TabId> {
        self.tabs.iter().find(|(_, k)| *k == kind).map(|(id, _)| *id)
    }

    pub fn add_tab(&mut self, kind: TabKind, pane: PaneId) -> TabId {
        let id = self.next();
        self.tabs.insert(id, kind);
        let pane = self.panes.get_mut(&pane).expect("unknown pane");
        pane.tabs.push(id);
        pane.active = pane.tabs.len() - 1;
        id
    }

    /// Shows a file tab of any kind (a file, a viewer): activates it if
    /// open, else opens it in the last-used editor pane.
    pub fn open(&mut self, kind: TabKind) -> TabId {
        let tab = match self.find_tab(&kind) {
            Some(tab) => tab,
            None => self.add_tab(kind, self.active_center),
        };
        self.activate(tab);
        tab
    }

    /// Makes `tab` the active one in its pane, and opens its dock.
    pub fn activate(&mut self, tab: TabId) {
        let Some(pane_id) = self.pane_of(tab) else { return };
        let pane = self.panes.get_mut(&pane_id).unwrap();
        pane.active = pane.tabs.iter().position(|t| *t == tab).unwrap();
        match self.dock_of(pane_id) {
            Some(side) => self.dock_mut(side).open = true,
            None => self.active_center = pane_id,
        }
    }

    pub fn close(&mut self, tab: TabId) {
        if let Some(pane) = self.pane_of(tab) {
            self.detach(tab, pane);
            self.tabs.remove(&tab);
            self.sessions.remove(&tab);
            self.folds.remove(&tab);
            self.cleanup();
        }
    }

    pub fn move_tab(&mut self, tab: TabId, target: Target) {
        let Some(from) = self.pane_of(tab) else { return };
        // Splitting a pane off itself with its only tab changes nothing.
        if let Target::Split { pane, .. } = target
            && pane == from
            && self.panes[&from].tabs.len() == 1
        {
            return;
        }
        // A region splits only along its axis.
        if let Target::Split { pane, edge } = target {
            let Some(region) = self.region_of(pane) else { return };
            if region.split_axis().is_some_and(|axis| axis != edge.axis()) {
                return;
            }
        }

        let from_index = self.panes[&from].tabs.iter().position(|t| *t == tab).unwrap();
        self.detach(tab, from);
        let to = match target {
            Target::Pane { pane, index } => {
                // Removing the tab shifted later tabs in the same strip.
                let index = index.map(|i| if pane == from && i > from_index { i - 1 } else { i });
                self.insert(tab, pane, index);
                pane
            }
            Target::Dock(side) => {
                let pane = self.dock_pane(side);
                self.insert(tab, pane, None);
                pane
            }
            Target::Split { pane, edge } => {
                let region = self.region_of(pane).expect("pane in no region");
                let new = self.new_pane();
                self.insert(tab, new, None);
                split_at(self.root_mut(region), pane, new, edge);
                new
            }
        };
        if let Some(side) = self.dock_of(to) {
            self.dock_mut(side).open = true;
        } else {
            self.active_center = to;
        }
        self.cleanup();
    }

    /// Opens a tab of `kind` where a tab dragged in from outside the strips
    /// drops (`target`), as `move_tab` would move one there; the tab already
    /// showing `kind` moves there instead. None when the target refuses it
    /// (a split across its region's axis).
    pub fn open_at(&mut self, kind: TabKind, target: Target) -> Option<TabId> {
        let pane = match target {
            Target::Pane { pane, .. } => pane,
            Target::Split { pane, edge } => {
                let region = self.region_of(pane)?;
                if region.split_axis().is_some_and(|axis| axis != edge.axis()) {
                    return None;
                }
                pane
            }
            Target::Dock(side) => self.dock_pane(side),
        };
        let tab = match self.find_tab(&kind) {
            Some(tab) => tab,
            None => self.add_tab(kind, pane),
        };
        self.move_tab(tab, target);
        Some(tab)
    }

    pub fn resize_dock(&mut self, side: DockSide, size: f32, max: f32) {
        self.dock_mut(side).size = size.clamp(MIN_DOCK, max.max(MIN_DOCK));
    }

    /// Moves the boundary after child `index` of the split at `path` (child
    /// indices from the region's root) to `fraction` of the split's length.
    pub fn resize_split(&mut self, region: Region, path: &[usize], index: usize, fraction: f32) {
        let Some(Node::Split { sizes, .. }) = node_at(self.root_mut(region), path) else { return };
        if index + 1 >= sizes.len() {
            return;
        }
        let before: f32 = sizes[..index].iter().sum();
        let pair = sizes[index] + sizes[index + 1];
        let first = (fraction - before).clamp(MIN_SPLIT, pair - MIN_SPLIT);
        sizes[index] = first;
        sizes[index + 1] = pair - first;
    }

    pub fn center_panes(&self) -> Vec<PaneId> {
        self.panes_in(Region::Center)
    }

    pub fn all_panes(&self) -> Vec<PaneId> {
        Region::ALL.into_iter().flat_map(|r| self.panes_in(r)).collect()
    }

    fn detach(&mut self, tab: TabId, pane: PaneId) {
        let pane = self.panes.get_mut(&pane).unwrap();
        let ix = pane.tabs.iter().position(|t| *t == tab).unwrap();
        pane.tabs.remove(ix);
        if pane.active > ix || pane.active >= pane.tabs.len() {
            pane.active = pane.active.saturating_sub(1);
        }
    }

    fn insert(&mut self, tab: TabId, pane: PaneId, index: Option<usize>) {
        let pane = self.panes.get_mut(&pane).expect("unknown pane");
        let index = index.unwrap_or(pane.tabs.len()).min(pane.tabs.len());
        pane.tabs.insert(index, tab);
        pane.active = index;
    }

    /// Drops empty panes (keeping one per region) and collapses splits left
    /// with a single child.
    fn cleanup(&mut self) {
        for region in Region::ALL {
            let empty: Vec<PaneId> =
                self.panes_in(region).into_iter().filter(|p| self.panes[p].tabs.is_empty()).collect();
            for pane in empty {
                if self.panes_in(region).len() > 1 {
                    remove_pane(self.root_mut(region), pane);
                    self.panes.remove(&pane);
                }
            }
        }
        if !self.center_panes().contains(&self.active_center) {
            self.active_center = self.center_panes()[0];
        }
    }

    /// Repairs a layout read from disk: forgets tabs whose file is gone
    /// (`shows_file`: the kinds whose path is a file they show) and panes no
    /// part of the layout points at.
    pub fn sanitize(&mut self, root: &Path, shows_file: &dyn Fn(&TabKind) -> bool) {
        let gone: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|(_, k)| shows_file(k) && k.path.as_ref().is_some_and(|p| !root.join(p).is_file()))
            .map(|(id, _)| *id)
            .collect();
        for tab in gone {
            self.close(tab);
        }
        self.sessions.retain(|t, _| self.tabs.contains_key(t));
        let used = self.all_panes();
        self.panes.retain(|id, _| used.contains(id));
        for pane in self.panes.values_mut() {
            pane.tabs.retain(|t| self.tabs.contains_key(t));
            pane.active = pane.active.min(pane.tabs.len().saturating_sub(1));
        }
    }
}

/// The docks as every project shares them (Florian, 2026-12-08): their
/// splits, sizes and whether they are open, and in each pane its panels
/// (`is_panel`: kinds every project has once, like the file tree or the
/// Terminals list; the registry says which). A project's own tabs in the
/// docks (an agent's session, a terminal, a file) are not in it; they stay
/// with the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedDocks {
    pub left: SharedDock,
    pub right: SharedDock,
    pub bottom: SharedDock,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedDock {
    pub root: SharedNode,
    pub size: f32,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum SharedNode {
    /// A pane's panels, in order, and the one shown (an index among them).
    Pane { panels: Vec<TabKind>, active: usize },
    Split { axis: Axis, children: Vec<SharedNode>, sizes: Vec<f32> },
}

impl SharedDocks {
    fn dock(&self, side: DockSide) -> &SharedDock {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }
}

impl Layout {
    /// The docks' arrangement to share with every project.
    pub fn shared_docks(&self, is_panel: &dyn Fn(&TabKind) -> bool) -> SharedDocks {
        let node = |n: &Node| self.shared_node(n, is_panel);
        let dock = |side: DockSide| {
            let d = self.dock(side);
            SharedDock { root: node(&d.root), size: d.size, open: d.open }
        };
        SharedDocks { left: dock(DockSide::Left), right: dock(DockSide::Right), bottom: dock(DockSide::Bottom) }
    }

    fn shared_node(&self, node: &Node, is_panel: &dyn Fn(&TabKind) -> bool) -> SharedNode {
        match node {
            Node::Pane(id) => {
                let pane = &self.panes[id];
                let panels: Vec<TabKind> = pane.tabs.iter().map(|t| self.tabs[t].clone()).filter(|k| is_panel(k)).collect();
                // The shown tab, if a panel; else the first.
                let active = pane
                    .active_tab()
                    .and_then(|t| panels.iter().position(|k| *k == self.tabs[&t]))
                    .unwrap_or(0);
                SharedNode::Pane { panels, active }
            }
            Node::Split { axis, children, sizes } => SharedNode::Split {
                axis: *axis,
                children: children.iter().map(|c| self.shared_node(c, is_panel)).collect(),
                sizes: sizes.clone(),
            },
        }
    }

    /// Arranges the docks as `shared` says. Panels come from wherever they
    /// were in the docks (keeping their tab, so their state); a panel the
    /// editor area holds stays there. The project's own dock tabs go back to
    /// the pane at the same place in their dock (the n-th pane, else the last).
    pub fn apply_shared_docks(&mut self, shared: &SharedDocks, is_panel: &dyn Fn(&TabKind) -> bool) {
        let in_center: Vec<TabKind> =
            self.center_panes().iter().flat_map(|p| self.panes[p].tabs.iter().map(|t| self.tabs[t].clone())).collect();
        // Panels anywhere in the docks, by kind; the project's own tabs, by dock and pane.
        let mut panels: Vec<(TabKind, TabId)> = Vec::new();
        let mut own: Vec<(DockSide, usize, Vec<TabId>)> = Vec::new();
        for side in DockSide::ALL {
            for (i, pane) in self.panes_in(Region::Dock(side)).into_iter().enumerate() {
                let tabs = self.panes.remove(&pane).unwrap_or_default().tabs;
                let (mine, theirs): (Vec<TabId>, Vec<TabId>) = tabs.into_iter().partition(|t| is_panel(&self.tabs[t]));
                panels.extend(mine.into_iter().map(|t| (self.tabs[&t].clone(), t)));
                own.push((side, i, theirs));
            }
        }
        // Panels the shared arrangement leaves out are closed.
        let placed: Vec<TabKind> = DockSide::ALL.iter().flat_map(|s| shared_panels(&shared.dock(*s).root)).collect();
        for (kind, tab) in &panels {
            if !placed.contains(kind) || in_center.contains(kind) {
                self.tabs.remove(tab);
            }
        }
        for side in DockSide::ALL {
            let d = shared.dock(side);
            let mut panes = Vec::new();
            let root = self.build_shared(&d.root, &mut panels, &in_center, &mut panes);
            let dock = self.dock_mut(side);
            dock.root = root;
            dock.size = d.size;
            dock.open = d.open;
            for (s, i, tabs) in own.iter().filter(|(s, ..)| *s == side) {
                debug_assert_eq!(*s, side);
                let pane = panes[(*i).min(panes.len() - 1)];
                self.panes.get_mut(&pane).unwrap().tabs.extend(tabs);
            }
        }
        // Dropping panels may leave a dock's pane empty.
        self.cleanup();
    }

    fn build_shared(&mut self, node: &SharedNode, panels: &mut Vec<(TabKind, TabId)>, in_center: &[TabKind], panes: &mut Vec<PaneId>) -> Node {
        match node {
            SharedNode::Pane { panels: kinds, active } => {
                let pane = self.new_pane();
                panes.push(pane);
                let mut tabs = Vec::new();
                for kind in kinds.iter().filter(|k| !in_center.contains(k)) {
                    let tab = match panels.iter().position(|(k, _)| k == kind) {
                        Some(i) => panels.remove(i).1,
                        None => {
                            let tab = self.next();
                            self.tabs.insert(tab, kind.clone());
                            tab
                        }
                    };
                    tabs.push(tab);
                }
                let p = self.panes.get_mut(&pane).unwrap();
                p.active = (*active).min(tabs.len().saturating_sub(1));
                p.tabs = tabs;
                Node::Pane(pane)
            }
            SharedNode::Split { axis, children, sizes } => Node::Split {
                axis: *axis,
                children: children.iter().map(|c| self.build_shared(c, panels, in_center, panes)).collect(),
                sizes: sizes.clone(),
            },
        }
    }
}

fn shared_panels(node: &SharedNode) -> Vec<TabKind> {
    match node {
        SharedNode::Pane { panels, .. } => panels.clone(),
        SharedNode::Split { children, .. } => children.iter().flat_map(shared_panels).collect(),
    }
}

/// A rectangle. In the editor area's unit space (0..1 on both axes) for pane
/// geometry; in pixels for hit-testing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const UNIT: Rect = Rect { x: 0., y: 0., w: 1., h: 1. };

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// This unit-space rect placed in `outer`, a pixel rect.
    pub fn within(&self, outer: Rect) -> Rect {
        Rect {
            x: outer.x + self.x * outer.w,
            y: outer.y + self.y * outer.h,
            w: self.w * outer.w,
            h: self.h * outer.h,
        }
    }
}

/// The boundary between two children of a split, draggable to resize.
#[derive(Clone, Debug, PartialEq)]
pub struct Handle {
    pub path: Vec<usize>,
    pub index: usize,
    pub axis: Axis,
    /// The whole split, in unit space.
    pub split: Rect,
    /// Where the boundary sits along the split's axis, in unit space.
    pub at: f32,
}

/// Which part of a pane the pointer is over when dropping: an edge (within
/// the outer quarter, nearest edge wins) or the middle (`None`). `axis`
/// limits the edges to those a region splits along.
pub fn drop_edge(pane: Rect, x: f32, y: f32, axis: Option<Axis>) -> Option<Edge> {
    let fx = (x - pane.x) / pane.w;
    let fy = (y - pane.y) / pane.h;
    [(fx, Edge::Left), (1. - fx, Edge::Right), (fy, Edge::Top), (1. - fy, Edge::Bottom)]
        .into_iter()
        .filter(|(d, e)| *d < 0.25 && axis.is_none_or(|a| a == e.axis()))
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, e)| e)
}

impl Layout {
    /// Each pane's rect in its region's unit space. Gaps are left to the
    /// renderer, so fractions stay exact while a window resizes.
    pub fn pane_rects(&self, region: Region) -> Vec<(PaneId, Rect)> {
        let mut panes = Vec::new();
        walk(self.root(region), Rect::UNIT, &mut Vec::new(), &mut panes, &mut Vec::new());
        panes
    }

    pub fn handles(&self, region: Region) -> Vec<Handle> {
        let mut handles = Vec::new();
        walk(self.root(region), Rect::UNIT, &mut Vec::new(), &mut Vec::new(), &mut handles);
        handles
    }
}

fn walk(node: &Node, rect: Rect, path: &mut Vec<usize>, panes: &mut Vec<(PaneId, Rect)>, handles: &mut Vec<Handle>) {
    let (axis, children, sizes) = match node {
        Node::Pane(p) => return panes.push((*p, rect)),
        Node::Split { axis, children, sizes } => (*axis, children, sizes),
    };
    let mut offset = 0.;
    for (ix, child) in children.iter().enumerate() {
        let f = sizes[ix];
        let child_rect = match axis {
            Axis::Row => Rect { x: rect.x + offset * rect.w, w: f * rect.w, ..rect },
            Axis::Column => Rect { y: rect.y + offset * rect.h, h: f * rect.h, ..rect },
        };
        if ix > 0 {
            let at = match axis {
                Axis::Row => child_rect.x,
                Axis::Column => child_rect.y,
            };
            handles.push(Handle { path: path.clone(), index: ix - 1, axis, split: rect, at });
        }
        path.push(ix);
        walk(child, child_rect, path, panes, handles);
        path.pop();
        offset += f;
    }
}

fn collect_panes(node: &Node, out: &mut Vec<PaneId>) {
    match node {
        Node::Pane(p) => out.push(*p),
        Node::Split { children, .. } => children.iter().for_each(|c| collect_panes(c, out)),
    }
}

fn node_at<'a>(node: &'a mut Node, path: &[usize]) -> Option<&'a mut Node> {
    match path.split_first() {
        None => Some(node),
        Some((ix, rest)) => match node {
            Node::Split { children, .. } => node_at(children.get_mut(*ix)?, rest),
            Node::Pane(_) => None,
        },
    }
}

/// Puts `new` beside `target` on `edge`. Joins the parent split when it runs
/// along the same axis, so repeated splits share space evenly instead of nesting.
fn split_at(node: &mut Node, target: PaneId, new: PaneId, edge: Edge) -> bool {
    let axis = edge.axis();
    let after = matches!(edge, Edge::Right | Edge::Bottom);
    match node {
        Node::Pane(p) if *p == target => {
            let old = Node::Pane(target);
            let added = Node::Pane(new);
            let children = if after { vec![old, added] } else { vec![added, old] };
            *node = Node::Split { axis, children, sizes: vec![0.5, 0.5] };
            true
        }
        Node::Pane(_) => false,
        Node::Split { axis: split_axis, children, sizes } => {
            if *split_axis == axis
                && let Some(ix) = children.iter().position(|c| *c == Node::Pane(target))
            {
                let half = sizes[ix] / 2.;
                sizes[ix] = half;
                let at = if after { ix + 1 } else { ix };
                children.insert(at, Node::Pane(new));
                sizes.insert(at, half);
                return true;
            }
            children.iter_mut().any(|c| split_at(c, target, new, edge))
        }
    }
}

fn remove_pane(node: &mut Node, pane: PaneId) -> bool {
    let Node::Split { children, sizes, .. } = node else { return false };
    if let Some(ix) = children.iter().position(|c| *c == Node::Pane(pane)) {
        children.remove(ix);
        let freed = sizes.remove(ix);
        // Give the freed space to the neighbours, in proportion.
        let total: f32 = sizes.iter().sum();
        for s in sizes.iter_mut() {
            *s += freed * *s / total;
        }
        if children.len() == 1 {
            *node = children.pop().unwrap();
        }
        return true;
    }
    children.iter_mut().any(|c| remove_pane(c, pane))
}

#[cfg(test)]
mod tests;
