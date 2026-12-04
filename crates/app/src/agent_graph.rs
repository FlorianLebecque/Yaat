//! The agent graph: an agent session and its subagents as a tree, drawn in a
//! modal over the window (Stele: project/scroll/architecture/agent-task-graph).
//! Laid out by Graphviz (`scroll-graph`), so nested subagents fit when Claude
//! Code allows them. The modal's shell also holds the background commands.

use std::{rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ElementId, FocusHandle, FontWeight, Hsla, Pixels, Point,
    SharedString, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use scroll_graph::{EdgePath, Graph, LayoutError, Rect};
use scroll_ui::{
    Theme,
    components::{ShadowSize, shadows},
    motion,
    theme::{fonts, metrics, space},
};

use crate::graph_paint::{self, Stroke};

const NODE_W: f32 = 220.;
const NODE_H: f32 = 74.;
/// Between cards side by side, and between ranks, in points.
const GAP_X: f32 = 24.;
const GAP_Y: f32 = 56.;
const PAD: f32 = 32.;
/// Stroke width of a parent-to-child edge.
const EDGE_W: f32 = 1.5;
/// How far a picked node's transcript slides in from.
const SIDE_SLIDE: f32 = 24.;
/// How far the panel rises as it opens.
const RISE: f32 = 16.;

/// Runs when a modal closes.
pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;
/// Gets what was picked in a modal: a node, a row.
pub type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq)]
pub enum NodeState {
    Running,
    Idle,
    Done,
    Failed,
}

impl NodeState {
    /// Its status dot's colour.
    pub fn color(self, t: Theme) -> Hsla {
        match self {
            NodeState::Running => t.accent,
            NodeState::Failed => t.warning,
            NodeState::Idle | NodeState::Done => t.text_faint,
        }
    }
}

/// One node: the main agent (index 0, no parent) or a subagent.
pub struct Node {
    pub title: SharedString,
    /// "Subagent · Explore", "Claude · opus".
    pub kind: SharedString,
    /// What it does now, or how it ended.
    pub detail: Option<SharedString>,
    /// Tool uses, tokens.
    pub stats: Option<SharedString>,
    pub state: NodeState,
    /// Index of the node that started it; `None` for the main agent.
    pub parent: Option<usize>,
}

/// Where Graphviz put the cards, in points, origin top left.
#[derive(Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// One per node, same order.
    pub nodes: Vec<Rect>,
    /// One per node with a parent.
    pub edges: Vec<EdgePath>,
}

/// A node's parent, when it is another node; `None` draws it as a root.
fn parent_of(parents: &[Option<usize>], i: usize) -> Option<usize> {
    parents[i].filter(|&p| p < parents.len() && p != i)
}

/// The tree as a DOT graph: `n<i>` for node `i`, fixed-size cards, `e<i>` for
/// the edge from node `i`'s parent.
pub fn to_dot(parents: &[Option<usize>]) -> String {
    let mut out = String::from("digraph {\n");
    out.push_str(&format!("  graph [rankdir=TB nodesep={} ranksep={} splines=spline]\n", GAP_X / 72., GAP_Y / 72.));
    out.push_str(&format!("  node [shape=rect fixedsize=true width={} height={} label=\"\"]\n", NODE_W / 72., NODE_H / 72.));
    out.push_str("  edge [dir=none]\n");
    for i in 0..parents.len() {
        out.push_str(&format!("  n{i}\n"));
    }
    for i in 0..parents.len() {
        if let Some(p) = parent_of(parents, i) {
            out.push_str(&format!("  n{p} -> n{i} [id=\"e{i}\"]\n"));
        }
    }
    out.push_str("}\n");
    out
}

