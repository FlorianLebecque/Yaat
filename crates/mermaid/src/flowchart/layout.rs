//! Lays a flowchart out with Graphviz, as the C4 viewer does: `dot -Tjson`
//! places the nodes (sized from their measured labels), the subgraph boxes
//! (`cluster_*`), the edge splines and their labels.
//!
//! Labels reach `dot` as empty HTML tables of the measured size, so it
//! leaves exactly the room the app's font needs instead of measuring with
//! its own fonts.

use std::{
    io::Write,
    process::{Command, Stdio},
};

use super::{Direction, End, Flowchart, LineStyle, Marker, Shape};
use crate::{Measure, Rect};

/// Room around a node's label, each side.
const PAD_X: f32 = 16.;
const PAD_Y: f32 = 10.;
/// Room around a subgraph's title, and between its box and what it holds.
const TITLE_PAD: f32 = 6.;
const CLUSTER_MARGIN: f32 = 16.;

#[derive(Clone, Debug, PartialEq)]
pub struct NodeBox {
    pub rect: Rect,
    pub shape: Shape,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubgraphBox {
    pub rect: Rect,
    pub title: String,
    /// The centre of the title, near the top of the box.
    pub title_at: Option<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EdgePath {
    /// A cubic Bézier spline: the start, then three points per segment.
    pub points: Vec<(f32, f32)>,
    /// Where the marker at each end reaches, past the spline's first and
    /// last points; `None` without a marker there.
    pub start_tip: Option<(f32, f32)>,
    pub end_tip: Option<(f32, f32)>,
    pub start: Marker,
    pub end: Marker,
    pub style: LineStyle,
    pub label: Option<String>,
    /// The centre of the label.
    pub label_at: Option<(f32, f32)>,
}

/// A flowchart's geometry, in points, origin top left, y down.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowLayout {
    pub width: f32,
    pub height: f32,
    /// One per chart node, same order.
    pub nodes: Vec<NodeBox>,
    /// One per subgraph, same order.
    pub subgraphs: Vec<SubgraphBox>,
    /// One per edge, same order.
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
            LayoutError::NoDot => write!(f, "Graphviz is not installed: `dot` is needed to lay flowcharts out"),
            LayoutError::Dot(e) => write!(f, "Graphviz failed: {e}"),
        }
    }
}

/// A node's size for a label of `label` size, in points. Beyond the
/// padding, each shape takes the room its outline needs to hold the label:
/// - stadium: `h / 2` more width for the round ends;
/// - subroutine: 16 more width for the inner side bars;
/// - cylinder: 16 more height for the top and bottom ellipses;
/// - circle: the label's diagonal; double circle: 10 more for the ring;
/// - rhombus: twice the label's height, and the width that keeps the label
///   inside the diagonal sides;
/// - hexagon and asymmetric: `h / 2` more width for the points or notch;
/// - parallelograms and trapezoids: `h / 3` more width on each side.
pub fn node_size(shape: Shape, label: (f32, f32)) -> (f32, f32) {
    let (tw, th) = label;
    let (w, h) = (tw + 2. * PAD_X, th + 2. * PAD_Y);
    match shape {
        Shape::Rect | Shape::Round => (w, h),
        Shape::Stadium => (w + h / 2., h),
        Shape::Subroutine => (w + 16., h),
        Shape::Cylinder => (w, h + 16.),
        Shape::Circle => {
            let d = tw.hypot(th) + 2. * PAD_Y;
            (d, d)
        }
        Shape::DoubleCircle => {
            let d = tw.hypot(th) + 2. * PAD_Y + 10.;
            (d, d)
        }
        Shape::Rhombus => {
            let h = 2. * th + 2. * PAD_Y;
            (tw / (1. - th / h) + 2. * PAD_X, h)
        }
        Shape::Hexagon | Shape::Asymmetric => (w + h / 2., h),
        Shape::Parallelogram | Shape::ParallelogramAlt | Shape::Trapezoid | Shape::TrapezoidAlt => (w + 2. * h / 3., h),
    }
}

