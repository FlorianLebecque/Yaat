//! Graphviz for Yaat's diagrams (C4 views, Mermaid flowcharts, the agent
//! graph): runs `dot -Tjson` on a DOT source and reads back what it placed,
//! by object name and edge id. Coordinates come back in points, origin top
//! left, y down. `write` holds what every diagram's DOT shares. No GPUI.


pub mod write;
use std::{
    collections::HashMap,
    io::Write,
    process::{Command, Stdio},
};

use serde_json::Value;

/// In points, origin top left, y down.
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

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EdgePath {
    /// A cubic Bézier spline: the start, then three points per segment.
    pub points: Vec<(f32, f32)>,
    /// Where the arrowhead at each end reaches, past the spline's first and
    /// last points; `None` without one there.
    pub start_tip: Option<(f32, f32)>,
    pub end_tip: Option<(f32, f32)>,
    /// The label's lines and the centre of their block.
    pub label: Vec<String>,
    pub label_at: Option<(f32, f32)>,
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

/// Runs `dot -Tjson` on `src` and reads its output.
pub fn dot(src: &str) -> Result<Graph, LayoutError> {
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
    child.stdin.take().unwrap().write_all(src.as_bytes()).map_err(|e| LayoutError::Dot(e.to_string()))?;
    let out = child.wait_with_output().map_err(|e| LayoutError::Dot(e.to_string()))?;
    if !out.status.success() {
        return Err(LayoutError::Dot(String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    Graph::from_json(&String::from_utf8_lossy(&out.stdout)).map_err(LayoutError::Dot)
}

/// `dot -Tjson` output: its bounding box, objects by name, edges by id.
pub struct Graph {
    pub width: f32,
    pub height: f32,
    objects: HashMap<String, Value>,
    edges: HashMap<String, Value>,
}

fn numbers(s: &str) -> Vec<f32> {
    s.split(|c: char| c == ',' || c.is_whitespace()).filter_map(|x| x.parse().ok()).collect()
}

impl Graph {
    pub fn from_json(json: &str) -> Result<Graph, String> {
        let mut v: Value = serde_json::from_str(json).map_err(|e| format!("bad dot output: {e}"))?;
        let [_, _, width, height] = numbers(v["bb"].as_str().ok_or("no bounding box")?)[..] else {
            return Err("bad bounding box".into());
        };
        let by = |list: Value, key: &str| -> HashMap<String, Value> {
            let Value::Array(list) = list else { return HashMap::new() };
            list.into_iter().filter_map(|o| Some((o[key].as_str()?.to_string(), o))).collect()
        };
        Ok(Graph { width, height, objects: by(v["objects"].take(), "name"), edges: by(v["edges"].take(), "id") })
    }

    /// Graphviz's y goes up; ours goes down.
    fn point(&self, s: Option<&str>) -> Option<(f32, f32)> {
        match numbers(s?)[..] {
            [x, y] => Some((x, self.height - y)),
            _ => None,
        }
    }

    /// The box `dot` drew for object `name`: a cluster's.
    pub fn cluster(&self, name: &str) -> Option<Rect> {
        let [x0, y0, x1, y1] = numbers(self.objects.get(name)?["bb"].as_str()?)[..] else { return None };
        Some(Rect { x: x0, y: self.height - y1, w: x1 - x0, h: y1 - y0 })
    }

    /// A `w` × `h` box centred where `dot` placed node `name`.
    pub fn node(&self, name: &str, w: f32, h: f32) -> Option<Rect> {
        let (cx, cy) = self.point(self.objects.get(name)?["pos"].as_str())?;
        Some(Rect { x: cx - w / 2., y: cy - h / 2., w, h })
    }

    /// The centre of object `name`'s label (a cluster's title).
    pub fn label_at(&self, name: &str) -> Option<(f32, f32)> {
        self.point(self.objects.get(name)?["lp"].as_str())
    }

    /// Edge `id`'s spline, tips and label centre (its `label` left empty).
    pub fn edge(&self, id: &str) -> Option<EdgePath> {
        let e = self.edges.get(id)?;
        let mut path = EdgePath::default();
        // `pos` is `[s,x,y] [e,x,y] x,y x,y …`: the optional tips, then the spline.
        for part in e["pos"].as_str().unwrap_or("").split_whitespace() {
            let p = self.point(Some(part.trim_start_matches(['e', 's', ','])));
            if part.starts_with("s,") {
                path.start_tip = p;
            } else if part.starts_with("e,") {
                path.end_tip = p;
            } else if let Some(p) = p {
                path.points.push(p);
            }
        }
        path.label_at = self.point(e["lp"].as_str());
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_boxes_and_splines_flipped() {
        let g = Graph::from_json(
            r#"{
              "bb": "0,0,200,300",
              "objects": [
                {"name": "cluster_0", "bb": "10,100,190,290", "lp": "100,280"},
                {"name": "n0", "pos": "100,250"}
              ],
              "edges": [
                {"id": "e0", "pos": "s,90,60 e,100,60 100,130 100,100 100,80 100,70", "lp": "120,90"}
              ]
            }"#,
        )
        .unwrap();
        assert_eq!((g.width, g.height), (200., 300.));
        assert_eq!(g.cluster("cluster_0"), Some(Rect { x: 10., y: 10., w: 180., h: 190. }));
        assert_eq!(g.label_at("cluster_0"), Some((100., 20.)));
        assert_eq!(g.node("n0", 20., 10.), Some(Rect { x: 90., y: 45., w: 20., h: 10. }));
        assert_eq!(g.node("n9", 20., 10.), None);
        let e = g.edge("e0").unwrap();
        assert_eq!(e.points, [(100., 170.), (100., 200.), (100., 220.), (100., 230.)]);
        assert_eq!((e.start_tip, e.end_tip, e.label_at), (Some((90., 240.)), Some((100., 240.)), Some((120., 210.))));
        assert!(g.edge("e1").is_none());
        assert!(Graph::from_json("{}").is_err());
    }

    #[test]
    fn runs_dot_when_installed() {
        let g = match dot("digraph { a -> b [id=\"e0\"] }") {
            Err(LayoutError::NoDot) => return,
            other => other.unwrap(),
        };
        let (a, b) = (g.node("a", 10., 10.).unwrap(), g.node("b", 10., 10.).unwrap());
        assert!(a.y < b.y, "top to bottom, y down");
        assert!(g.edge("e0").is_some_and(|e| e.points.len() >= 4 && e.end_tip.is_some()));
    }
}
