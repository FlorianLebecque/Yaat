//! The agent graph: an agent session and its subagents as a tree, drawn in a
//! modal over the window (Stele: project/scroll/architecture/agent-task-graph).
//! Laid out by Graphviz (`scroll-graph`), so nested subagents fit when Claude
//! Code allows them. A click on a node drills into it: the camera zooms into
//! its card while the node's transcript grows out of it to fill the modal,
//! and Back zooms out again, as in the C4 tab (`crate::zoom`). The modal's
//! shell also holds the background commands, whose rows drill into their
//! output the same way.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ElementId, EntityId, FocusHandle, FontWeight, Hsla,
    MouseButton, NavigationDirection, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Window, anchored, canvas,
    deferred, div, point, prelude::*, px,
};
use scroll_graph::{EdgePath, Graph, LayoutError, Rect};
use scroll_ui::{
    Theme,
    components::{ShadowSize, shadows},
    motion::{self, Glide},
    theme::{fonts, metrics, space},
};

use crate::{
    graph_paint::{self, Stroke},
    zoom::{self, Camera, Link, Rig},
};

const NODE_W: f32 = 220.;
const NODE_H: f32 = 74.;
/// Between cards side by side, and between ranks, in points.
const GAP_X: f32 = 24.;
const GAP_Y: f32 = 56.;
/// Stroke width of a parent-to-child edge, at zoom 1, and its bounds.
const EDGE_W: f32 = 1.5;
const EDGE_W_MIN: f32 = 0.75;
const EDGE_W_MAX: f32 = 3.;
/// Pixels one wheel line pans the graph; how much a pixel of ctrl-wheel zooms.
const SCROLL_LINE: f32 = 20.;
const ZOOM_PER_PX: f32 = 0.002;
/// A page's camera: its units are the body's pixels; at rest it fills the body.
const PAGE: Camera = Camera { zoom: 1., x: 0., y: 0. };
/// How far the panel rises as it opens.
const RISE: f32 = 16.;
/// Closer than this to its place, in points, a gliding card lands.
const NEAR: f32 = 0.05;
/// The cards a stack shows under its own.
const PILE: usize = 2;

/// Runs when a modal closes (or goes back).
pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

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
    /// What a click on it drills into (`View::Item`): kept while other
    /// nodes come and go, unlike its index.
    pub item: usize,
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
    /// After the stats, in the failure colour ("2 failed").
    pub alert: Option<SharedString>,
    /// Stands for several (finished tasks): drawn as a pile of cards.
    pub stack: bool,
    /// The card it comes out of when it joins the graph (a resumed subagent:
    /// the stack's); else it fades in where it lands.
    pub from: Option<usize>,
}

/// Where Graphviz put the cards, in points, origin top left.
#[derive(Debug, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    /// One per node, same order.
    pub nodes: Vec<Rect>,
    /// One per node with a parent.
    pub edges: Vec<Edge>,
}

/// An edge from node `from` to node `to`.
#[derive(Debug, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub path: EdgePath,
}

/// A layout, and the item of each node it placed: the nodes drawn find
/// their cards by item, so a layout under way leaves the others in place.
pub type Placed<'a> = (&'a Layout, &'a [usize]);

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
        edges: (0..parents.len())
            .filter_map(|i| Some(Edge { from: parent_of(parents, i)?, to: i, path: g.edge(&format!("e{i}"))? }))
            .collect(),
    }
}

/// Lays the tree out by running `dot`: slow, call it off the main thread.
pub fn layout(parents: &[Option<usize>]) -> Result<Layout, LayoutError> {
    Ok(read(parents, &scroll_graph::dot(&to_dot(parents))?))
}

/// What a drill-down shows: its root (the graph, the list of commands), or
/// one item's page (a node's transcript, a command's output).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum View {
    Root,
    Item(usize),
}

/// The view leaving during a switch.
struct Leaving {
    view: View,
    /// The item whose card joins the two views: a card of the view leaving
    /// on a drill-down, of the view arriving on Back. `None`: no card to go
    /// through; it stays at `at`.
    via: Option<usize>,
    at: Camera,
    /// Drawn over the view arriving: Back, where it shrinks into a card of it.
    above: bool,
}

