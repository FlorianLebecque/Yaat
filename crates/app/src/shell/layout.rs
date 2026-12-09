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

pub type TabId = u64;
pub type PaneId = u64;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabKind {
    FileTree,
    /// Relative to the project root.
    File(PathBuf),
    Agent,
    /// The open agent sessions and the project's past ones.
    Agents,
    /// A shell in the project folder; a fresh one after a restart.
    Terminal,
    /// The open terminals.
    Terminals,
    /// The projects to switch to.
    Projects,
    /// Where the last symbol searched for is used.
    References,
    /// The project's problems, as its language servers report them.
    Problems,
    /// A file in a viewer (Stele: project/yaat/architecture/viewer-tabs):
    /// the viewer's registered id, the path relative to the project root.
    Viewer { viewer: String, path: PathBuf },
    /// A file's changes (Stele: project/scroll/architecture/git-integration),
    /// the path relative to the project root.
    GitDiff { path: PathBuf, of: DiffOf },
    /// The project's repos: their changes, commits, branches.
    SourceControl,
    /// The commits that changed a file, relative to the project root.
    GitHistory(PathBuf),
    /// A repo's commit graph, its folder relative to the project root.
    GitGraph(PathBuf),
    /// An issue (or pull request) of the project's tracker, by number.
    Issue(u64),
}

/// Which changes of a file a diff tab shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffOf {
    /// Not staged: the index against the working text.
    Unstaged,
    /// Staged: HEAD against the index.
    Staged,
    /// What a commit did: its parent against it.
    Commit(String),
}

impl TabKind {
    /// A panel every project has once (the file tree, the Terminals list):
    /// where it sits in the docks is shared by every project.
    pub fn is_panel(&self) -> bool {
        matches!(
            self,
            TabKind::FileTree
                | TabKind::Agents
                | TabKind::Terminals
                | TabKind::Projects
                | TabKind::References
                | TabKind::Problems
                | TabKind::SourceControl
        )
    }

