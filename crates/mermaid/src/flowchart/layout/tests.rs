use super::*;
use crate::flowchart::tests::chart;

/// 7 points per character, 16 per line.
fn fake(s: &str) -> (f32, f32) {
    let w = s.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * 7.;
    (w, s.lines().count().max(1) as f32 * 16.)
}

fn lay(src: &str) -> Option<FlowLayout> {
    match layout(&chart(src), &fake) {
        Err(LayoutError::NoDot) => None,
        other => Some(other.unwrap()),
    }
}

/// The distance from `p` to the outline of `r`, outside or in.
fn to_outline(r: Rect, (x, y): (f32, f32)) -> f32 {
    let dx = (r.x - x).max(x - r.right()).max(0.);
    let dy = (r.y - y).max(y - r.bottom()).max(0.);
    if dx > 0. || dy > 0. {
        dx.hypot(dy)
    } else {
        (x - r.x).min(r.right() - x).min(y - r.y).min(r.bottom() - y)
    }
}

#[test]
fn shapes_leave_room_for_their_labels() {
    let label = (100., 16.);
    let (w, h) = node_size(Shape::Rect, label);
    assert_eq!((w, h), (132., 36.));
    let (d, _) = node_size(Shape::Circle, label);
    assert!(d > 100.);
    // The label's corner lies inside the rhombus: |x|/(W/2) + |y|/(H/2) <= 1.
    let (rw, rh) = node_size(Shape::Rhombus, label);
    assert!(50. / (rw / 2.) + 8. / (rh / 2.) <= 1.);
    assert!(node_size(Shape::Stadium, label).0 > w);
    assert!(node_size(Shape::Cylinder, label).1 > h);
}

#[test]
fn dot_source() {
    let f = chart("flowchart LR\n subgraph one [One]\n a --> b\n end\n c <-->|go| one\n c -.- d\n c ---> b");
    let dot = to_dot(&f, &Sizes::new(&f, &fake));
    assert!(dot.contains("rankdir=LR"), "{dot}");
    assert!(dot.contains("subgraph cluster_0 {"), "{dot}");
    assert!(dot.contains("a0 [shape=point style=invis"), "{dot}");
    assert!(dot.contains("n2 -> a0 [id=\"e1\" lhead=cluster_0 dir=both arrowtail=normal label=<<TABLE"), "{dot}");
    assert!(dot.contains("n2 -> n3 [id=\"e2\" dir=none"), "{dot}");
    assert!(dot.contains("minlen=2"), "{dot}");
    // Nodes in a subgraph are declared inside it, before any edge.
    let a = dot.find("n0 [shape=rect").unwrap();
    assert!(a < dot.find("}").unwrap() && a > dot.find("cluster_0").unwrap());
}

#[test]
fn reads_dot_json() {
    let f = chart("flowchart TB\n subgraph s [Title]\n A --> B\n end\n B -->|yes| C\n C <--> A");
    let sizes = Sizes::new(&f, &fake);
    // Shaped like `dot -Tjson` output.
    let json = r#"{
          "bb": "0,0,200,300",
          "objects": [
            {"name": "cluster_0", "bb": "10,100,190,290", "lp": "100,280"},
            {"name": "n0", "pos": "100,250"},
            {"name": "n1", "pos": "100,150"},
            {"name": "n2", "pos": "100,40"}
          ],
          "edges": [
            {"id": "e1", "pos": "e,100,60 100,130 100,100 100,80 100,70", "lp": "120,90"},
            {"id": "e2", "pos": "s,90,60 e,90,240 90,70 90,100 90,200 90,230"}
          ]
        }"#;
    let l = from_json(&f, &sizes, json).unwrap();
    assert_eq!((l.width, l.height), (200., 300.));
    assert_eq!(l.subgraphs[0].rect, Rect { x: 10., y: 10., w: 180., h: 190. });
    assert_eq!(l.subgraphs[0].title_at, Some((100., 20.)));
    let (w, h) = sizes.nodes[0];
    assert_eq!(l.nodes[0].rect, Rect { x: 100. - w / 2., y: 50. - h / 2., w, h });
    let e = &l.edges[1].path;
    assert_eq!(e.points, [(100., 170.), (100., 200.), (100., 220.), (100., 230.)]);
    assert_eq!((e.start_tip, e.end_tip), (None, Some((100., 240.))));
    assert_eq!((e.label.as_slice(), e.label_at), (["yes".to_string()].as_slice(), Some((120., 210.))));
    let e = &l.edges[2];
    assert_eq!((e.path.start_tip, e.path.end_tip), (Some((90., 240.)), Some((90., 60.))));
    assert_eq!((e.start, e.end), (Marker::Arrow, Marker::Arrow));
    assert!(l.edges[0].path.points.is_empty());
}