/// Where a graph card is drawn: gliding to its place in the layout, as
/// panes glide to theirs.
#[derive(Clone, Copy, Debug)]
struct Slide {
    x: Glide,
    y: Glide,
    /// When it joined the graph, fading in; `None`: there from the start,
    /// or out of another card.
    born: Option<Instant>,
}

impl Slide {
    fn at(&self) -> (f32, f32) {
        (self.x.value, self.y.value)
    }

    fn rect(&self) -> Rect {
        Rect { x: self.x.value, y: self.y.value, w: NODE_W, h: NODE_H }
    }

    /// How strongly it shows, fading in once it joined.
    fn alpha(&self, now: Instant) -> f32 {
        self.born.map_or(1., |b| motion::emph_decel()(fade_progress(b, now)))
    }
}

/// Moves `g` a frame of `dt` seconds; true while it still moves. It lands
/// once a frame more would not show: on coordinates in the hundreds, a
/// 60 Hz step can round to nothing and `Glide::tick` would never stop.
fn glide(g: &mut Glide, dt: f32) -> bool {
    g.tick(dt, motion::GLIDE_TAU);
    if (g.target - g.value).abs() < NEAR {
        g.snap();
        return false;
    }
    true
}

/// How far a fade-in that started at `born` is (0 to 1).
fn fade_progress(born: Instant, now: Instant) -> f32 {
    (now.saturating_duration_since(born).as_secs_f32() / motion::FADE_IN.as_secs_f32()).min(1.)
}

/// What a switch draws along with the camera.
#[derive(Default)]
struct Swap {
    leaving: Option<Leaving>,
    /// The card Back shrinks into: its text waits until the page has gone.
    card: Option<usize>,
}

struct State {
    /// The view that draws the modal: notified when the drill-down moves.
    owner: EntityId,
    /// The root is the graph; else a page of its own.
    graph_root: bool,
    view: View,
    back: Vec<zoom::Back<View, usize>>,
    /// The current view's camera, and the switch under way.
    rig: Rig<Swap>,
    /// The modal's body, in the window, from its last paint: pages fill it.
    body: Bounds<Pixels>,
    /// Where each item's card was last painted on a page, in the window.
    cards: HashMap<usize, Bounds<Pixels>>,
    /// The graph's cards by item, and its size, from its last layout.
    graph: HashMap<usize, Rect>,
    size: (f32, f32),
    /// Where the graph's cards are drawn, by item, and the last frame they moved on.
    slides: HashMap<usize, Slide>,
    slid: Option<Instant>,
    /// The graph was panned or zoomed: it stops refitting as it grows.
    steered: bool,
}

impl State {
    /// The body, from its top left: what a page fills at rest.
    fn frame(&self) -> Rect {
        Rect { x: 0., y: 0., w: self.body.size.width.as_f32(), h: self.body.size.height.as_f32() }
    }

    /// The camera `view` rests at when nothing moved it; `None` while it
    /// cannot be placed (no body yet, no layout).
    fn fit(&self, view: View) -> Option<Camera> {
        let f = self.frame();
        if f.w <= 0. {
            return None;
        }
        match view {
            View::Root if self.graph_root => (self.size.0 > 0.).then(|| Camera::fit(self.size.0, self.size.1, f.w, f.h)),
            _ => Some(PAGE),
        }
    }

    /// How `item`'s page sits in its card in `outer`, when that card is known.
    fn link(&self, outer: View, item: usize) -> Option<Link> {
        let card = match outer {
            View::Root if self.graph_root => self.slides.get(&item).map(Slide::rect).or_else(|| self.graph.get(&item).copied()),
            _ => self.cards.get(&item).map(|b| Rect {
                x: (b.origin.x - self.body.origin.x).as_f32(),
                y: (b.origin.y - self.body.origin.y).as_f32(),
                w: b.size.width.as_f32(),
                h: b.size.height.as_f32(),
            }),
        };
        card.filter(|c| c.w > 0. && c.h > 0.).map(|c| Link::card(c, self.frame()))
    }