/// Reads `dot` output for `to_dot(parents)`.
pub fn read(parents: &[Option<usize>], g: &Graph) -> Layout {
    Layout {
        width: g.width,
        height: g.height,
        nodes: (0..parents.len()).map(|i| g.node(&format!("n{i}"), NODE_W, NODE_H).unwrap_or_default()).collect(),
        edges: (0..parents.len()).filter(|&i| parent_of(parents, i).is_some()).filter_map(|i| g.edge(&format!("e{i}"))).collect(),
    }
}

/// Lays the tree out by running `dot`: slow, call it off the main thread.
pub fn layout(parents: &[Option<usize>]) -> Result<Layout, LayoutError> {
    Ok(read(parents, &scroll_graph::dot(&to_dot(parents))?))
}

/// The graph: cards where `layout` put them (a node it does not know yet is
/// left out until the next layout lands), or `note` when there is none.
/// `on_pick` gets the index of a clicked node; `selected` is outlined.
pub fn graph(
    nodes: &[Node],
    layout: Option<&Layout>,
    note: Option<&str>,
    selected: Option<usize>,
    theme: Theme,
    on_pick: OnPick,
) -> AnyElement {
    let t = theme;
    let Some(layout) = layout else {
        return div()
            .flex_1()
            .min_w_0()
            .p(px(metrics::GAP * 1.5))
            .text_color(t.text_faint)
            .children(note.map(str::to_string))
            .into_any_element();
    };
    let edges = layout.edges.clone();
    let edge_color = t.hairline;
    let lines = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let at = |x: f32, y: f32| b.origin + point(px(PAD + x), px(PAD + y));
            let stroke = Stroke { width: EDGE_W, color: edge_color, dash: None };
            for e in &edges {
                graph_paint::spline(&e.points, None, &stroke, &at, window);
            }
        },
    )
    .absolute()
    .size_full();

    let cards = nodes.iter().zip(&layout.nodes).enumerate().map(|(i, (n, r))| {
        let pick = on_pick.clone();
        div()
            .id(ElementId::NamedInteger("graph-node".into(), i as u64))
            .absolute()
            .left(px(PAD + r.x))
            .top(px(PAD + r.y))
            .w(px(r.w))
            .h(px(r.h))
            .flex()
            .flex_col()
            .gap(px(space::S2))
            .p(px(space::S10))
            .rounded(px(t.style.row_radius))
            .bg(t.card)
            .border_1()
            .border_color(if selected == Some(i) { t.accent_fill_strong } else { t.hairline })
            .cursor_pointer()
            .hover(|d| d.bg(t.card_hover))
            .text_size(px(fonts::CAPTION))
            .on_click(move |_, window, cx| pick(i, window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S6))
                    .child(status_dot(n.state.color(t), n.state == NodeState::Running, i as u64))
                    .child(div().text_color(t.text_faint).truncate().child(n.kind.clone())),
            )
            .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).truncate().child(n.title.clone()))
            .child(
                div()
                    .flex()
                    .gap(px(space::S6))
                    .text_color(t.text_muted)
                    .child(div().flex_1().min_w_0().truncate().child(n.detail.clone().unwrap_or_default()))
                    .children(n.stats.clone().map(|s| div().flex_none().text_color(t.text_faint).child(s))),
            )
    });

    div()
        .id("agent-graph")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_scroll()
        .child(div().relative().w(px(layout.width + 2. * PAD)).h(px(layout.height + 2. * PAD)).child(lines).children(cards))
        .into_any_element()
}

/// A status dot, pulsing while `running`; `key` tells pulses apart.
pub fn status_dot(color: Hsla, running: bool, key: u64) -> AnyElement {
    let d = div().flex_none().size(px(metrics::DOT)).rounded_full().bg(color);
    if running {
        d.with_animation(
            ElementId::NamedInteger("graph-pulse".into(), key),
            Animation::new(Duration::from_millis(1200)).repeat(),
            |d, p| d.opacity(0.35 + 0.65 * (1. - (p * std::f32::consts::TAU).cos()) / 2.),
        )
        .into_any_element()
    } else {
        d.into_any_element()
    }
}