/// From the Mermaid docs' flowchart page, with a subgraph and a
/// two-way link added.
const SHOPPING: &str = "flowchart TD
    A[Christmas] -->|Get money| B(Go shopping)
    B --> C{Let me think}
    C -->|One| D[Laptop]
    C -->|Two| E[iPhone]
    C -->|Three| F[fa:fa-car Car]
    subgraph s [Shop]
      D
      E
    end
    F <--> G((Circle))";

#[test]
fn lays_out_with_graphviz() {
    let Some(l) = lay(SHOPPING) else { return };
    let bounds = Rect { x: 0., y: 0., w: l.width, h: l.height };
    for n in &l.nodes {
        assert!(n.rect.w > 0. && bounds.contains(n.rect.x, n.rect.y) && bounds.contains(n.rect.right(), n.rect.bottom()), "{n:?}");
    }
    for (i, a) in l.nodes.iter().enumerate() {
        for b in &l.nodes[i + 1..] {
            let (a, b) = (a.rect, b.rect);
            assert!(a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y, "{a:?} overlaps {b:?}");
        }
    }
    let s = l.subgraphs[0].rect;
    for n in [3, 4] {
        let r = l.nodes[n].rect;
        assert!(s.contains(r.x, r.y) && s.contains(r.right(), r.bottom()), "node {n} inside its subgraph");
    }
    assert!(l.subgraphs[0].title_at.is_some_and(|(x, y)| s.contains(x, y)));

    for (e, path) in chart(SHOPPING).edges.iter().zip(l.edges.iter().map(|e| &e.path)) {
        let (End::Node(from), End::Node(to)) = (e.from, e.to) else { unreachable!() };
        assert!(path.points.len() >= 4 && (path.points.len() - 1) % 3 == 0, "{path:?}");
        let first = path.start_tip.unwrap_or(path.points[0]);
        let last = path.end_tip.unwrap_or(*path.points.last().unwrap());
        // Rhombi and circles are drawn inside their rect: allow for the gap.
        let slack = |i: usize| if l.nodes[i].shape == Shape::Rect { 2. } else { l.nodes[i].rect.h / 2. };
        assert!(to_outline(l.nodes[from].rect, first) <= slack(from), "edge leaves {from} at its outline: {path:?}");
        assert!(to_outline(l.nodes[to].rect, last) <= slack(to), "edge reaches {to} at its outline: {path:?}");
        if let Some((x, y)) = path.label_at {
            assert!(bounds.contains(x, y));
        }
        assert_eq!(!path.label.is_empty(), path.label_at.is_some());
    }
    assert!(l.edges[5].path.start_tip.is_some() && l.edges[5].path.end_tip.is_some());
}

#[test]
fn edges_to_subgraphs_end_on_their_box() {
    let Some(l) = lay("flowchart LR\n subgraph one\n a1 --> a2\n end\n subgraph two\n b1 --> b2\n end\n one --> two\n x --> two") else {
        return;
    };
    let two = l.subgraphs[1].rect;
    for e in &l.edges[2..] {
        let tip = e.path.end_tip.unwrap();
        assert!(to_outline(two, tip) <= 2., "{tip:?} on {two:?}");
    }
    let one = l.subgraphs[0].rect;
    assert!(to_outline(one, l.edges[2].path.points[0]) <= 2.);
}

#[test]
fn every_direction_and_an_empty_subgraph() {
    for dir in ["TB", "BT", "LR", "RL"] {
        let Some(l) = lay(&format!("flowchart {dir}\n A --> B\n subgraph empty [Nothing here]\n end")) else { return };
        assert!(l.width > 0. && l.height > 0.);
        assert!(l.subgraphs[0].rect.w > 0., "{dir}: an empty subgraph still has a box");
    }
}
