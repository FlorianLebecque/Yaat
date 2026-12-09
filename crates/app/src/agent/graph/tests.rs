use super::*;

/// main → a, b; b → c; a node whose parent is missing is a root.
const TREE: [Option<usize>; 5] = [None, Some(0), Some(0), Some(2), Some(9)];

#[test]
fn dot_source_links_children_to_parents() {
    let dot = to_dot(&TREE);
    assert!(dot.contains("rankdir=TB"), "{dot}");
    assert!(dot.contains(&format!("width={} height={}", NODE_W / 72., NODE_H / 72.)), "{dot}");
    assert!(dot.contains("n0 -> n1 [id=\"e1\"]") && dot.contains("n2 -> n3 [id=\"e3\"]"), "{dot}");
    assert!(dot.contains("  n4\n") && !dot.contains("-> n4"), "{dot}");
}

#[test]
fn reads_cards_and_edges() {
    let g = Graph::from_json(
        r#"{"bb": "0,0,500,300",
                "objects": [{"name": "n0", "pos": "250,263"}, {"name": "n1", "pos": "120,37"}],
                "edges": [{"id": "e1", "pos": "250,226 250,200 120,100 120,74"}]}"#,
    )
    .unwrap();
    let l = read(&[None, Some(0)], &g);
    assert_eq!(l.nodes[0], Rect { x: 250. - NODE_W / 2., y: 37. - NODE_H / 2., w: NODE_W, h: NODE_H });
    assert_eq!(l.edges.len(), 1);
    assert_eq!((l.edges[0].from, l.edges[0].to), (0, 1));
    assert_eq!(l.edges[0].path.points[0], (250., 74.));
}

/// A drill-down over a 800×600 body at (100, 50), the graph's two cards
/// laid out, its camera at rest.
fn drill(at: &[usize]) -> Drill {
    let d = Drill::new(true, at, EntityId::from(1u64));
    {
        let mut s = d.0.borrow_mut();
        s.body = bounds(100., 50., 800., 600.);
        s.graph = HashMap::from([
            (0, Rect { x: 0., y: 0., w: NODE_W, h: NODE_H }),
            (1, Rect { x: 0., y: 130., w: NODE_W, h: NODE_H }),
        ]);
        s.size = (NODE_W, 204.);
        let fit = s.fit(s.view);
        s.rig.step(Instant::now(), fit);
    }
    d
}

fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds { origin: point(px(x), px(y)), size: gpui::size(px(w), px(h)) }
}

fn close(a: Camera, b: Camera) -> bool {
    (a.zoom - b.zoom).abs() < 1e-4 && (a.x - b.x).abs() < 1e-2 && (a.y - b.y).abs() < 1e-2
}

#[test]
fn a_node_page_grows_out_of_its_card_and_back_into_it() {
    let d = drill(&[]);
    let graph_cam = d.0.borrow().rig.cam.unwrap();
    d.open(1);
    {
        let s = d.0.borrow();
        assert_eq!(s.view, View::Item(1));
        // The page starts inside the card, centred, and comes to rest filling the body.
        let window = s.rig.transition.as_ref().unwrap().tween_from.unwrap().rect(s.frame());
        let card = graph_cam.rect(s.graph[&1]);
        assert!(window.x >= card.x - 1e-3 && window.right() <= card.right() + 1e-3);
        assert!((window.y + window.h / 2. - (card.y + card.h / 2.)).abs() < 1e-3);
        assert_eq!(s.rig.target, Some(PAGE));
        // The graph leaving stays locked to the page through the card.
        let l = s.rig.transition.as_ref().unwrap().with.leaving.as_ref().unwrap();
        assert!(!l.above && close(s.leaving_at(l, s.rig.cam.unwrap()), graph_cam));
    }
    d.0.borrow_mut().rig.step(Instant::now() + zoom::ZOOM_IN, None);
    assert!(d.back());
    let s = d.0.borrow();
    assert_eq!(s.view, View::Root);
    assert_eq!(s.rig.target, Some(graph_cam), "back to where the graph rested");
    // The page leaving starts filling the body, drawn over the graph, and its card's text waits.
    let w = &s.rig.transition.as_ref().unwrap().with;
    let l = w.leaving.as_ref().unwrap();
    assert!(l.above && close(s.leaving_at(l, s.rig.cam.unwrap()), PAGE));
    assert_eq!(w.card, Some(1));
    drop(s);
    assert!(!d.back(), "nothing left to go back to");
}

#[test]
fn opens_on_a_page_with_the_graph_behind_it() {
    let d = drill(&[1]);
    assert_eq!(d.0.borrow().view, View::Item(1));
    assert!(d.back());
    let s = d.0.borrow();
    assert_eq!(s.view, View::Root);
    assert_eq!(s.rig.transition.as_ref().unwrap().duration, zoom::ZOOM_OUT, "out into the card");
}

/// As a stacked task's card in a transcript opens it: through the stack.
#[test]
fn opens_through_the_pages_on_the_way() {
    let d = drill(&[1, 7]);
    assert_eq!(d.0.borrow().view, View::Item(7));
    // Its card on node 1's page was never painted: a crossfade.
    assert!(d.back());
    assert_eq!(d.0.borrow().view, View::Item(1));
    assert_eq!(d.0.borrow().rig.transition.as_ref().unwrap().duration, zoom::CROSSFADE);
    // Node 1's card is in the graph: out into it.
    assert!(d.back());
    assert_eq!(d.0.borrow().view, View::Root);
    assert_eq!(d.0.borrow().rig.transition.as_ref().unwrap().duration, zoom::ZOOM_OUT);
    assert!(!d.back());
}

