//! Lays a computed view out with Graphviz: `dot -Tjson` places the nodes
//! (fixed size, like LikeC4's), the boxes around nested ones, the edge
//! splines and their labels. Coordinates come back in points, origin top
//! left, y down.

use std::{
    io::Write,
    process::{Command, Stdio},
};

use crate::{parse::Direction, view::ComputedView};

/// A leaf node's size, in points: LikeC4's default card.
pub const NODE_W: f32 = 320.;
pub const NODE_H: f32 = 180.;
/// Edge label lines wrap at this many characters.
pub const LABEL_WRAP: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgePath {
    /// A cubic Bézier spline: the start, then three points per segment.
    pub points: Vec<(f32, f32)>,
    /// The arrowhead's tip, past the spline's last point.
    pub tip: Option<(f32, f32)>,
    /// The label's lines and the centre of their block.
    pub label: Vec<String>,
    pub label_at: Option<(f32, f32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// One per view node, same order.
    pub nodes: Vec<Rect>,
    /// One per view edge, same order.
    pub edges: Vec<EdgePath>,
}

#[derive(Debug, PartialEq)]
pub enum LayoutError {
    /// `dot` is not installed (not on `PATH`).
    NoDot,
    Dot(String),
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayoutError::NoDot => write!(f, "Graphviz is not installed: `dot` is needed to lay diagrams out"),
            LayoutError::Dot(e) => write!(f, "Graphviz failed: {e}"),
        }
    }
}