/// Lays `chart` out by running `dot`, labels sized by `measure`.
pub fn layout(chart: &Flowchart, measure: Measure) -> Result<FlowLayout, LayoutError> {
    let sizes = Sizes::new(chart, measure);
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
        .write_all(to_dot(chart, &sizes).as_bytes())
        .map_err(|e| LayoutError::Dot(e.to_string()))?;
    let out = child.wait_with_output().map_err(|e| LayoutError::Dot(e.to_string()))?;
    if !out.status.success() {
        return Err(LayoutError::Dot(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    from_json(chart, &sizes, &String::from_utf8_lossy(&out.stdout)).map_err(LayoutError::Dot)
}

/// Every measured size the layout needs, once.
struct Sizes {
    nodes: Vec<(f32, f32)>,
    edge_labels: Vec<Option<(f32, f32)>>,
    titles: Vec<Option<(f32, f32)>>,
}

impl Sizes {
    fn new(chart: &Flowchart, measure: Measure) -> Self {
        let label = |l: &str| (!l.is_empty()).then(|| measure(l));
        Sizes {
            nodes: chart.nodes.iter().map(|n| node_size(n.shape, measure(&n.label))).collect(),
            edge_labels: chart.edges.iter().map(|e| e.label.as_deref().and_then(label)).collect(),
            titles: chart.subgraphs.iter().map(|s| label(&s.title)).collect(),
        }
    }
}

/// A label `dot` leaves `w` × `h` points for and does not draw.
fn blank_label((w, h): (f32, f32)) -> String {
    format!(
        "<<TABLE BORDER=\"0\" CELLPADDING=\"0\" CELLSPACING=\"0\"><TR><TD WIDTH=\"{}\" HEIGHT=\"{}\" FIXEDSIZE=\"TRUE\"></TD></TR></TABLE>>",
        w.ceil().max(1.),
        h.ceil().max(1.)
    )
}

/// The chart as a DOT graph: `n<i>` for node `i`, `cluster_<i>` for
/// subgraph `i`, holding an invisible anchor `a<i>` when an edge ends on it
/// or it would otherwise be empty, `e<k>` for edge ids.
fn to_dot(chart: &Flowchart, sizes: &Sizes) -> String {
    let rankdir = match chart.direction {
        Direction::TopBottom => "TB",
        Direction::BottomTop => "BT",
        Direction::LeftRight => "LR",
        Direction::RightLeft => "RL",
    };
    let mut out = String::from("digraph {\n");
    out.push_str(&format!("  graph [rankdir={rankdir} compound=true nodesep=0.6 ranksep=0.6 splines=spline]\n"));
    out.push_str("  node [label=\"\" fixedsize=true]\n");
    out.push_str("  edge [arrowsize=0.8]\n");

    let anchored: Vec<bool> = (0..chart.subgraphs.len())
        .map(|s| {
            let empty = chart.subgraphs[s].nodes.is_empty() && !chart.subgraphs.iter().any(|c| c.parent == Some(s));
            empty || chart.edges.iter().any(|e| e.from == End::Subgraph(s) || e.to == End::Subgraph(s))
        })
        .collect();
    let node = |i: usize, pad: &str, out: &mut String| {
        let (w, h) = sizes.nodes[i];
        let shape = match chart.nodes[i].shape {
            Shape::Circle | Shape::DoubleCircle => "ellipse",
            Shape::Rhombus => "diamond",
            _ => "rect",
        };
        out.push_str(&format!("{pad}n{i} [shape={shape} width={} height={}]\n", w / 72., h / 72.));
    };
    fn cluster(chart: &Flowchart, sizes: &Sizes, anchored: &[bool], s: usize, depth: usize, node: &dyn Fn(usize, &str, &mut String), out: &mut String) {
        let pad = "  ".repeat(depth);
        out.push_str(&format!("{pad}subgraph cluster_{s} {{\n"));
        out.push_str(&format!("{pad}  margin={CLUSTER_MARGIN}\n"));
        if let Some((w, h)) = sizes.titles[s] {
            out.push_str(&format!("{pad}  label={}\n", blank_label((w + 2. * TITLE_PAD, h + 2. * TITLE_PAD))));
        }
        if anchored[s] {
            out.push_str(&format!("{pad}  a{s} [shape=point style=invis width=0.01]\n"));
        }
        for &i in &chart.subgraphs[s].nodes {
            node(i, &format!("{pad}  "), out);
        }
        for c in (0..chart.subgraphs.len()).filter(|&c| chart.subgraphs[c].parent == Some(s)) {
            cluster(chart, sizes, anchored, c, depth + 1, node, out);
        }
        out.push_str(&format!("{pad}}}\n"));
    }
    for s in (0..chart.subgraphs.len()).filter(|&s| chart.subgraphs[s].parent.is_none()) {
        cluster(chart, sizes, &anchored, s, 1, &node, &mut out);
    }
    for i in 0..chart.nodes.len() {
        if !chart.subgraphs.iter().any(|s| s.nodes.contains(&i)) {
            node(i, "  ", &mut out);
        }
    }

    for (k, e) in chart.edges.iter().enumerate() {
        let mut attrs = vec![format!("id=\"e{k}\"")];
        let end = |end: End, clip: &str, attrs: &mut Vec<String>| match end {
            End::Node(i) => format!("n{i}"),
            End::Subgraph(s) => {
                attrs.push(format!("{clip}=cluster_{s}"));
                format!("a{s}")
            }
        };
        let from = end(e.from, "ltail", &mut attrs);
        let to = end(e.to, "lhead", &mut attrs);
        let dir = match (e.start != Marker::None, e.end != Marker::None) {
            (true, true) => "both",
            (true, false) => "back",
            (false, true) => "forward",
            (false, false) => "none",
        };
        attrs.push(format!("dir={dir} arrowtail=normal"));
        if e.length > 1 {
            attrs.push(format!("minlen={}", e.length));
        }
        if e.style == LineStyle::Invisible {
            attrs.push("style=invis".into());
        }
        if let Some(size) = sizes.edge_labels[k] {
            attrs.push(format!("label={}", blank_label(size)));
        }
        out.push_str(&format!("  {from} -> {to} [{}]\n", attrs.join(" ")));
    }
    out.push_str("}\n");
    out
}

fn numbers(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect()
}

/// Reads `dot -Tjson` output for `chart` (from `to_dot`).
fn from_json(chart: &Flowchart, sizes: &Sizes, json: &str) -> Result<FlowLayout, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("bad dot output: {e}"))?;
    let [_, _, width, height] = numbers(v["bb"].as_str().ok_or("no bounding box")?)[..] else {
        return Err("bad bounding box".into());
    };
    let flip = |x: f32, y: f32| (x, height - y);
    let point = |s: Option<&str>| match numbers(s.unwrap_or(""))[..] {
        [x, y] => Some(flip(x, y)),
        _ => None,
    };

    let mut nodes: Vec<NodeBox> = chart
        .nodes
        .iter()
        .map(|n| NodeBox { rect: Rect::default(), shape: n.shape, label: n.label.clone() })
        .collect();
    let mut subgraphs: Vec<SubgraphBox> = chart
        .subgraphs
        .iter()
        .map(|s| SubgraphBox { rect: Rect::default(), title: s.title.clone(), title_at: None })
        .collect();
    for o in v["objects"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let name = o["name"].as_str().unwrap_or("");
        if let Some(s) = name.strip_prefix("cluster_").and_then(|s| s.parse::<usize>().ok()).filter(|&s| s < subgraphs.len()) {
            if let [x0, y0, x1, y1] = numbers(o["bb"].as_str().unwrap_or(""))[..] {
                let (x, y) = flip(x0, y1);
                subgraphs[s].rect = Rect { x, y, w: x1 - x0, h: y1 - y0 };
            }
            if sizes.titles[s].is_some() {
                subgraphs[s].title_at = point(o["lp"].as_str());
            }
        } else if let Some(i) = name.strip_prefix('n').and_then(|i| i.parse::<usize>().ok()).filter(|&i| i < nodes.len())
            && let Some((cx, cy)) = point(o["pos"].as_str())
        {
            let (w, h) = sizes.nodes[i];
            nodes[i].rect = Rect { x: cx - w / 2., y: cy - h / 2., w, h };
        }
    }

    let mut edges: Vec<EdgePath> = chart
        .edges
        .iter()
        .map(|e| EdgePath {
            points: Vec::new(),
            start_tip: None,
            end_tip: None,
            start: e.start,
            end: e.end,
            style: e.style,
            label: e.label.clone(),
            label_at: None,
        })
        .collect();
    for e in v["edges"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let Some(path) = e["id"].as_str().and_then(|id| id.strip_prefix('e')).and_then(|k| k.parse::<usize>().ok()).and_then(|k| edges.get_mut(k)) else {
            continue;
        };
        // `pos` is `[s,x,y] [e,x,y] x,y x,y …`: the optional tips, then the spline.
        for part in e["pos"].as_str().unwrap_or("").split_whitespace() {
            let tip = point(Some(part.trim_start_matches(['e', 's', ','])));
            if part.starts_with("s,") {
                path.start_tip = tip;
            } else if part.starts_with("e,") {
                path.end_tip = tip;
            } else if let Some(p) = tip {
                path.points.push(p);
            }
        }
        if path.label.is_some() {
            path.label_at = point(e["lp"].as_str());
        }
    }
    Ok(FlowLayout { width, height, nodes, subgraphs, edges })
}

#[cfg(test)]
mod tests {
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
        let e = &l.edges[1];
        assert_eq!(e.points, [(100., 170.), (100., 200.), (100., 220.), (100., 230.)]);
        assert_eq!((e.start_tip, e.end_tip), (None, Some((100., 240.))));
        assert_eq!((e.label.as_deref(), e.label_at), (Some("yes"), Some((120., 210.))));
        let e = &l.edges[2];
        assert_eq!((e.start_tip, e.end_tip), (Some((90., 240.)), Some((90., 60.))));
        assert_eq!((e.start, e.end), (Marker::Arrow, Marker::Arrow));
        assert!(l.edges[0].points.is_empty());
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

        for (e, path) in chart(SHOPPING).edges.iter().zip(&l.edges) {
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
            assert_eq!(path.label.is_some(), path.label_at.is_some());
        }
        assert!(l.edges[5].start_tip.is_some() && l.edges[5].end_tip.is_some());
    }

    #[test]
    fn edges_to_subgraphs_end_on_their_box() {
        let Some(l) = lay("flowchart LR\n subgraph one\n a1 --> a2\n end\n subgraph two\n b1 --> b2\n end\n one --> two\n x --> two") else {
            return;
        };
        let two = l.subgraphs[1].rect;
        for e in &l.edges[2..] {
            let tip = e.end_tip.unwrap();
            assert!(to_outline(two, tip) <= 2., "{tip:?} on {two:?}");
        }
        let one = l.subgraphs[0].rect;
        assert!(to_outline(one, l.edges[2].points[0]) <= 2.);
    }

    #[test]
    fn every_direction_and_an_empty_subgraph() {
        for dir in ["TB", "BT", "LR", "RL"] {
            let Some(l) = lay(&format!("flowchart {dir}\n A --> B\n subgraph empty [Nothing here]\n end")) else { return };
            assert!(l.width > 0. && l.height > 0.);
            assert!(l.subgraphs[0].rect.w > 0., "{dir}: an empty subgraph still has a box");
        }
    }
}
