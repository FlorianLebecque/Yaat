//! Mermaid diagrams inside Markdown (Stele: project/scroll/architecture/
//! markdown-and-mermaid). `scroll-mermaid` parses and lays out; this draws.
//!
//! Layout runs in the background (flowcharts call Graphviz `dot`) and is
//! cached by source. While a changed diagram is laid out again, the closest
//! earlier version stays on screen, dimmed, so typing never flashes a
//! placeholder.

use std::{collections::HashMap, sync::Arc};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, Global, Hsla, PathBuilder, Pixels, Point, SharedString, Window, canvas, div,
    font, point, prelude::*, px, quad, size,
};
use scroll_mermaid::{
    Diagram, Rect,
    flowchart::{
        LineStyle, Marker, Shape,
        layout::{self as flow, FlowLayout},
    },
    sequence::{
        BlockKind, Head,
        layout::{self as seq, ACTOR_FIGURE_H, SequenceLayout},
    },
};
use scroll_ui::{
    Theme,
    theme::{fonts, metrics, space},
};

/// Label text size, in points (the layout's unit).
const LABEL_SIZE: f32 = fonts::SECONDARY;
const LINE_H: f32 = LABEL_SIZE * 1.35;
/// Room around a diagram, so strokes on its edge are not clipped.
const PAD: f32 = 4.;
/// Layouts kept; the oldest go first.
const KEEP: usize = 48;
/// Height held by a diagram before its first layout lands.
const PLACEHOLDER_H: f32 = 80.;
/// Width of the box a label is centred in; wider than any label.
const LABEL_BOX_W: f32 = 800.;
/// Dash and gap of a dotted flowchart edge.
const DOTTED: [f32; 2] = [3., 3.];

enum Drawn {
    Flow(FlowLayout),
    Seq(SequenceLayout),
}

enum State {
    Pending,
    Ready(Arc<Drawn>),
    Failed(SharedString),
}

#[derive(Default)]
struct Cache {
    states: HashMap<String, State>,
    /// Sources in the order they were first asked for.
    order: Vec<String>,
}

impl Global for Cache {}

impl Cache {
    /// The finished layout whose source is most like `src`: shown while
    /// `src` itself is laid out.
    fn closest(&self, src: &str) -> Option<Arc<Drawn>> {
        let common = |a: &str| a.bytes().zip(src.bytes()).take_while(|(x, y)| x == y).count();
        self.order
            .iter()
            .filter_map(|s| match self.states.get(s) {
                Some(State::Ready(d)) => Some((common(s), d)),
                _ => None,
            })
            .filter(|(n, _)| *n > 0)
            .max_by_key(|(n, _)| *n)
            .map(|(_, d)| d.clone())
    }
}

/// A Mermaid block: the diagram, or its source with a note when it cannot
/// be drawn.
pub fn render(src: &str, theme: Theme, cx: &mut App) -> AnyElement {
    let diagram = scroll_mermaid::parse(src);
    if let Diagram::Unsupported { kind } = &diagram {
        let note = if kind.is_empty() {
            "An empty Mermaid diagram.".to_string()
        } else {
            format!("Mermaid `{kind}` diagrams are not drawn yet; here is the source.")
        };
        return source_with_note(src, &note, theme);
    }
    let cache = cx.default_global::<Cache>();
    let (drawn, stale) = match cache.states.get(src) {
        Some(State::Ready(d)) => (Some(d.clone()), false),
        Some(State::Failed(e)) => return source_with_note(src, e, theme),
        Some(State::Pending) => (cache.closest(src), true),
        None => {
            let closest = cache.closest(src);
            start_layout(src.to_string(), diagram, cx);
            (closest, true)
        }
    };
    match drawn {
        Some(d) => draw(&d, theme, if stale { 0.55 } else { 1. }),
        None => div().h(px(PLACEHOLDER_H)).into_any_element(),
    }
}