/// Lays `view` out by running `dot`.
pub fn layout(view: &ComputedView) -> Result<Layout, LayoutError> {
    let mut child = Command::new("dot")
        .arg("-Tjson")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => LayoutError::NoDot,
            _ => LayoutError::Dot(e.to_string()),
        })?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(to_dot(view).as_bytes())
        .map_err(|e| LayoutError::Dot(e.to_string()))?;
    let out = child.wait_with_output().map_err(|e| LayoutError::Dot(e.to_string()))?;
    if !out.status.success() {
        return Err(LayoutError::Dot(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    from_json(view, &String::from_utf8_lossy(&out.stdout)).map_err(LayoutError::Dot)
}

/// Wraps an edge label into lines of at most `LABEL_WRAP` characters
/// (longer words stay whole).
pub fn wrap(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 1 + word.chars().count() <= LABEL_WRAP => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// An edge's label as drawn: `1. label` in a dynamic view.
pub fn edge_label(view: &ComputedView, edge: usize) -> Vec<String> {
    let e = &view.edges[edge];
    let text = match (e.step, &e.label) {
        (Some(n), Some(l)) => format!("{n}. {l}"),
        (Some(n), None) => format!("{n}."),
        (None, Some(l)) => l.clone(),
        (None, None) => String::new(),
    };
    wrap(&text)
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The view as a DOT graph: `n<i>` for a leaf node, `cluster_<i>` holding an
/// invisible anchor `a<i>` for a node with children, `e<k>` for edge ids.
pub fn to_dot(view: &ComputedView) -> String {
    let rankdir = match view.direction {
        Direction::TopBottom => "TB",
        Direction::BottomTop => "BT",
        Direction::LeftRight => "LR",
        Direction::RightLeft => "RL",
    };
    let mut out = String::new();
    out.push_str("digraph {\n");
    out.push_str(&format!(
        "  graph [rankdir={rankdir} compound=true nodesep=1.1 ranksep=1.25 splines=spline pad=0.3 fontname=\"sans-serif\" fontsize=13]\n"
    ));
    out.push_str(&format!(
        "  node [shape=rect fixedsize=true width={} height={} label=\"\"]\n",
        NODE_W / 72.,
        NODE_H / 72.
    ));
    out.push_str("  edge [fontname=\"sans-serif\" fontsize=14]\n");
    fn emit(view: &ComputedView, i: usize, depth: usize, out: &mut String) {
        let pad = "  ".repeat(depth);
        let node = &view.nodes[i];
        if node.children.is_empty() {
            out.push_str(&format!("{pad}n{i}\n"));
        } else {
            out.push_str(&format!("{pad}subgraph cluster_{i} {{\n"));
            out.push_str(&format!("{pad}  label={} margin=32\n", quote(&node.title.to_uppercase())));
            out.push_str(&format!("{pad}  a{i} [shape=point style=invis width=0.01 fixedsize=true]\n"));
            for &c in &node.children {
                emit(view, c, depth + 1, out);
            }
            out.push_str(&format!("{pad}}}\n"));
        }
    }
    for i in 0..view.nodes.len() {
        if view.nodes[i].parent.is_none() {
            emit(view, i, 1, &mut out);
        }
    }
    for (k, e) in view.edges.iter().enumerate() {
        let end = |n: usize| {
            if view.nodes[n].children.is_empty() { format!("n{n}") } else { format!("a{n}") }
        };
        let mut attrs = vec![format!("id=\"e{k}\"")];
        if !view.nodes[e.source].children.is_empty() {
            attrs.push(format!("ltail=cluster_{}", e.source));
        }
        if !view.nodes[e.target].children.is_empty() {
            attrs.push(format!("lhead=cluster_{}", e.target));
        }
        let label = edge_label(view, k);
        if !label.is_empty() {
            attrs.push(format!("label={}", quote(&label.join("\n"))));
        }
        out.push_str(&format!("  {} -> {} [{}]\n", end(e.source), end(e.target), attrs.join(" ")));
    }
    out.push_str("}\n");
    out
}

fn numbers(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect()
}

/// Reads `dot -Tjson` output for `view` (from `to_dot(view)`).
pub fn from_json(view: &ComputedView, json: &str) -> Result<Layout, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("bad dot output: {e}"))?;
    let bb = numbers(v["bb"].as_str().ok_or("no bounding box")?);
    let [_, _, width, height] = bb[..] else { return Err("bad bounding box".into()) };
    let flip = |x: f32, y: f32| (x, height - y);

    let mut nodes = vec![Rect::default(); view.nodes.len()];
    for o in v["objects"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let name = o["name"].as_str().unwrap_or("");
        if let Some(i) = name.strip_prefix("cluster_").and_then(|i| i.parse::<usize>().ok()) {
            if let ([x0, y0, x1, y1], Some(rect)) = (numbers(o["bb"].as_str().unwrap_or("")).as_slice(), nodes.get_mut(i)) {
                let (x0, y0, x1, y1) = (*x0, *y0, *x1, *y1);
                let (x, y) = flip(x0, y1);
                *rect = Rect { x, y, w: x1 - x0, h: y1 - y0 };
            }
        } else if let Some(i) = name.strip_prefix('n').and_then(|i| i.parse::<usize>().ok()) {
            if let ([cx, cy], Some(rect)) = (numbers(o["pos"].as_str().unwrap_or("")).as_slice(), nodes.get_mut(i)) {
                let (cx, cy) = flip(*cx, *cy);
                *rect = Rect { x: cx - NODE_W / 2., y: cy - NODE_H / 2., w: NODE_W, h: NODE_H };
            }
        }
    }

    let mut edges = vec![EdgePath::default(); view.edges.len()];
    for e in v["edges"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let Some(k) = e["id"].as_str().and_then(|id| id.strip_prefix('e')).and_then(|k| k.parse::<usize>().ok()) else {
            continue;
        };
        let Some(path) = edges.get_mut(k) else { continue };
        for part in e["pos"].as_str().unwrap_or("").split_whitespace() {
            let n = numbers(part.trim_start_matches(['e', 's', ',']));
            let [x, y] = n[..] else { continue };
            if part.starts_with("e,") {
                path.tip = Some(flip(x, y));
            } else if !part.starts_with("s,") {
                path.points.push(flip(x, y));
            }
        }
        if let [x, y] = numbers(e["lp"].as_str().unwrap_or(""))[..] {
            path.label_at = Some(flip(x, y));
        }
        path.label = edge_label(view, k);
    }
    Ok(Layout { width, height, nodes, edges })
}

#[cfg(test)]
mod tests {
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
        assert_eq!(e.tip, Some((300., 210.)));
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
        assert!(l.edges.iter().all(|e| e.points.len() >= 4 && (e.points.len() - 1) % 3 == 0 && e.tip.is_some()));
    }
}