    /// Moves the graph's cards a frame toward their places in `placed`: a
    /// card new to the graph comes out of its `from` card, or fades in where
    /// it lands; the first layout places them all at once. Returns true
    /// while any still moves.
    fn place(&mut self, nodes: &[Node], placed: Placed, now: Instant) -> bool {
        let (layout, items) = placed;
        let dt = self.slid.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
        let first = self.slides.is_empty();
        let old = std::mem::take(&mut self.slides);
        let mut moving = false;
        for n in nodes {
            let target = items.iter().position(|&i| i == n.item).map(|k| (layout.nodes[k].x, layout.nodes[k].y));
            let from = n.from.and_then(|f| old.get(&f).or(self.slides.get(&f))).map(Slide::at).filter(|_| !first);
            let mut slide = match (old.get(&n.item).copied(), target, from) {
                (Some(mut s), Some((x, y)), _) => {
                    s.x.target = x;
                    s.y.target = y;
                    s
                }
                (Some(s), None, _) => s,
                // Out of its card, which it waits on until it has a place.
                (None, to, Some((fx, fy))) => {
                    let (x, y) = to.unwrap_or((fx, fy));
                    Slide { x: Glide::from_to(fx, x), y: Glide::from_to(fy, y), born: None }
                }
                (None, Some((x, y)), None) => Slide { x: Glide::new(x), y: Glide::new(y), born: (!first).then_some(now) },
                (None, None, None) => continue,
            };
            moving |= glide(&mut slide.x, dt) | glide(&mut slide.y, dt);
            moving |= slide.born.is_some_and(|b| fade_progress(b, now) < 1.);
            self.slides.insert(n.item, slide);
        }
        self.slid = moving.then_some(now);
        moving
    }

    /// The camera of the view leaving, locked to the current one (`cam`)
    /// through their card.
    fn leaving_at(&self, l: &Leaving, cam: Camera) -> Camera {
        match (l.via, l.above) {
            (Some(i), true) => self.link(self.view, i).map_or(l.at, |k| k.inner(cam)),
            (Some(i), false) => self.link(l.view, i).map_or(l.at, |k| k.outer(cam)),
            (None, _) => l.at,
        }
    }
}

/// A modal's drill-down: the view on screen, the way back, and the camera
/// zooming between them. Shared with the modal's elements, which move it.
#[derive(Clone)]
pub struct Drill(Rc<RefCell<State>>);

impl Drill {
    /// Opens on the root (the graph when `graph_root`, else a page), or on
    /// the page of the last item of `at`, each one's card on the page
    /// before it, the root's first: Back goes through them. `owner`: the
    /// view that draws the modal.
    pub fn new(graph_root: bool, at: &[usize], owner: EntityId) -> Self {
        let mut back = Vec::new();
        let mut view = View::Root;
        for &i in at {
            back.push(zoom::Back { view, camera: None, via: Some(i) });
            view = View::Item(i);
        }
        Self(Rc::new(RefCell::new(State {
            owner,
            graph_root,
            view,
            back,
            rig: Rig::default(),
            body: Bounds::default(),
            cards: HashMap::new(),
            graph: HashMap::new(),
            size: (0., 0.),
            slides: HashMap::new(),
            slid: None,
            steered: false,
        })))
    }

    /// Zooms into `item`'s card, its page growing out of it; without a card
    /// to go through, crossfades.
    pub fn open(&self, item: usize) {
        let mut s = self.0.borrow_mut();
        let from = s.view;
        if from == View::Item(item) {
            return;
        }
        let camera = s.rig.target;
        s.back.push(zoom::Back { view: from, camera, via: Some(item) });
        s.view = View::Item(item);
        let Some(cam) = s.rig.cam else {
            s.rig.reset();
            return;
        };
        let (start, duration, via) = match s.link(from, item) {
            Some(link) => (Some(link.inner(cam)), zoom::ZOOM_IN, Some(item)),
            None => (None, zoom::CROSSFADE, None),
        };
        let leaving = Leaving { view: from, via, at: cam, above: false };
        s.rig.start(start, PAGE, duration, Swap { leaving: Some(leaving), card: None }, Instant::now());
    }

