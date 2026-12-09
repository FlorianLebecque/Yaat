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