fn start_layout(src: String, diagram: Diagram, cx: &mut App) {
    let cache = cx.default_global::<Cache>();
    cache.states.insert(src.clone(), State::Pending);
    cache.order.push(src.clone());
    if cache.order.len() > KEEP {
        let old = cache.order.remove(0);
        cache.states.remove(&old);
    }
    let text = cx.text_system().clone();
    let font_id = text.resolve_font(&font(fonts::UI));
    let task = cx.background_executor().spawn(async move {
        // Sums glyph advances: labels are short, kerning is noise here.
        let measure = |s: &str| {
            let lines: Vec<&str> = s.split('\n').collect();
            let w = lines
                .iter()
                .map(|l| l.chars().map(|c| text.advance(font_id, px(LABEL_SIZE), c).map_or(0., |a| a.width.as_f32())).sum::<f32>())
                .fold(0., f32::max);
            (w.ceil(), lines.len() as f32 * LINE_H)
        };
        match &diagram {
            Diagram::Flowchart(f) => flow::layout(f, &measure).map(Drawn::Flow).map_err(|e| e.to_string()),
            Diagram::Sequence(s) => Ok(Drawn::Seq(seq::layout(s, &measure))),
            Diagram::Unsupported { .. } => Err(String::new()),
        }
    });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let state = match result {
                Ok(d) => State::Ready(Arc::new(d)),
                Err(e) => State::Failed(format!("This diagram could not be laid out: {e}").into()),
            };
            let cache = cx.default_global::<Cache>();
            if cache.states.contains_key(&src) {
                cache.states.insert(src, state);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn source_with_note(src: &str, note: &str, t: Theme) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(space::S6))
        .p(px(metrics::GAP))
        .rounded(px(metrics::ROW_RADIUS))
        .bg(t.card)
        .border_1()
        .border_color(t.hairline)
        .child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child(note.to_string()))
        .child(div().font_family(fonts::CODE).text_size(px(fonts::SECONDARY)).text_color(t.text_muted).children(
            src.trim_end().lines().map(|l| div().whitespace_nowrap().child(l.to_string())),
        ))
        .into_any_element()
}

/// The diagram at its own size, scrolling sideways when wider than the column.
fn draw(drawn: &Arc<Drawn>, t: Theme, alpha: f32) -> AnyElement {
    let (w, h) = match &**drawn {
        Drawn::Flow(l) => (l.width, l.height),
        Drawn::Seq(l) => (l.width, l.height),
    };
    let painted = drawn.clone();
    let labels = match &**drawn {
        Drawn::Flow(l) => flow_labels(l, t),
        Drawn::Seq(l) => seq_labels(l, t),
    };
    div()
        .id(SharedString::from(format!("mermaid-{:p}", Arc::as_ptr(drawn))))
        .overflow_x_scroll()
        .child(
            div()
                .relative()
                .w(px(w + 2. * PAD))
                .h(px(h + 2. * PAD))
                .opacity(alpha)
                .font_family(fonts::UI)
                .text_size(px(LABEL_SIZE))
                .line_height(px(LINE_H))
                .child(
                    canvas(|_, _, _| {}, move |bounds, _, window, _| {
                        let origin = bounds.origin + point(px(PAD), px(PAD));
                        match &*painted {
                            Drawn::Flow(l) => paint_flow(l, origin, t, window),
                            Drawn::Seq(l) => paint_seq(l, origin, t, window),
                        }
                    })
                    .absolute()
                    .size_full(),
                )
                .child(div().absolute().left(px(PAD)).top(px(PAD)).size_full().children(labels)),
        )
        .into_any_element()
}

/// Centred text, lines from `\n`, its box centred on `at`.
fn label(text: &str, at: (f32, f32), color: Hsla, backing: Option<Hsla>) -> AnyElement {
    let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let h = lines.len() as f32 * LINE_H;
    div()
        .absolute()
        .left(px(at.0 - LABEL_BOX_W / 2.))
        .w(px(LABEL_BOX_W))
        .top(px(at.1 - h / 2.))
        .h(px(h))
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .px(px(space::S2))
                .rounded(px(metrics::SMALL_RADIUS))
                .when_some(backing, |d, b| d.bg(b))
                .text_color(color)
                .children(lines.into_iter().map(|l| div().whitespace_nowrap().child(l))),
        )
        .into_any_element()
}

fn centre(r: &Rect) -> (f32, f32) {
    (r.x + r.w / 2., r.y + r.h / 2.)
}

fn flow_labels(l: &FlowLayout, t: Theme) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = l.nodes.iter().map(|n| label(&n.label, centre(&n.rect), t.text, None)).collect();
    out.extend(l.subgraphs.iter().filter_map(|s| s.title_at.map(|at| label(&s.title, at, t.text_muted, None))));
    out.extend(l.edges.iter().filter_map(|e| match (&e.label, e.label_at) {
        (Some(text), Some(at)) if e.style != LineStyle::Invisible => Some(label(text, at, t.text_muted, Some(t.editor))),
        _ => None,
    }));
    out
}

