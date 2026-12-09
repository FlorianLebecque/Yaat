//! Lays a flowchart out with Graphviz, as the C4 viewer does: `dot -Tjson`
//! places the nodes (sized from their measured labels), the subgraph boxes
//! (`cluster_*`), the edge splines and their labels.
//!
//! Labels reach `dot` as empty HTML tables of the measured size, so it
//! leaves exactly the room the app's font needs instead of measuring with
//! its own fonts.

pub use yaat_graph::{EdgePath, LayoutError};
use yaat_graph::Graph;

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
pub struct FlowEdge {
    /// The spline; its tips are where the markers reach, `None` without a
    /// marker there; its label's lines, from `\n`.
    pub path: EdgePath,
    pub start: Marker,
    pub end: Marker,
    pub style: LineStyle,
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
    pub edges: Vec<FlowEdge>,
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
    Ok(read(chart, &sizes, &yaat_graph::dot(&to_dot(chart, &sizes))?))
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

/// Reads `dot -Tjson` output for `chart` (from `to_dot`).
#[cfg(test)]
fn from_json(chart: &Flowchart, sizes: &Sizes, json: &str) -> Result<FlowLayout, String> {
    Ok(read(chart, sizes, &Graph::from_json(json)?))
}

fn read(chart: &Flowchart, sizes: &Sizes, g: &Graph) -> FlowLayout {
    let nodes = chart
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (w, h) = sizes.nodes[i];
            NodeBox { rect: g.node(&format!("n{i}"), w, h).unwrap_or_default(), shape: n.shape, label: n.label.clone() }
        })
        .collect();
    let subgraphs = chart
        .subgraphs
        .iter()
        .enumerate()
        .map(|(s, sub)| {
            let name = format!("cluster_{s}");
            SubgraphBox {
                rect: g.cluster(&name).unwrap_or_default(),
                title: sub.title.clone(),
                title_at: sizes.titles[s].and_then(|_| g.label_at(&name)),
            }
        })
        .collect();
    let edges = chart
        .edges
        .iter()
        .enumerate()
        .map(|(k, e)| {
            let label: Vec<String> = e.label.iter().filter(|l| !l.is_empty()).flat_map(|l| l.split('\n')).map(str::to_string).collect();
            let mut path = g.edge(&format!("e{k}")).unwrap_or_default();
            if label.is_empty() {
                path.label_at = None;
            }
            FlowEdge { path: EdgePath { label, ..path }, start: e.start, end: e.end, style: e.style }
        })
        .collect();
    FlowLayout { width: g.width, height: g.height, nodes, subgraphs, edges }
}

#[cfg(test)]
mod tests;