#[test]
fn a_card_on_a_page_drills_further_or_crossfades_unseen() {
    let d = drill(&[0]);
    // Node 1's card was never painted on node 0's page: a crossfade.
    d.open(1);
    assert_eq!(d.0.borrow().rig.transition.as_ref().unwrap().duration, zoom::CROSSFADE);
    assert!(d.back());
    // Painted: its page zooms out of it.
    d.0.borrow_mut().cards.insert(1, bounds(300., 250., 400., 60.));
    d.open(1);
    let s = d.0.borrow();
    let t = s.rig.transition.as_ref().unwrap();
    assert_eq!(t.duration, zoom::ZOOM_IN);
    let window = t.tween_from.unwrap().rect(s.frame());
    assert!((window.h - 60.).abs() < 1e-3, "as tall as the card: {window:?}");
    assert_eq!(s.back.len(), 2);
}

#[test]
fn a_list_root_is_a_page_whose_rows_drill() {
    let d = Drill::new(false, &[], EntityId::from(1u64));
    {
        let mut s = d.0.borrow_mut();
        s.body = bounds(0., 0., 800., 600.);
        let fit = s.fit(View::Root);
        assert_eq!(fit, Some(PAGE), "the list fills the body");
        s.rig.step(Instant::now(), fit);
        s.cards.insert(3, bounds(20., 100., 760., 40.));
    }
    d.open(3);
    let s = d.0.borrow();
    let t = s.rig.transition.as_ref().unwrap();
    assert_eq!((s.view, t.duration), (View::Item(3), zoom::ZOOM_IN));
    let window = t.tween_from.unwrap().rect(s.frame());
    assert!((window.h - 40.).abs() < 1e-3 && window.y > 99., "out of the row: {window:?}");
}

fn node(item: usize, from: Option<usize>) -> Node {
    Node {
        item,
        title: "".into(),
        kind: "".into(),
        detail: None,
        stats: None,
        state: NodeState::Done,
        parent: (item != 0).then_some(0),
        alert: None,
        stack: false,
        from,
    }
}

fn at(x: f32) -> Rect {
    Rect { x, y: 100., w: NODE_W, h: NODE_H }
}

#[test]
fn cards_glide_to_new_places_and_a_resumed_one_leaves_the_stack() {
    let d = Drill::new(true, &[], EntityId::from(1u64));
    let mut s = d.0.borrow_mut();
    let t0 = Instant::now();
    let layout = |xs: &[f32]| Layout { width: 1000., height: 300., nodes: xs.iter().map(|&x| at(x)).collect(), edges: Vec::new() };
    // The first layout places every card at once: main, the stack, one task.
    let (l, items) = (layout(&[400., 0., 300.]), [0, 9, 3]);
    assert!(!s.place(&[node(0, None), node(9, None), node(3, None)], (&l, &items), t0));
    assert_eq!((s.slides[&9].at(), s.slides[&9].born.is_none()), ((0., 100.), true));

    // Task 5 resumed out of the stack: no place yet, so it waits on the stack's card.
    let nodes = [node(0, None), node(9, None), node(3, None), node(5, Some(9))];
    assert!(!s.place(&nodes, (&l, &items), t0), "nothing to glide to yet");
    assert_eq!(s.slides[&5].at(), (0., 100.));
    // Its place comes: it glides there from the stack, the others move over.
    let (l, items) = (layout(&[400., 0., 300., 600.]), [0, 9, 3, 5]);
    let t1 = t0 + Duration::from_millis(16);
    assert!(s.place(&nodes, (&l, &items), t1));
    assert!(s.place(&nodes, (&l, &items), t1 + Duration::from_millis(16)));
    let x = s.slides[&5].x.value;
    assert!(x > 0. && x < 600., "on its way: {x}");
    let mut t = t1 + Duration::from_millis(32);
    while s.place(&nodes, (&l, &items), t) {
        t += Duration::from_millis(16);
    }
    assert_eq!(s.slides[&5].at(), (600., 100.));

    // A new task fades in where it lands; one gone leaves the graph.
    let nodes = [node(0, None), node(3, None), node(5, None), node(7, None)];
    let (l, items) = (layout(&[400., 300., 600., 900.]), [0, 3, 5, 7]);
    assert!(s.place(&nodes, (&l, &items), t));
    assert_eq!(s.slides[&7].at(), (900., 100.));
    assert!(s.slides[&7].alpha(t) < 1e-3);
    assert!(!s.slides.contains_key(&9));
    assert_eq!(s.slides[&7].alpha(t + motion::FADE_IN), 1.);
}

#[test]
fn lays_out_with_graphviz_when_installed() {
    let l = match layout(&TREE) {
        Err(LayoutError::NoDot) => return,
        other => other.unwrap(),
    };
    assert!(l.nodes[1].y > l.nodes[0].bottom() && l.nodes[3].y > l.nodes[2].bottom(), "children below parents");
    assert_eq!(l.edges.len(), 3);
}