fn seq_labels(l: &SequenceLayout, t: Theme) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for p in &l.participants {
        for r in [&p.top, &p.bottom] {
            let at = if p.actor { (r.x + r.w / 2., r.y + ACTOR_FIGURE_H + (r.h - ACTOR_FIGURE_H) / 2.) } else { centre(r) };
            out.push(label(&p.label, at, t.text, None));
        }
    }
    for m in &l.messages {
        let text = match m.number {
            Some(n) => format!("{n}. {}", m.label),
            None => m.label.clone(),
        };
        if !text.is_empty() {
            out.push(label(&text, m.label_at, t.text, None));
        }
    }
    out.extend(l.notes.iter().map(|n| label(&n.text, centre(&n.rect), t.text, None)));
    for b in &l.blocks {
        if b.kind == BlockKind::Rect {
            continue;
        }
        let head = if b.label.is_empty() { b.kind.keyword().to_string() } else { format!("{} [{}]", b.kind.keyword(), b.label) };
        out.push(
            div()
                .absolute()
                .left(px(b.rect.x + 6.))
                .top(px(b.rect.y + 2.))
                .text_size(px(LABEL_SIZE - 1.))
                .text_color(t.text_muted)
                .whitespace_nowrap()
                .child(head)
                .into_any_element(),
        );
        for d in b.dividers.iter().filter(|d| !d.label.is_empty()) {
            out.push(label(&format!("[{}]", d.label), (b.rect.x + b.rect.w / 2., d.y + LINE_H * 0.6), t.text_muted, None));
        }
    }
    out
}

struct Pen {
    origin: Point<Pixels>,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(self.origin.x + px(x), self.origin.y + px(y))
    }

    fn bounds(&self, r: &Rect) -> Bounds<Pixels> {
        Bounds { origin: self.at(r.x, r.y), size: size(px(r.w), px(r.h)) }
    }

    fn rect(&self, r: &Rect, radius: f32, fill: Hsla, edge: Hsla, window: &mut Window) {
        window.paint_quad(quad(self.bounds(r), px(radius), fill, px(1.), edge, BorderStyle::Solid));
    }

    /// A closed outline, filled then stroked.
    fn polygon(&self, pts: &[(f32, f32)], fill: Hsla, edge: Hsla, window: &mut Window) {
        let outline = |p: &mut PathBuilder| {
            p.move_to(self.at(pts[0].0, pts[0].1));
            for &(x, y) in &pts[1..] {
                p.line_to(self.at(x, y));
            }
            p.close();
        };
        let mut f = PathBuilder::fill();
        outline(&mut f);
        if let Ok(p) = f.build() {
            window.paint_path(p, fill);
        }
        let mut s = PathBuilder::stroke(px(1.));
        outline(&mut s);
        if let Ok(p) = s.build() {
            window.paint_path(p, edge);
        }
    }

    fn line(&self, pts: &[(f32, f32)], width: f32, dash: Option<[f32; 2]>, color: Hsla, window: &mut Window) {
        let mut p = PathBuilder::stroke(px(width));
        if let Some([on, off]) = dash {
            p = p.dash_array(&[px(on), px(off)]);
        }
        p.move_to(self.at(pts[0].0, pts[0].1));
        for &(x, y) in &pts[1..] {
            p.line_to(self.at(x, y));
        }
        if let Ok(p) = p.build() {
            window.paint_path(p, color);
        }
    }

    /// A can: body and back rim filled and outlined, then the front rim.
    fn cylinder(&self, r: &Rect, fill: Hsla, edge: Hsla, window: &mut Window) {
        const K: f32 = 0.5523; // Control distance of a quarter ellipse.
        let (x, y, w, h) = (r.x, r.y, r.w, r.h);
        let (rx, ry, cx) = (w / 2., 8f32.min(h / 4.), x + w / 2.);
        let outline = |p: &mut PathBuilder| {
            p.move_to(self.at(x, y + ry));
            p.line_to(self.at(x, y + h - ry));
            p.cubic_bezier_to(self.at(cx, y + h), self.at(x, y + h - ry + K * ry), self.at(cx - K * rx, y + h));
            p.cubic_bezier_to(self.at(x + w, y + h - ry), self.at(cx + K * rx, y + h), self.at(x + w, y + h - ry + K * ry));
            p.line_to(self.at(x + w, y + ry));
            p.cubic_bezier_to(self.at(cx, y), self.at(x + w, y + ry - K * ry), self.at(cx + K * rx, y));
            p.cubic_bezier_to(self.at(x, y + ry), self.at(cx - K * rx, y), self.at(x, y + ry - K * ry));
            p.close();
        };
        let mut f = PathBuilder::fill();
        outline(&mut f);
        if let Ok(p) = f.build() {
            window.paint_path(p, fill);
        }
        let mut s = PathBuilder::stroke(px(1.));
        outline(&mut s);
        // The near half of the top rim.
        s.move_to(self.at(x, y + ry));
        s.cubic_bezier_to(self.at(cx, y + 2. * ry), self.at(x, y + ry + K * ry), self.at(cx - K * rx, y + 2. * ry));
        s.cubic_bezier_to(self.at(x + w, y + ry), self.at(cx + K * rx, y + 2. * ry), self.at(x + w, y + ry + K * ry));
        if let Ok(p) = s.build() {
            window.paint_path(p, edge);
        }
    }

    /// A marker at `tip`, pointing away from `from`.
    fn marker(&self, kind: Marker, from: (f32, f32), tip: (f32, f32), color: Hsla, window: &mut Window) {
        let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
        let len = (dx * dx + dy * dy).sqrt().max(0.01);
        let (ux, uy) = (dx / len, dy / len);
        match kind {
            Marker::None => {}
            Marker::Arrow => {
                let head = 9.;
                let (bx, by) = (tip.0 - ux * head, tip.1 - uy * head);
                let (wx, wy) = (-uy * head * 0.45, ux * head * 0.45);
                self.polygon(&[tip, (bx + wx, by + wy), (bx - wx, by - wy)], color, color, window);
            }
            Marker::Circle => {
                let r = 4.;
                let c = Rect { x: tip.0 - ux * r - r, y: tip.1 - uy * r - r, w: 2. * r, h: 2. * r };
                self.rect(&c, r, color, color, window);
            }
            Marker::Cross => {
                let (cx, cy, s) = (tip.0 - ux * 4., tip.1 - uy * 4., 4.);
                self.line(&[(cx - s, cy - s), (cx + s, cy + s)], 1.5, None, color, window);
                self.line(&[(cx - s, cy + s), (cx + s, cy - s)], 1.5, None, color, window);
            }
        }
    }
}