    /// Zooms out to the view the current one was opened from, the page
    /// shrinking back into its card. False when there is none.
    pub fn back(&self) -> bool {
        let mut s = self.0.borrow_mut();
        let Some(b) = s.back.pop() else { return false };
        let old = s.view;
        s.view = b.view;
        let (Some(cam), Some(to)) = (s.rig.cam, b.camera.or_else(|| s.fit(b.view))) else {
            s.rig.reset();
            return true;
        };
        let link = b.via.and_then(|i| s.link(b.view, i).map(|l| (i, l)));
        let (start, duration, via) = match link {
            Some((i, l)) => (Some(l.outer(cam)), zoom::ZOOM_OUT, Some(i)),
            None => (None, zoom::CROSSFADE, None),
        };
        let leaving = Leaving { view: old, via, at: cam, above: via.is_some() };
        s.rig.start(start, to, duration, Swap { leaving: Some(leaving), card: via }, Instant::now());
        true
    }

    /// A child of `item`'s card on a page: records where the card is, so
    /// the item's page grows out of it.
    pub fn card(&self, item: usize) -> AnyElement {
        let state = self.0.clone();
        canvas(
            move |b, _, _| {
                state.borrow_mut().cards.insert(item, b);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
        .into_any_element()
    }

    /// Advances the drill-down by a frame. `graph`: its nodes and layout,
    /// when there is one. Returns the views on screen: the current one, then
    /// the one leaving, if any; the caller renders their pages.
    pub fn step(&self, graph: Option<(&[Node], Placed)>, window: &Window) -> (View, Option<View>) {
        let mut s = self.0.borrow_mut();
        let now = Instant::now();
        if let Some((nodes, (l, items))) = graph {
            // A graph that grows while nobody moved it refits.
            if s.size != (l.width, l.height) && !s.steered && s.view == View::Root {
                s.rig.target = None;
            }
            s.graph = items.iter().copied().zip(l.nodes.iter().copied()).collect();
            s.size = (l.width, l.height);
            if s.place(nodes, (l, items), now) {
                window.request_animation_frame();
            }
        }
        let fit = s.fit(s.view);
        if s.rig.step(now, fit) {
            window.request_animation_frame();
        }
        (s.view, s.rig.transition.as_ref().and_then(|t| t.with.leaving.as_ref()).map(|l| l.view))
    }

    fn notify(&self, cx: &mut App) {
        let owner = self.0.borrow().owner;
        cx.notify(owner);
    }

    /// The wheel pans the graph; with ctrl, it zooms about the cursor.
    fn on_scroll(&self, e: &ScrollEvent, cx: &mut App) {
        let moved = {
            let mut s = self.0.borrow_mut();
            if s.view != View::Root || !s.graph_root {
                return;
            }
            let delta = e.delta.pixel_delta(px(SCROLL_LINE));
            let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
            let smooth = matches!(e.delta, ScrollDelta::Pixels(_));
            let moved = if e.modifiers.control || e.modifiers.platform {
                let (ax, ay) = ((e.position.x - s.body.origin.x).as_f32(), (e.position.y - s.body.origin.y).as_f32());
                s.rig.zoom_by((dy * ZOOM_PER_PX).exp(), ax, ay, smooth)
            } else {
                s.rig.pan(dx, dy, smooth)
            };
            s.steered |= moved;
            moved
        };
        if moved {
            self.notify(cx);
        }
    }
}

/// The graph under `cam`, over the modal's body: edges, then a card per node
/// `slides` places (one it does not yet waits for the next layout).
/// `alpha` scales it all; `text`: one card (by item) whose text shows at its
/// own strength (0 to 1). A click on a card drills into it when `interactive`.
#[allow(clippy::too_many_arguments)]
fn graph_layer(
    nodes: &[Node],
    placed: Placed,
    slides: &HashMap<usize, Slide>,
    cam: Camera,
    alpha: f32,
    text: Option<(usize, f32)>,
    interactive: bool,
    drill: &Drill,
    theme: Theme,
) -> Vec<AnyElement> {
    let t = theme;
    let z = cam.zoom;
    let now = Instant::now();
    let (layout, items) = placed;
    // How far node `k`'s card is from its place, when it is drawn.
    let off = |k: usize| {
        let item = *items.get(k)?;
        let s = slides.get(&item).filter(|_| nodes.iter().any(|n| n.item == item))?;
        let r = layout.nodes[k];
        Some((s.x.value - r.x, s.y.value - r.y))
    };
    // Only between cards drawn; each end follows its card while it glides.
    let edges: Vec<Vec<(f32, f32)>> = layout
        .edges
        .iter()
        .filter_map(|e| {
            let ((ax, ay), (bx, by)) = (off(e.from)?, off(e.to)?);
            let last = e.path.points.len().saturating_sub(1).max(1) as f32;
            let points = e.path.points.iter().enumerate().map(|(j, &(x, y))| {
                let f = j as f32 / last;
                (x + ax + (bx - ax) * f, y + ay + (by - ay) * f)
            });
            Some(points.collect())
        })
        .collect();
    let edge_color = Hsla { a: t.hairline.a * alpha, ..t.hairline };
    let lines = canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, _, window, _| {
            let at = |x: f32, y: f32| {
                let (x, y) = cam.point(x, y);
                b.origin + point(px(x), px(y))
            };
            let stroke = Stroke { width: (EDGE_W * z).clamp(EDGE_W_MIN, EDGE_W_MAX), color: edge_color, dash: None };
            for points in &edges {
                graph_paint::spline(points, None, &stroke, &at, window);
            }
        },
    )
    .absolute()
    .size_full()
    .into_any_element();

    let cards = nodes.iter().filter_map(|n| Some((n.item, n, slides.get(&n.item)?))).flat_map(|(i, n, slide)| {
        let r = cam.rect(slide.rect());
        let alpha = alpha * slide.alpha(now);
        let strength = match text {
            Some((c, s)) if c == i => s,
            _ => 1.,
        };
        // A stack shows the edges of the cards under it.
        let sheets = (1..=PILE).rev().filter(|_| n.stack).map(move |k| {
            let off = k as f32 * space::S4 * z;
            card_frame(div(), z, t)
                .absolute()
                .left(px(r.x + off))
                .top(px(r.y + off))
                .w(px(r.w))
                .h(px(r.h))
                .opacity(alpha)
                .into_any_element()
        });
        let card = card_frame(div().id(ElementId::NamedInteger("graph-node".into(), i as u64)), z, t)
            .absolute()
            .left(px(r.x))
            .top(px(r.y))
            .w(px(r.w))
            .h(px(r.h))
            .opacity(alpha)
            .child(card_face(n, z, t).opacity(strength));
        let card = if interactive {
            let drill = drill.clone();
            card.cursor_pointer()
                .hover(|d| d.bg(t.card_hover))
                .on_click(move |_, _, cx| {
                    drill.open(i);
                    drill.notify(cx);
                })
                .into_any_element()
        } else {
            card.into_any_element()
        };
        sheets.chain(std::iter::once(card)).collect::<Vec<_>>()
    });
    std::iter::once(lines).chain(cards).collect()
}

/// A card's frame, at `z` times its size.
fn card_frame<E: Styled>(e: E, z: f32, theme: Theme) -> E {
    e.p(px(space::S10 * z))
        .rounded(px(theme.style.row_radius * z))
        .bg(theme.card)
        .border_1()
        .border_color(theme.hairline)
        .overflow_hidden()
        .text_size(px(fonts::CAPTION * z))
}

/// What a node's card shows, at `z` times its size: its state and kind,
/// its title, then what it does or how it ended, its stats and its alert.
fn card_face(n: &Node, z: f32, theme: Theme) -> gpui::Div {
    let t = theme;
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(space::S2 * z))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(space::S6 * z))
                .child(dot(n.state.color(t), n.state == NodeState::Running, n.item as u64, metrics::DOT * z))
                .child(div().text_color(t.text_faint).truncate().child(n.kind.clone())),
        )
        .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).truncate().child(n.title.clone()))
        .child(
            div()
                .flex()
                .gap(px(space::S6 * z))
                .text_color(t.text_muted)
                .child(div().flex_1().min_w_0().truncate().child(n.detail.clone().unwrap_or_default()))
                .children(n.stats.clone().map(|s| div().flex_none().text_color(t.text_faint).child(s)))
                .children(n.alert.clone().map(|s| div().flex_none().text_color(NodeState::Failed.color(t)).child(s))),
        )
}

