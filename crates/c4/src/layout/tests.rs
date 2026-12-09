use super::*;
use crate::{model::tests::{SAMPLE, model}, view::compute};

#[test]
fn labels_wrap_at_word_boundaries() {
    assert_eq!(wrap("REST :5000 — missions, features, vehicles and more"), ["REST :5000 — missions, features,", "vehicles and more"]);
    assert_eq!(wrap(""), Vec::<String>::new());
}

#[test]
fn dot_nests_clusters_and_routes_edges_to_anchors() {
    let m = model(&[SAMPLE]);
    let v = compute(&m, "cloud").unwrap();
    let dot = to_dot(&v);
    assert!(dot.contains("subgraph cluster_0 {"), "{dot}");
    assert!(dot.contains("label=\"CLOUD\""));
    assert!(dot.contains("n1 -> n2 [id=\"e0\" label=\"reads\"]"), "{dot}");
    assert!(dot.contains("n3 -> n1 [id=\"e1\" label=\"calls\"]"), "{dot}");

    let index = compute(&m, "index").unwrap();
    assert!(to_dot(&index).contains("rankdir=TB"));
}

#[test]
fn reads_dot_json() {
    let m = model(&[SAMPLE]);
    let v = compute(&m, "cloud").unwrap();
    // Shaped like `dot -Tjson` output.
    let json = r#"{
          "bb": "0,0,1000,800",
          "objects": [
            {"name": "cluster_0", "bb": "100,200,900,700"},
            {"name": "a0", "pos": "150,250"},
            {"name": "n1", "pos": "300,500"},
            {"name": "n2", "pos": "700,500"},
            {"name": "n3", "pos": "300,100"},
            {"name": "n4", "pos": "700,100"}
          ],
          "edges": [
            {"id": "e1", "pos": "e,300,590 300,190 300,300 300,400 300,580", "lp": "320,350"}
          ]
        }"#;
    let l = from_json(&v, json).unwrap();
    assert_eq!((l.width, l.height), (1000., 800.));
    assert_eq!(l.nodes[0], Rect { x: 100., y: 100., w: 800., h: 500. });
    assert_eq!(l.nodes[1], Rect { x: 300. - NODE_W / 2., y: 300. - NODE_H / 2., w: NODE_W, h: NODE_H });
    let e = &l.edges[1];
    assert_eq!(e.points, [(300., 610.), (300., 500.), (300., 400.), (300., 220.)]);
    assert_eq!(e.end_tip, Some((300., 210.)));
    assert_eq!(e.label_at, Some((320., 450.)));
    assert_eq!(e.label, ["calls"]);
}

#[test]
fn lays_out_with_graphviz_when_installed() {
    let m = model(&[SAMPLE]);
    let v = compute(&m, "cloud").unwrap();
    let l = match layout(&v) {
        Err(LayoutError::NoDot) => return,
        other => other.unwrap(),
    };
    let cloud = l.nodes[0];
    for child in [1, 2] {
        let r = l.nodes[child];
        assert!(cloud.contains(r.x, r.y) && cloud.contains(r.x + r.w, r.y + r.h), "child {child} inside its box");
    }
    assert!(l.nodes.iter().all(|r| r.w > 0. && r.x >= 0. && r.y >= 0.));
    assert!(l.edges.iter().all(|e| e.points.len() >= 4 && (e.points.len() - 1) % 3 == 0 && e.end_tip.is_some()));
}