fn paint_flow(l: &FlowLayout, origin: Point<Pixels>, t: Theme, window: &mut Window) {
    let pen = Pen { origin };
    let (fill, edge, ink) = (t.card, t.text_faint, t.text_muted);
    for s in &l.subgraphs {
        pen.rect(&s.rect, 8., Hsla { a: t.accent_fill.a * 0.5, ..t.accent_fill }, t.hairline, window);
    }
    for e in l.edges.iter().filter(|e| e.style != LineStyle::Invisible && e.points.len() >= 4) {
        let mut p = PathBuilder::stroke(px(if e.style == LineStyle::Thick { 2.5 } else { 1.25 }));
        if e.style == LineStyle::Dotted {
            p = p.dash_array(&DOTTED.map(px));
        }
        p.move_to(pen.at(e.points[0].0, e.points[0].1));
        for c in e.points[1..].chunks_exact(3) {
            // GPUI takes the end point first, then the two controls.
            p.cubic_bezier_to(pen.at(c[2].0, c[2].1), pen.at(c[0].0, c[0].1), pen.at(c[1].0, c[1].1));
        }
        if let Ok(path) = p.build() {
            window.paint_path(path, ink);
        }
        let (first, last) = (e.points[0], *e.points.last().unwrap());
        if let Some(tip) = e.end_tip {
            pen.line(&[last, tip], 1.25, None, ink, window);
            pen.marker(e.end, last, tip, ink, window);
        }
        if let Some(tip) = e.start_tip {
            pen.line(&[first, tip], 1.25, None, ink, window);
            pen.marker(e.start, first, tip, ink, window);
        }
    }
    for n in &l.nodes {
        let r = n.rect;
        let (x, y, w, h) = (r.x, r.y, r.w, r.h);
        let (cx, cy) = centre(&r);
        match n.shape {
            Shape::Rect => pen.rect(&r, 3., fill, edge, window),
            Shape::Round => pen.rect(&r, 10., fill, edge, window),
            Shape::Stadium => pen.rect(&r, h / 2., fill, edge, window),
            Shape::Circle => pen.rect(&r, w.min(h) / 2., fill, edge, window),
            Shape::DoubleCircle => {
                pen.rect(&r, w.min(h) / 2., fill, edge, window);
                let inner = Rect { x: x + 5., y: y + 5., w: w - 10., h: h - 10. };
                pen.rect(&inner, inner.w.min(inner.h) / 2., fill, edge, window);
            }
            Shape::Subroutine => {
                pen.rect(&r, 2., fill, edge, window);
                pen.line(&[(x + 8., y), (x + 8., y + h)], 1., None, edge, window);
                pen.line(&[(x + w - 8., y), (x + w - 8., y + h)], 1., None, edge, window);
            }
            Shape::Cylinder => pen.cylinder(&r, fill, edge, window),
            Shape::Rhombus => pen.polygon(&[(cx, y), (x + w, cy), (cx, y + h), (x, cy)], fill, edge, window),
            Shape::Hexagon => {
                let d = h / 4.;
                pen.polygon(&[(x + d, y), (x + w - d, y), (x + w, cy), (x + w - d, y + h), (x + d, y + h), (x, cy)], fill, edge, window)
            }
            Shape::Parallelogram => {
                let s = h / 3.;
                pen.polygon(&[(x + s, y), (x + w, y), (x + w - s, y + h), (x, y + h)], fill, edge, window)
            }
            Shape::ParallelogramAlt => {
                let s = h / 3.;
                pen.polygon(&[(x, y), (x + w - s, y), (x + w, y + h), (x + s, y + h)], fill, edge, window)
            }
            Shape::Trapezoid => {
                let s = h / 3.;
                pen.polygon(&[(x + s, y), (x + w - s, y), (x + w, y + h), (x, y + h)], fill, edge, window)
            }
            Shape::TrapezoidAlt => {
                let s = h / 3.;
                pen.polygon(&[(x, y), (x + w, y), (x + w - s, y + h), (x + s, y + h)], fill, edge, window)
            }
            Shape::Asymmetric => {
                let d = h / 4.;
                pen.polygon(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x + d, cy)], fill, edge, window)
            }
        }
    }
}

