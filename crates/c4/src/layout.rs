//! Lays a computed view out with Graphviz: `dot -Tjson` places the nodes
//! (fixed size, like LikeC4's), the boxes around nested ones, the edge
//! splines and their labels. Coordinates come back in points, origin top
//! left, y down.

pub use yaat_graph::{EdgePath, LayoutError, Rect};
use yaat_graph::Graph;

use crate::{parse::Direction, view::ComputedView};

/// A leaf node's size, in points: LikeC4's default card.
pub const NODE_W: f32 = 320.;
pub const NODE_H: f32 = 180.;
/// Edge label lines wrap at this many characters.
pub const LABEL_WRAP: usize = 32;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// One per view node, same order.
    pub nodes: Vec<Rect>,
    /// One per view edge, same order.
    pub edges: Vec<EdgePath>,
}

/// Lays `view` out by running `dot`.
pub fn layout(view: &ComputedView) -> Result<Layout, LayoutError> {
    Ok(read(view, &yaat_graph::dot(&to_dot(view))?))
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

/// Reads `dot -Tjson` output for `view` (from `to_dot(view)`).
pub fn from_json(view: &ComputedView, json: &str) -> Result<Layout, String> {
    Ok(read(view, &Graph::from_json(json)?))
}

fn read(view: &ComputedView, g: &Graph) -> Layout {
    let nodes = (0..view.nodes.len())
        .map(|i| g.cluster(&format!("cluster_{i}")).or_else(|| g.node(&format!("n{i}"), NODE_W, NODE_H)).unwrap_or_default())
        .collect();
    let edges = (0..view.edges.len())
        .map(|k| match g.edge(&format!("e{k}")) {
            Some(path) => EdgePath { label: edge_label(view, k), ..path },
            None => EdgePath::default(),
        })
        .collect();
    Layout { width: g.width, height: g.height, nodes, edges }
}

#[cfg(test)]
mod tests;