    /// The project file the tab shows, relative to the root.
    pub fn file(&self) -> Option<&Path> {
        match self {
            TabKind::File(path) | TabKind::Viewer { path, .. } => Some(path),
            _ => None,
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
        layout.add_tab(TabKind::FileTree, layout.dock_pane(DockSide::Left));
        layout.add_tab(TabKind::Agent, layout.dock_pane(DockSide::Right));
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

    /// Repairs a layout read from disk: forgets tabs whose file is gone and
    /// panes no part of the layout points at.
    pub fn sanitize(&mut self, root: &Path) {
        let gone: Vec<TabId> = self
            .tabs
            .iter()
            .filter(|(_, k)| k.file().is_some_and(|p| !root.join(p).is_file()))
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
/// (`TabKind::is_panel`). A project's own tabs in the docks (an agent's
/// session, a terminal, a file) are not in it; they stay with the project.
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
    pub fn shared_docks(&self) -> SharedDocks {
        let node = |n: &Node| self.shared_node(n);
        let dock = |side: DockSide| {
            let d = self.dock(side);
            SharedDock { root: node(&d.root), size: d.size, open: d.open }
        };
        SharedDocks { left: dock(DockSide::Left), right: dock(DockSide::Right), bottom: dock(DockSide::Bottom) }
    }

    fn shared_node(&self, node: &Node) -> SharedNode {
        match node {
            Node::Pane(id) => {
                let pane = &self.panes[id];
                let panels: Vec<TabKind> = pane.tabs.iter().map(|t| self.tabs[t].clone()).filter(TabKind::is_panel).collect();
                // The shown tab, if a panel; else the first.
                let active = pane
                    .active_tab()
                    .and_then(|t| panels.iter().position(|k| *k == self.tabs[&t]))
                    .unwrap_or(0);
                SharedNode::Pane { panels, active }
            }
            Node::Split { axis, children, sizes } => SharedNode::Split {
                axis: *axis,
                children: children.iter().map(|c| self.shared_node(c)).collect(),
                sizes: sizes.clone(),
            },
        }
    }

    /// Arranges the docks as `shared` says. Panels come from wherever they
    /// were in the docks (keeping their tab, so their state); a panel the
    /// editor area holds stays there. The project's own dock tabs go back to
    /// the pane at the same place in their dock (the n-th pane, else the last).
    pub fn apply_shared_docks(&mut self, shared: &SharedDocks) {
        let in_center: Vec<TabKind> =
            self.center_panes().iter().flat_map(|p| self.panes[p].tabs.iter().map(|t| self.tabs[t].clone())).collect();
        // Panels anywhere in the docks, by kind; the project's own tabs, by dock and pane.
        let mut panels: Vec<(TabKind, TabId)> = Vec::new();
        let mut own: Vec<(DockSide, usize, Vec<TabId>)> = Vec::new();
        for side in DockSide::ALL {
            for (i, pane) in self.panes_in(Region::Dock(side)).into_iter().enumerate() {
                let tabs = self.panes.remove(&pane).unwrap_or_default().tabs;
                let (mine, theirs): (Vec<TabId>, Vec<TabId>) = tabs.into_iter().partition(|t| self.tabs[t].is_panel());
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
mod tests {
    use super::*;

    fn file(layout: &mut Layout, name: &str) -> TabId {
        layout.open(TabKind::File(name.into()))
    }

    fn kinds(l: &Layout, side: DockSide) -> Vec<Vec<TabKind>> {
        l.panes_in(Region::Dock(side)).iter().map(|p| l.panes[p].tabs.iter().map(|t| l.tabs[t].clone()).collect()).collect()
    }

    #[test]
    fn docks_arranged_in_one_project_arrange_every_other() {
        // Project A: Terminals in the right dock, Projects under the file tree, wider docks.
        let mut a = Layout::default();
        let terminals = a.add_tab(TabKind::Terminals, a.dock_pane(DockSide::Right));
        let projects = a.add_tab(TabKind::Projects, a.dock_pane(DockSide::Left));
        a.move_tab(projects, Target::Split { pane: a.dock_pane(DockSide::Left), edge: Edge::Bottom });
        a.left.size = 300.;
        a.right.open = true;
        a.activate(terminals);
        let shared = a.shared_docks();
        // Its agent session is its own: not shared.
        assert_eq!(shared.right.root, SharedNode::Pane { panels: vec![TabKind::Terminals], active: 0 });

        // Project B: its own agent in the right dock, a file open, Terminals in the bottom dock.
        let mut b = Layout::default();
        let agent = b.find_tab(&TabKind::Agent).unwrap();
        let file = b.open(TabKind::File("main.rs".into()));
        let old_terminals = b.add_tab(TabKind::Terminals, b.dock_pane(DockSide::Bottom));
        let tree = b.find_tab(&TabKind::FileTree).unwrap();
        b.apply_shared_docks(&shared);
        assert_eq!(kinds(&b, DockSide::Left), [vec![TabKind::FileTree], vec![TabKind::Projects]]);
        assert_eq!(kinds(&b, DockSide::Right), [vec![TabKind::Terminals, TabKind::Agent]]);
        assert_eq!(kinds(&b, DockSide::Bottom), [Vec::<TabKind>::new()]);
        // Panels keep their tab (and so their state), the agent its session, the file its pane.
        assert_eq!(b.find_tab(&TabKind::Terminals), Some(old_terminals));
        assert_eq!(b.find_tab(&TabKind::FileTree), Some(tree));
        assert!(b.pane_of(agent).is_some() && b.center_panes().contains(&b.pane_of(file).unwrap()));
        assert_eq!((b.left.size, b.right.open), (300., true));
        // The right pane shows the panel that was shown.
        let right = b.dock_pane(DockSide::Right);
        assert_eq!(b.panes[&right].active_tab(), Some(old_terminals));
        // Saved and read back, it is the same.
        let json = serde_json::to_string(&shared).unwrap();
        assert_eq!(serde_json::from_str::<SharedDocks>(&json).unwrap(), shared);
    }

    #[test]
    fn a_panel_the_editor_area_holds_stays_there() {
        let mut a = Layout::default();
        a.add_tab(TabKind::Problems, a.dock_pane(DockSide::Bottom));
        let shared = a.shared_docks();
        let mut b = Layout::default();
        let problems = b.open(TabKind::Problems);
        b.apply_shared_docks(&shared);
        assert_eq!(b.tabs.values().filter(|k| **k == TabKind::Problems).count(), 1);
        assert!(b.center_panes().contains(&b.pane_of(problems).unwrap()));
    }

    #[test]
    fn geometry_of_nested_splits() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");
        let first = l.active_center;
        l.move_tab(b, Target::Split { pane: first, edge: Edge::Right });
        let right = l.pane_of(b).unwrap();
        let c = file(&mut l, "c.rs");
        l.move_tab(c, Target::Split { pane: right, edge: Edge::Bottom });
        let rects: BTreeMap<_, _> = l.pane_rects(Region::Center).into_iter().collect();
        assert_eq!(rects[&l.pane_of(a).unwrap()], Rect { x: 0., y: 0., w: 0.5, h: 1. });
        assert_eq!(rects[&right], Rect { x: 0.5, y: 0., w: 0.5, h: 0.5 });
        assert_eq!(rects[&l.pane_of(c).unwrap()], Rect { x: 0.5, y: 0.5, w: 0.5, h: 0.5 });
        let handles = l.handles(Region::Center);
        assert_eq!(handles.len(), 2);
        assert_eq!((handles[0].axis, handles[0].at), (Axis::Row, 0.5));
        assert_eq!((handles[1].path.clone(), handles[1].at), (vec![1], 0.5));
    }

    #[test]
    fn a_tab_shows_when_active_in_an_open_dock_or_the_editor_area() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");
        assert!(l.shows(b) && !l.shows(a));
        l.move_tab(b, Target::Dock(DockSide::Right));
        assert!(l.shows(a) && l.shows(b));
        l.dock_mut(DockSide::Right).open = false;
        assert!(!l.shows(b));
    }

    #[test]
    fn drop_edges() {
        let r = Rect { x: 100., y: 0., w: 400., h: 200. };
        assert_eq!(drop_edge(r, 110., 100., None), Some(Edge::Left));
        assert_eq!(drop_edge(r, 490., 100., None), Some(Edge::Right));
        assert_eq!(drop_edge(r, 300., 10., None), Some(Edge::Top));
        assert_eq!(drop_edge(r, 300., 100., None), None);
        // In a corner the nearer edge wins.
        assert_eq!(drop_edge(r, 105., 190., None), Some(Edge::Left));
        // A side dock only splits top and bottom.
        assert_eq!(drop_edge(r, 105., 190., Some(Axis::Column)), Some(Edge::Bottom));
        assert_eq!(drop_edge(r, 110., 100., Some(Axis::Column)), None);
    }

    #[test]
    fn docks_split_along_their_free_space() {
        let mut l = Layout::default();
        let tree = l.find_tab(&TabKind::FileTree).unwrap();
        let left = l.dock_pane(DockSide::Left);
        let a = file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");

        // Side by side in a side dock: refused.
        l.move_tab(a, Target::Split { pane: left, edge: Edge::Right });
        assert_eq!(l.panes_in(Region::Dock(DockSide::Left)), [left]);

        // Stacked: accepted, and the editor area keeps its own pane.
        l.move_tab(a, Target::Split { pane: left, edge: Edge::Bottom });
        let lower = l.pane_of(a).unwrap();
        assert_eq!(l.panes_in(Region::Dock(DockSide::Left)), [left, lower]);
        assert_eq!(l.dock_of(lower), Some(DockSide::Left));
        assert_eq!(l.pane_of(tree), Some(left));
        let rects = l.pane_rects(Region::Dock(DockSide::Left));
        assert_eq!(rects[1].1, Rect { x: 0., y: 0.5, w: 1., h: 0.5 });

        // The bottom dock goes side by side.
        l.move_tab(b, Target::Dock(DockSide::Bottom));
        let bottom = l.dock_pane(DockSide::Bottom);
        l.move_tab(a, Target::Split { pane: bottom, edge: Edge::Top });
        assert_eq!(l.pane_of(a), Some(lower), "a bottom dock does not stack");
        l.move_tab(a, Target::Split { pane: bottom, edge: Edge::Left });
        assert_eq!(l.panes_in(Region::Dock(DockSide::Bottom)).len(), 2);
        assert_eq!(l.panes_in(Region::Dock(DockSide::Left)), [left], "emptied dock pane closed");

        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<Layout>(&json).unwrap(), l);
    }

    #[test]
    fn default_layout() {
        let l = Layout::default();
        assert!(l.dock_visible(DockSide::Left));
        assert!(!l.dock_visible(DockSide::Right), "agent dock starts closed");
        assert!(!l.dock_visible(DockSide::Bottom));
        assert_eq!(l.center_panes().len(), 1);
    }

    #[test]
    fn opening_a_file_twice_reuses_its_tab() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        file(&mut l, "b.rs");
        assert_eq!(file(&mut l, "a.rs"), a);
        let pane = &l.panes[&l.active_center];
        assert_eq!(pane.tabs.len(), 2);
        assert_eq!(pane.active_tab(), Some(a));
    }

    #[test]
    fn split_then_close_collapses() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");
        let first = l.active_center;
        l.move_tab(b, Target::Split { pane: first, edge: Edge::Right });
        assert_eq!(l.center_panes().len(), 2);
        let second = l.pane_of(b).unwrap();
        assert_eq!(l.center_panes(), [first, second]);
        assert_eq!(l.active_center, second, "files now open beside");

        // A third pane on the same axis joins the row instead of nesting.
        let c = file(&mut l, "c.rs");
        l.move_tab(c, Target::Split { pane: second, edge: Edge::Right });
        let Node::Split { children, sizes, .. } = &l.center else { panic!() };
        assert_eq!(children.len(), 3);
        assert!((sizes.iter().sum::<f32>() - 1.).abs() < 1e-5);

        l.close(b);
        l.close(c);
        assert_eq!(l.center, Node::Pane(first));
        assert_eq!(l.pane_of(a), Some(first));
    }

    #[test]
    fn last_tab_cannot_split_its_own_pane() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        let pane = l.active_center;
        let before = l.clone();
        l.move_tab(a, Target::Split { pane, edge: Edge::Left });
        assert_eq!(l, before);
    }

    #[test]
    fn tab_moves_into_dock_and_opens_it() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        l.move_tab(a, Target::Dock(DockSide::Bottom));
        assert!(l.dock_visible(DockSide::Bottom));
        assert_eq!(l.pane_of(a), Some(l.dock_pane(DockSide::Bottom)));
        assert_eq!(l.center_panes().len(), 1, "the last editor pane stays, empty");

        // The file tree leaves the left dock: the dock hides.
        let tree = l.find_tab(&TabKind::FileTree).unwrap();
        l.move_tab(tree, Target::Pane { pane: l.active_center, index: None });
        assert!(!l.dock_visible(DockSide::Left));
    }