fn paint_seq(l: &SequenceLayout, origin: Point<Pixels>, t: Theme, window: &mut Window) {
    let pen = Pen { origin };
    let (fill, edge, ink) = (t.card, t.text_faint, t.text_muted);
    // Background highlights (`rect`) first, frames last so they sit on top.
    for b in l.blocks.iter().filter(|b| b.kind == BlockKind::Rect) {
        pen.rect(&b.rect, 4., Hsla { a: t.accent_fill.a * 0.6, ..t.accent_fill }, Hsla::transparent_black(), window);
    }
    for p in &l.participants {
        pen.line(&[(p.x, p.top.bottom()), (p.x, p.bottom.y)], 1., Some([4., 4.]), edge, window);
    }
    for a in &l.activations {
        pen.rect(a, 1., t.card_hover, edge, window);
    }
    for p in &l.participants {
        for r in [&p.top, &p.bottom] {
            if p.actor {
                // A stick figure above the name.
                let (cx, top) = (r.x + r.w / 2., r.y + 2.);
                let head = Rect { x: cx - 5., y: top, w: 10., h: 10. };
                pen.rect(&head, 5., fill, ink, window);
                pen.line(&[(cx, top + 10.), (cx, top + 22.)], 1.25, None, ink, window);
                pen.line(&[(cx - 9., top + 14.), (cx + 9., top + 14.)], 1.25, None, ink, window);
                pen.line(&[(cx - 7., top + 32.), (cx, top + 22.), (cx + 7., top + 32.)], 1.25, None, ink, window);
            } else {
                pen.rect(r, 4., fill, edge, window);
            }
        }
    }
    for n in &l.notes {
        let warm = Hsla { a: 0.16, ..t.warning };
        pen.rect(&n.rect, 3., warm, Hsla { a: 0.5, ..t.warning }, window);
    }
    for m in &l.messages {
        if m.points.len() < 2 {
            continue;
        }
        pen.line(&m.points, 1.25, m.dotted.then_some([4., 3.]), ink, window);
        let (from, tip) = (m.points[m.points.len() - 2], *m.points.last().unwrap());
        match m.head {
            Head::None => {}
            Head::Arrow => pen.marker(Marker::Arrow, from, tip, ink, window),
            Head::Cross => pen.marker(Marker::Cross, from, tip, ink, window),
            Head::Open => {
                let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
                let len = (dx * dx + dy * dy).sqrt().max(0.01);
                let (ux, uy) = (dx / len, dy / len);
                let (bx, by) = (tip.0 - ux * 9., tip.1 - uy * 9.);
                let (wx, wy) = (-uy * 4., ux * 4.);
                pen.line(&[(bx + wx, by + wy), tip, (bx - wx, by - wy)], 1.25, None, ink, window);
            }
        }
    }
    for b in l.blocks.iter().filter(|b| b.kind != BlockKind::Rect) {
        pen.rect(&b.rect, 4., Hsla::transparent_black(), t.text_faint, window);
        for d in &b.dividers {
            pen.line(&[(b.rect.x, d.y), (b.rect.right(), d.y)], 1., Some([4., 3.]), t.text_faint, window);
        }
    }
}