/// Node `n`'s card on a page, as in the graph at zoom 1: a click drills
/// into it, its page growing out of the card.
pub fn page_card(n: &Node, drill: &Drill, theme: Theme) -> AnyElement {
    let t = theme;
    let (open, item) = (drill.clone(), n.item);
    card_frame(div().id(ElementId::NamedInteger("page-card".into(), item as u64)), 1., t)
        .relative()
        .flex_none()
        .w(px(NODE_W))
        .h(px(NODE_H))
        .cursor_pointer()
        .hover(|d| d.bg(t.card_hover))
        .on_click(move |_, _, cx| {
            open.open(item);
            open.notify(cx);
        })
        .child(drill.card(item))
        .child(card_face(n, 1., t))
        .into_any_element()
}

/// A page under `cam`: a window, where the camera puts the body's frame,
/// onto the page laid out at full size where it rests. It grows out of a
/// card and shrinks back into one without its text reflowing.
fn page_window(page: AnyElement, cam: Camera, frame: Rect, alpha: f32, theme: Theme) -> AnyElement {
    let t = theme;
    let r = cam.rect(frame);
    // Smaller than the body: a card, with the card's edge.
    let inside = r.x > 0.5 || r.y > 0.5 || r.right() < frame.w - 0.5 || r.bottom() < frame.h - 0.5;
    div()
        .absolute()
        .left(px(r.x))
        .top(px(r.y))
        .w(px(r.w))
        .h(px(r.h))
        .overflow_hidden()
        .bg(t.glass_raised)
        .opacity(alpha)
        .when(inside, |d| d.rounded(px(t.style.row_radius)).border_1().border_color(t.hairline))
        .child(div().absolute().left(px(-r.x)).top(px(-r.y)).w(px(frame.w)).h(px(frame.h)).child(page))
        .into_any_element()
}