    #[test]
    fn reorder_within_a_strip() {
        let mut l = Layout::default();
        let a = file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");
        let c = file(&mut l, "c.rs");
        let pane = l.active_center;
        // Drop `a` before `c` (index 2): it lands between b and c.
        l.move_tab(a, Target::Pane { pane, index: Some(2) });
        assert_eq!(l.panes[&pane].tabs, [b, a, c]);
    }

    #[test]
    fn resize_split_keeps_minimums() {
        let mut l = Layout::default();
        file(&mut l, "a.rs");
        let b = file(&mut l, "b.rs");
        l.move_tab(b, Target::Split { pane: l.active_center, edge: Edge::Bottom });
        l.resize_split(Region::Center, &[], 0, 0.02);
        let Node::Split { sizes, .. } = &l.center else { panic!() };
        assert_eq!(sizes[0], MIN_SPLIT);
        assert!((sizes[1] - (1. - MIN_SPLIT)).abs() < 1e-5);
    }

    #[test]
    fn round_trips_through_json_and_drops_missing_files() {
        let root = std::env::temp_dir().join(format!("yaat-layout-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("kept.rs"), "").unwrap();
        let mut l = Layout::default();
        let kept = file(&mut l, "kept.rs");
        let viewer = |path: &str| TabKind::Viewer { viewer: "c4".into(), path: path.into() };
        let kept_view = l.open(viewer("kept.rs"));
        assert_eq!(l.open(viewer("kept.rs")), kept_view, "one tab per viewer and path");
        let gone = file(&mut l, "gone.rs");
        l.move_tab(gone, Target::Split { pane: l.active_center, edge: Edge::Right });
        l.open(viewer("gone.rs"));

        let mut back: Layout = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        back.sanitize(&root);
        assert!(back.find_tab(&TabKind::File("gone.rs".into())).is_none());
        assert!(back.find_tab(&viewer("gone.rs")).is_none());
        assert_eq!(back.find_tab(&viewer("kept.rs")), Some(kept_view));
        assert_eq!(back.center_panes().len(), 1, "its emptied split collapsed");
        assert!(back.pane_of(kept).is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