/// A modal over the window titled `title`: `body`, and `side` beside it (what
/// was picked; `side_key` replays its slide-in for each pick). `on_close` runs
/// on a click outside the panel, on Escape and on ×. It opens with emphDecel;
/// `closing` plays it out with emphAccel over `motion::CLOSE`. `id` names its
/// elements.
#[allow(clippy::too_many_arguments)]
pub fn modal(
    id: &str,
    title: &str,
    body: AnyElement,
    side: Option<AnyElement>,
    side_key: u64,
    closing: bool,
    focus: &FocusHandle,
    theme: Theme,
    on_close: OnClose,
    window: &Window,
) -> AnyElement {
    let t = theme;
    let name = |part: &str| ElementId::from(SharedString::from(format!("{id}-{part}")));
    let viewport = window.viewport_size();
    let close = on_close.clone();
    let close_key = on_close.clone();
    let panel = div()
        .id(name("panel"))
        .track_focus(focus)
        .on_key_down(move |e, window, cx| {
            if e.keystroke.key == "escape" {
                close_key(window, cx);
                cx.stop_propagation();
            }
        })
        // Clicks inside stay inside.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .w(viewport.width * 0.85)
        .h(viewport.height * 0.8)
        .flex()
        .flex_col()
        .rounded(px(t.style.raised_radius))
        .bg(t.glass_raised)
        .border(px(t.style.border_width))
        .border_color(t.hairline)
        .shadow(shadows(&t, t.style.raised_shadow, ShadowSize::Raised))
        .font_family(t.style.font_ui)
        .text_size(px(fonts::BODY))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .px(px(metrics::GAP * 1.5))
                .py(px(space::S10))
                .border_b_1()
                .border_color(t.hairline)
                .child(
                    div()
                        .font_family(t.style.font_display)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.to_string()),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id(name("close"))
                        .px(px(space::S8))
                        .rounded(px(t.style.small_radius))
                        .cursor_pointer()
                        .text_color(t.text_muted)
                        .hover(|d| d.bg(t.card_hover).text_color(t.text))
                        .child("×")
                        .on_click(move |_, window, cx| close(window, cx)),
                ),
        )
        .child(div().flex_1().min_h_0().flex().child(body).children(side.map(|s| {
            // What was picked slides in from the right, again for each pick.
            div().flex_1().min_w_0().h_full().border_l_1().border_color(t.hairline).child(s).with_animation(
                ElementId::NamedInteger(SharedString::from(format!("{id}-side")), side_key),
                Animation::new(motion::OPEN).with_easing(motion::emph_decel()),
                |d, p| d.opacity(p).ml(px(SIDE_SLIDE * (1. - p))),
            )
        })))
        // Rises into place as the scrim fades in; sinks back as it closes.
        .with_animation(
            name(if closing { "panel-out" } else { "panel-in" }),
            Animation::new(if closing { motion::CLOSE } else { motion::OPEN })
                .with_easing(move |p| if closing { motion::emph_accel()(p) } else { motion::emph_decel()(p) }),
            move |d, p| {
                let shown = if closing { 1. - p } else { p };
                d.mt(px(RISE * (1. - shown)))
            },
        );

    deferred(
        anchored().position(Point::default()).child(
            div()
                .id(name("scrim"))
                .size_full()
                .w(viewport.width)
                .h(viewport.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(t.shadow)
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| on_close(window, cx))
                .child(panel)
                .with_animation(
                    name(if closing { "out" } else { "in" }),
                    Animation::new(if closing { motion::CLOSE } else { motion::OPEN })
                        .with_easing(move |p| if closing { motion::emph_accel()(p) } else { motion::emph_decel()(p) }),
                    move |d, p| d.opacity(if closing { 1. - p } else { p }),
                ),
        ),
    )
    .with_priority(2)
    .into_any_element()
}

#[cfg(test)]
mod tests {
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
        assert_eq!(l.edges[0].points[0], (250., 74.));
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
}