/// What a drill-down opens on.
pub enum Root<'a> {
    /// The graph of `nodes`, laid out by `layout` (`note` while there is none).
    Graph { nodes: &'a [Node], layout: Option<Placed<'a>>, note: Option<&'a str> },
    /// A page of its own (a list), whose cards `Drill::card` records.
    Page(AnyElement),
}

/// The modal's body for `drill`: the current view, and the one leaving
/// during a switch, under the camera. `pages`: each item page on screen.
fn drill_body(drill: &Drill, root: Root, pages: Vec<(usize, AnyElement)>, theme: Theme) -> AnyElement {
    let t = theme;
    let state = drill.0.clone();
    let measure = canvas(
        move |b, window, _| {
            let mut s = state.borrow_mut();
            if s.body != b {
                s.body = b;
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let scroll = drill.clone();
    let body = div()
        .id("drill-body")
        .flex_1()
        .min_h_0()
        .relative()
        .overflow_hidden()
        .on_scroll(move |e, _, cx| scroll.on_scroll(e, cx))
        .child(measure);
    let (graph, mut root_page) = match root {
        Root::Graph { nodes, layout, note } => (Some((nodes, layout, note)), None),
        Root::Page(page) => (None, Some(page)),
    };
    let note = |note: Option<&str>| {
        div().p(px(metrics::GAP * 1.5)).text_color(t.text_faint).children(note.map(str::to_string)).into_any_element()
    };
    let s = drill.0.borrow();
    let Some(cam) = s.rig.cam else {
        return body.children(graph.map(|(_, _, n)| note(n))).into_any_element();
    };
    let mut pages: HashMap<usize, AnyElement> = pages.into_iter().collect();
    let frame = s.frame();
    let mut layer = |view: View, cam: Camera, alpha: f32, text: Option<(usize, f32)>, interactive: bool| {
        let page = match (view, graph) {
            (View::Root, Some((nodes, Some(l), _))) => {
                return graph_layer(nodes, l, &s.slides, cam, alpha, text, interactive, drill, t);
            }
            (View::Root, Some((_, None, n))) => return vec![note(n)],
            (View::Root, None) => root_page.take(),
            (View::Item(i), _) => pages.remove(&i),
        };
        page.map(|page| page_window(page, cam, frame, alpha, t)).into_iter().collect()
    };
    let p = s.rig.progress(Instant::now());
    let swap = s.rig.transition.as_ref().map(|t| &t.with);
    // The view arriving fades in as it settles; the one leaving is gone by
    // 60 %, and the card Back shrinks into gets its text back after that.
    let card = swap.and_then(|w| w.card).map(|i| (i, zoom::after_out(p)));
    let current = layer(s.view, cam, zoom::fade_in(p), card, true);
    let leaving = swap.and_then(|w| w.leaving.as_ref()).map(|l| {
        // A drill-down hides the text of the card it zooms into.
        let hide = l.via.filter(|_| !l.above).map(|i| (i, 0.));
        (l.above, layer(l.view, s.leaving_at(l, cam), zoom::fade_out(p), hide, false))
    });
    let layers = match leaving {
        Some((true, old)) => current.into_iter().chain(old).collect::<Vec<_>>(),
        Some((false, old)) => old.into_iter().chain(current).collect(),
        None => current,
    };
    body.children(layers).into_any_element()
}

/// A status dot, pulsing while `running`; `key` tells pulses apart.
pub fn status_dot(color: Hsla, running: bool, key: u64) -> AnyElement {
    dot(color, running, key, metrics::DOT)
}

/// A status dot `size` across.
fn dot(color: Hsla, running: bool, key: u64, size: f32) -> AnyElement {
    let d = div().flex_none().size(px(size)).rounded_full().bg(color);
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

/// A modal titled `title` that drills down (`drill`) from `root`: a click
/// on a card zooms into it while the item's page grows out of the card to
/// fill the modal, and Back (‹ Back, Escape, the mouse's back button) zooms
/// out into the card. `pages`: the page of each item `Drill::step` returned;
/// `crumb` follows the title while one shows. The rest as `shell`.
#[allow(clippy::too_many_arguments)]
pub fn modal(
    id: &str,
    title: &str,
    crumb: Option<SharedString>,
    drill: &Drill,
    root: Root,
    pages: Vec<(usize, AnyElement)>,
    closing: bool,
    focus: &FocusHandle,
    theme: Theme,
    on_close: OnClose,
    window: &Window,
) -> AnyElement {
    let on_back = (!drill.0.borrow().back.is_empty()).then(|| {
        let drill = drill.clone();
        Rc::new(move |_: &mut Window, cx: &mut App| {
            if drill.back() {
                drill.notify(cx);
            }
        }) as OnClose
    });
    let body = drill_body(drill, root, pages, theme);
    shell(id, title, crumb, body, on_back, closing, focus, theme, on_close, window)
}

/// A modal's frame over the window: a scrim, and a panel with a header
/// (‹ Back when `on_back` is given, `title`, then `crumb`) over `content`.
/// `on_back` runs on ‹ Back, Escape and the mouse's back button; `on_close`
/// on a click outside the panel, on ×, and on Escape when there is no way
/// back. It opens with emphDecel; `closing` plays it out with emphAccel over
/// `motion::CLOSE`. `id` names its elements.
#[allow(clippy::too_many_arguments)]
fn shell(
    id: &str,
    title: &str,
    crumb: Option<SharedString>,
    content: AnyElement,
    on_back: Option<OnClose>,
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
    let escape = on_back.clone().unwrap_or_else(|| on_close.clone());
    let back_button = on_back.clone().map(|back| {
        div()
            .id(name("back"))
            .px(px(space::S8))
            .rounded(px(t.style.small_radius))
            .cursor_pointer()
            .font_family(t.style.font_label)
            .text_color(t.text_muted)
            .hover(|d| d.bg(t.card_hover).text_color(t.text))
            .child(t.style.label("‹ Back").into_owned())
            .on_click(move |_, window, cx| back(window, cx))
    });
    let panel = div()
        .id(name("panel"))
        .track_focus(focus)
        .on_key_down(move |e, window, cx| {
            if e.keystroke.key == "escape" {
                escape(window, cx);
                cx.stop_propagation();
            }
        })
        // Clicks inside stay inside.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when_some(on_back, |d, back| {
            d.on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), move |_, window, cx| back(window, cx))
        })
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
                .gap(px(space::S6))
                .children(back_button)
                .child(
                    div()
                        .flex_none()
                        .font_family(t.style.font_display)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM)
                        .child(title.to_string()),
                )
                .when_some(crumb, |d, crumb| {
                    d.child(div().flex_none().text_color(t.text_faint).child("›"))
                        .child(div().min_w_0().truncate().text_color(t.text_muted).child(crumb))
                })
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
        .child(content)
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
                .on_mouse_down(MouseButton::Left, move |_, window, cx| on_close(window, cx))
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
}
