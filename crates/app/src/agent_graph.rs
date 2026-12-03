//! The agent graph: an agent session and its tasks (subagents, background
//! commands) as a tree, drawn in a modal over the window (Stele:
//! project/scroll/architecture/agent-task-graph). Laid out as a tree so
//! nested subagents fit when Claude Code allows them.

use std::{rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ElementId, FocusHandle, FontWeight, Hsla,
    PathBuilder, Pixels, Point, SharedString, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use scroll_ui::{
    Theme, motion,
    theme::{fonts, metrics, space},
};

const NODE_W: f32 = 220.;
const NODE_H: f32 = 74.;
const GAP_X: f32 = 24.;
const GAP_Y: f32 = 56.;
const PAD: f32 = 32.;
/// Stroke width of a parent-to-child edge.
const EDGE_W: f32 = 1.5;
/// How far a picked node's transcript slides in from.
const SIDE_SLIDE: f32 = 24.;
/// How far the panel rises as it opens.
const RISE: f32 = 16.;

#[derive(Clone, Copy, PartialEq)]
pub enum NodeState {
    Running,
    Idle,
    Done,
    Failed,
}

/// One node: the main agent (index 0, no parent) or a task.
pub struct Node {
    pub title: SharedString,
    /// "Subagent · Explore", "Background", "Claude · opus".
    pub kind: SharedString,
    /// What it does now, or how it ended.
    pub detail: Option<SharedString>,
    /// Tool uses, tokens.
    pub stats: Option<SharedString>,
    pub state: NodeState,
    /// Index of the node that started it; `None` for the main agent.
    pub parent: Option<usize>,
}

/// Each node's position, in node slots: column (may be fractional, a parent
/// centred over its children) and depth. Leaves take one column each, in order.
pub fn layout(parents: &[Option<usize>]) -> Vec<(f32, usize)> {
    let mut children = vec![Vec::new(); parents.len()];
    for (i, p) in parents.iter().enumerate() {
        if let Some(p) = *p
            && p < parents.len()
            && p != i
        {
            children[p].push(i);
        }
    }
    let mut out = vec![(0., 0); parents.len()];
    let mut next = 0.;
    // A node whose parent is missing is drawn as a root.
    let roots: Vec<usize> = (0..parents.len()).filter(|&i| parents[i].is_none_or(|p| p >= parents.len() || p == i)).collect();
    for r in roots {
        place(r, 0, &children, &mut next, &mut out);
    }
    out
}

fn place(n: usize, depth: usize, children: &[Vec<usize>], next: &mut f32, out: &mut [(f32, usize)]) {
    if children[n].is_empty() {
        out[n] = (*next, depth);
        *next += 1.;
        return;
    }
    for &c in &children[n] {
        place(c, depth + 1, children, next, out);
    }
    let first = out[children[n][0]].0;
    let last = out[*children[n].last().unwrap()].0;
    out[n] = ((first + last) / 2., depth);
}

fn origin((col, depth): (f32, usize)) -> Point<Pixels> {
    point(px(PAD + col * (NODE_W + GAP_X)), px(PAD + depth as f32 * (NODE_H + GAP_Y)))
}

/// The modal. `on_close` runs on a click outside the panel, on Escape and on ×.
/// `on_pick` gets the index of a clicked node; `side` is drawn beside the graph
/// (a node's transcript), if any. `selected` is outlined. It opens with
/// emphDecel; `closing` plays it out with emphAccel over `motion::CLOSE`.
pub fn modal(
    nodes: &[Node],
    selected: Option<usize>,
    closing: bool,
    side: Option<AnyElement>,
    focus: &FocusHandle,
    theme: Theme,
    on_close: Rc<dyn Fn(&mut Window, &mut App)>,
    on_pick: Rc<dyn Fn(usize, &mut Window, &mut App)>,
    window: &Window,
) -> AnyElement {
    let t = theme;
    let at = layout(&nodes.iter().map(|n| n.parent).collect::<Vec<_>>());
    let cols = at.iter().map(|a| a.0).fold(0., f32::max) + 1.;
    let depth = at.iter().map(|a| a.1).max().unwrap_or(0) + 1;
    let width = PAD * 2. + cols * NODE_W + (cols - 1.) * GAP_X;
    let height = PAD * 2. + depth as f32 * NODE_H + (depth - 1) as f32 * GAP_Y;

    // Edges: from a parent's bottom centre to its child's top centre.
    let edges: Vec<(Point<Pixels>, Point<Pixels>)> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            let p = n.parent.filter(|&p| p < nodes.len() && p != i)?;
            let from = origin(at[p]) + point(px(NODE_W / 2.), px(NODE_H));
            let to = origin(at[i]) + point(px(NODE_W / 2.), px(0.));
            Some((from, to))
        })
        .collect();
    let edge_color = t.hairline;
    let lines = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            for (from, to) in &edges {
                let (from, to) = (b.origin + *from, b.origin + *to);
                let mid = (from.y + to.y) / 2.;
                let mut p = PathBuilder::stroke(px(EDGE_W));
                p.move_to(from);
                p.cubic_bezier_to(to, point(from.x, mid), point(to.x, mid));
                if let Ok(p) = p.build() {
                    window.paint_path(p, edge_color);
                }
            }
        },
    )
    .absolute()
    .size_full();

    let cards = nodes.iter().enumerate().map(|(i, n)| {
        let o = origin(at[i]);
        let dot: Hsla = match n.state {
            NodeState::Running => t.accent,
            NodeState::Failed => t.warning,
            NodeState::Idle | NodeState::Done => t.text_faint,
        };
        let pick = on_pick.clone();
        div()
            .id(ElementId::NamedInteger("graph-node".into(), i as u64))
            .absolute()
            .left(o.x)
            .top(o.y)
            .w(px(NODE_W))
            .h(px(NODE_H))
            .flex()
            .flex_col()
            .gap(px(space::S2))
            .p(px(space::S10))
            .rounded(px(metrics::ROW_RADIUS))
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
                    .child({
                        let d = div().flex_none().size(px(metrics::DOT)).rounded_full().bg(dot);
                        if n.state == NodeState::Running {
                            d.with_animation(
                                ElementId::NamedInteger("graph-pulse".into(), i as u64),
                                Animation::new(Duration::from_millis(1200)).repeat(),
                                |d, p| d.opacity(0.35 + 0.65 * (1. - (p * std::f32::consts::TAU).cos()) / 2.),
                            )
                            .into_any_element()
                        } else {
                            d.into_any_element()
                        }
                    })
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

    let graph = div()
        .id("agent-graph")
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_scroll()
        .child(div().relative().w(px(width)).h(px(height)).child(lines).children(cards));

    let viewport = window.viewport_size();
    let close = on_close.clone();
    let close_key = on_close.clone();
    let panel = div()
        .id("agent-graph-panel")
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
        .rounded(px(metrics::ROW_RADIUS * 2.))
        .bg(t.glass_raised)
        .border_1()
        .border_color(t.hairline)
        .font_family(fonts::UI)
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
                .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).child("Agents"))
                .child(div().flex_1())
                .child(
                    div()
                        .id("agent-graph-close")
                        .px(px(space::S8))
                        .rounded(px(metrics::SMALL_RADIUS))
                        .cursor_pointer()
                        .text_color(t.text_muted)
                        .hover(|d| d.bg(t.card_hover).text_color(t.text))
                        .child("×")
                        .on_click(move |_, window, cx| close(window, cx)),
                ),
        )
        .child(div().flex_1().min_h_0().flex().child(graph).children(side.map(|s| {
            // A picked node's transcript slides in from the right, again for each pick.
            div().flex_1().min_w_0().h_full().border_l_1().border_color(t.hairline).child(s).with_animation(
                ElementId::NamedInteger("graph-side".into(), selected.unwrap_or(0) as u64),
                Animation::new(motion::OPEN).with_easing(motion::emph_decel()),
                |d, p| d.opacity(p).ml(px(SIDE_SLIDE * (1. - p))),
            )
        })))
        // Rises into place as the scrim fades in; sinks back as it closes.
        .with_animation(
            if closing { "agent-graph-panel-out" } else { "agent-graph-panel-in" },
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
                .id("agent-graph-scrim")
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
                    if closing { "agent-graph-out" } else { "agent-graph-in" },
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
    use super::layout;

    #[test]
    fn parents_centre_over_children() {
        // main → a, b, c; b → d, e (a nested subagent's own tasks).
        let at = layout(&[None, Some(0), Some(0), Some(0), Some(2), Some(2)]);
        assert_eq!(at[1], (0., 1));
        assert_eq!(at[4], (1., 2));
        assert_eq!(at[5], (2., 2));
        assert_eq!(at[2], (1.5, 1));
        assert_eq!(at[3], (3., 1));
        assert_eq!(at[0], (1.5, 0));
        // A lone agent, and a node whose parent is missing (drawn as a root).
        assert_eq!(layout(&[None]), [(0., 0)]);
        assert_eq!(layout(&[None, Some(9)]), [(0., 0), (1., 0)]);
    }
}
