//! Lays a sequence diagram out directly, as Mermaid does: a column per
//! participant, its box on top and again at the bottom, and a row per
//! message, note or block edge, top to bottom in source order.
//!
//! Columns are placed left to right, each as close to the previous ones as
//! every constraint allows: boxes side by side, a message's label between
//! its two lifelines, a note beside or over its participants.

use super::{BlockKind, Head, Item, NotePlace, Sequence};
use crate::{Measure, Rect};

/// Room around a participant's label, each side, and the narrowest box.
const BOX_PAD_X: f32 = 16.;
const BOX_PAD_Y: f32 = 10.;
const BOX_MIN_W: f32 = 100.;
/// An actor's stick figure, above its label.
pub const ACTOR_FIGURE_H: f32 = 36.;
/// The least space between two participants' boxes.
const COLUMN_GAP: f32 = 40.;
/// Room around a message's label, beside it and above its line.
const LABEL_PAD: f32 = 12.;
const LABEL_GAP: f32 = 4.;
/// Space between rows.
const ROW_GAP: f32 = 16.;
/// An activation bar's width; a nested one shifts right by half.
pub const ACTIVATION_W: f32 = 10.;
/// A self-message's loop, out to the right of the lifeline.
pub const LOOP_W: f32 = 36.;
pub const LOOP_H: f32 = 20.;
/// Room around a note's text, its distance from a lifeline beside it, and
/// how far a note over lifelines reaches past them.
const NOTE_PAD_X: f32 = 10.;
const NOTE_PAD_Y: f32 = 6.;
const NOTE_GAP: f32 = 8.;
const NOTE_OVERHANG: f32 = 16.;
/// Room around a block's contents and around its header texts.
const BLOCK_PAD: f32 = 10.;
const HEADER_PAD: f32 = 4.;

#[derive(Clone, Debug, PartialEq)]
pub struct ParticipantBox {
    pub label: String,
    pub actor: bool,
    /// Its lifeline, running from the bottom of `top` to the top of `bottom`.
    pub x: f32,
    pub top: Rect,
    pub bottom: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageLine {
    /// The row: where the line runs (a self-message's loop starts there).
    pub y: f32,
    /// Where the line leaves the sender and reaches the receiver: a
    /// lifeline, or the side of an activation bar.
    pub from_x: f32,
    pub to_x: f32,
    /// The line as drawn, arrowhead at the last point: two points, or four
    /// for a self-message's loop out to the right and back.
    pub points: Vec<(f32, f32)>,
    pub dotted: bool,
    pub head: Head,
    pub label: String,
    /// The centre of the label, above the line.
    pub label_at: (f32, f32),
    pub number: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteBox {
    pub rect: Rect,
    pub text: String,
}

/// A section divider (`else`, `and`, `option`): a dashed line across the
/// block at `y`, its label just below.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub y: f32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockBox {
    pub kind: BlockKind,
    /// Drawn after the keyword tag in the top left corner.
    pub label: String,
    pub rect: Rect,
    pub dividers: Vec<Divider>,
}

/// A sequence diagram's geometry, in points, origin top left, y down.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SequenceLayout {
    pub width: f32,
    pub height: f32,
    /// One per participant, same order.
    pub participants: Vec<ParticipantBox>,
    /// In source order.
    pub messages: Vec<MessageLine>,
    pub notes: Vec<NoteBox>,
    pub activations: Vec<Rect>,
    /// Outer blocks after the blocks they hold, so drawing in order puts
    /// inner frames on top.
    pub blocks: Vec<BlockBox>,
}

/// An open block: where it starts and how wide its contents reach.
struct Frame {
    kind: BlockKind,
    label: String,
    y: f32,
    min_x: f32,
    max_x: f32,
    header_w: f32,
    dividers: Vec<Divider>,
}

impl Frame {
    fn reach(&mut self, x0: f32, x1: f32) {
        self.min_x = self.min_x.min(x0);
        self.max_x = self.max_x.max(x1);
    }
}

/// Lays `seq` out, texts sized by `measure`.
pub fn layout(seq: &Sequence, measure: Measure) -> SequenceLayout {
    let sized = |t: &str| if t.is_empty() { (0., 0.) } else { measure(t) };
    let boxes: Vec<(f32, f32)> = seq
        .participants
        .iter()
        .map(|p| {
            let (w, h) = sized(&p.label);
            let w = (w + 2. * BOX_PAD_X).max(BOX_MIN_W);
            if p.actor { (w, h + ACTOR_FIGURE_H + BOX_PAD_Y) } else { (w, h + 2. * BOX_PAD_Y) }
        })
        .collect();
    let box_h = boxes.iter().map(|b| b.1).fold(0., f32::max);
    let xs = columns(seq, &boxes, &sized);

    let mut out = SequenceLayout::default();
    let mut y = box_h + ROW_GAP;
    // The row the last message ran on: where `activate` and `deactivate` act.
    let mut last_y = y;
    // Each participant's open activations, by their start.
    let mut active: Vec<Vec<f32>> = vec![Vec::new(); xs.len()];
    let mut frames: Vec<Frame> = Vec::new();
    // How far each message reaches, its label included.
    let mut reach: Vec<(f32, f32)> = Vec::new();

    let bar = |p: usize, level: usize| xs[p] - ACTIVATION_W / 2. + level as f32 * ACTIVATION_W / 2.;
    // Where a line meets participant `p`, coming from its right or left.
    let side = |active: &[Vec<f32>], p: usize, right: bool| match active[p].len() {
        0 => xs[p],
        n => bar(p, n - 1) + if right { ACTIVATION_W } else { 0. },
    };
    let close = |active: &mut [Vec<f32>], p: usize, end: f32, out: &mut SequenceLayout| {
        if let Some(start) = active[p].pop() {
            let level = active[p].len();
            out.activations.push(Rect { x: bar(p, level), y: start, w: ACTIVATION_W, h: (end - start).max(ROW_GAP) });
        }
    };

    for item in &seq.items {
        match item {
            Item::Message(m) => {
                let (lw, lh) = sized(&m.text);
                if lh > 0. {
                    y += lh + LABEL_GAP;
                }
                if m.activate {
                    active[m.to].push(y);
                }
                let (x0, x1, points, label_at);
                if m.from == m.to {
                    let x = side(&active, m.from, true);
                    let far = x + LOOP_W;
                    points = vec![(x, y), (far, y), (far, y + LOOP_H), (x, y + LOOP_H)];
                    label_at = (x + LABEL_GAP + lw / 2., y - LABEL_GAP - lh / 2.);
                    (x0, x1) = (x, far.max(x + LABEL_GAP + lw));
                } else {
                    let rightward = xs[m.to] > xs[m.from];
                    let (a, b) = (side(&active, m.from, rightward), side(&active, m.to, !rightward));
                    points = vec![(a, y), (b, y)];
                    label_at = ((a + b) / 2., y - LABEL_GAP - lh / 2.);
                    (x0, x1) = (a.min(b).min(label_at.0 - lw / 2.), a.max(b).max(label_at.0 + lw / 2.));
                }
                if let Some(f) = frames.last_mut() {
                    f.reach(x0, x1);
                }
                reach.push((x0, x1));
                let (from_x, to_x) = (points[0].0, points.last().unwrap().0);
                let line_y = y;
                if m.from == m.to {
                    y += LOOP_H;
                }
                if m.deactivate {
                    close(&mut active, m.from, y, &mut out);
                }
                out.messages.push(MessageLine {
                    y: line_y,
                    from_x,
                    to_x,
                    points,
                    dotted: m.dotted,
                    head: m.head,
                    label: m.text.clone(),
                    label_at,
                    number: m.number,
                });
                last_y = y;
                y += ROW_GAP;
            }
            Item::Note(n) => {
                let (tw, th) = sized(&n.text);
                let (w, h) = (tw + 2. * NOTE_PAD_X, th + 2. * NOTE_PAD_Y);
                let (x, w) = match n.place {
                    NotePlace::RightOf(p) => (side(&active, p, true) + NOTE_GAP, w),
                    NotePlace::LeftOf(p) => (side(&active, p, false) - NOTE_GAP - w, w),
                    NotePlace::Over(a, b) => {
                        let (l, r) = (xs[a].min(xs[b]) - NOTE_OVERHANG, xs[a].max(xs[b]) + NOTE_OVERHANG);
                        let w = w.max(r - l);
                        ((l + r) / 2. - w / 2., w)
                    }
                };
                let rect = Rect { x, y, w, h };
                if let Some(f) = frames.last_mut() {
                    f.reach(rect.x, rect.right());
                }
                out.notes.push(NoteBox { rect, text: n.text.clone() });
                y += h + ROW_GAP;
            }
            Item::Activate(p) => active[*p].push(last_y),
            Item::Deactivate(p) => close(&mut active, *p, last_y, &mut out),
            Item::Start { kind, label } => {
                let (kw, kh) = measure(kind.keyword());
                let (lw, lh) = sized(label);
                frames.push(Frame {
                    kind: *kind,
                    label: label.clone(),
                    y,
                    min_x: f32::INFINITY,
                    max_x: f32::NEG_INFINITY,
                    header_w: kw + lw + 4. * HEADER_PAD,
                    dividers: Vec::new(),
                });
                y += kh.max(lh) + 2. * HEADER_PAD + ROW_GAP;
            }
            Item::Divider { label } => {
                let (lw, lh) = sized(label);
                if let Some(f) = frames.last_mut() {
                    f.header_w = f.header_w.max(lw + 2. * HEADER_PAD);
                    f.dividers.push(Divider { y, label: label.clone() });
                }
                y += lh + 2. * HEADER_PAD + ROW_GAP;
            }
            Item::End => {
                let Some(f) = frames.pop() else { continue };
                let (min_x, max_x) = if f.min_x <= f.max_x { (f.min_x, f.max_x) } else { (xs[0], xs[0]) };
                let x = min_x - BLOCK_PAD;
                let w = (max_x + BLOCK_PAD - x).max(f.header_w);
                let rect = Rect { x, y: f.y, w, h: y - f.y };
                if let Some(parent) = frames.last_mut() {
                    parent.reach(rect.x, rect.right());
                }
                out.blocks.push(BlockBox { kind: f.kind, label: f.label, rect, dividers: f.dividers });
                y += ROW_GAP;
            }
        }
    }
    for p in 0..active.len() {
        while !active[p].is_empty() {
            close(&mut active, p, y, &mut out);
        }
    }

    out.participants = seq
        .participants
        .iter()
        .zip(&boxes)
        .zip(&xs)
        .map(|((p, &(w, _)), &x)| ParticipantBox {
            label: p.label.clone(),
            actor: p.actor,
            x,
            top: Rect { x: x - w / 2., y: 0., w, h: box_h },
            bottom: Rect { x: x - w / 2., y, w, h: box_h },
        })
        .collect();
    out.height = y + box_h;
    out.fit(reach);
    out
}

/// Each participant's lifeline x, leftmost at 0: as close to the previous
/// one as every constraint between two columns allows.
fn columns(seq: &Sequence, boxes: &[(f32, f32)], sized: &dyn Fn(&str) -> (f32, f32)) -> Vec<f32> {
    let n = boxes.len();
    // (i, j, d) with i < j: column j at least d right of column i.
    let mut need: Vec<(usize, usize, f32)> = (1..n).map(|j| (j - 1, j, boxes[j - 1].0 / 2. + boxes[j].0 / 2. + COLUMN_GAP)).collect();
    // Column `p`'s neighbour on one side at least `d` away, if it has one.
    let beside = |p: usize, right: bool, d: f32| match right {
        true => (p + 1 < n).then(|| (p, p + 1, d)),
        false => (p > 0).then(|| (p - 1, p, d)),
    };
    for item in &seq.items {
        match item {
            Item::Message(m) if m.from == m.to => {
                let (lw, _) = sized(&m.text);
                need.extend(beside(m.from, true, ACTIVATION_W + (LABEL_GAP + lw).max(LOOP_W) + COLUMN_GAP / 2.));
            }
            Item::Message(m) => {
                let (lw, _) = sized(&m.text);
                need.push((m.from.min(m.to), m.from.max(m.to), lw + 2. * LABEL_PAD + ACTIVATION_W));
            }
            Item::Note(note) => {
                let w = sized(&note.text).0 + 2. * NOTE_PAD_X;
                match note.place {
                    NotePlace::RightOf(p) => need.extend(beside(p, true, ACTIVATION_W + NOTE_GAP + w + COLUMN_GAP / 2.)),
                    NotePlace::LeftOf(p) => need.extend(beside(p, false, ACTIVATION_W + NOTE_GAP + w + COLUMN_GAP / 2.)),
                    NotePlace::Over(a, b) if a == b => {
                        need.extend(beside(a, true, w / 2. + COLUMN_GAP / 2.));
                        need.extend(beside(a, false, w / 2. + COLUMN_GAP / 2.));
                    }
                    NotePlace::Over(a, b) => need.push((a.min(b), a.max(b), w - 2. * NOTE_OVERHANG)),
                }
            }
            _ => {}
        }
    }
    let mut xs = vec![0.; n];
    for j in 1..n {
        xs[j] = need.iter().filter(|c| c.1 == j).map(|&(i, _, d)| xs[i] + d).fold(f32::NEG_INFINITY, f32::max);
    }
    xs
}

impl SequenceLayout {
    /// Moves everything sideways so the leftmost shape starts at x 0, and
    /// sets the width to the rightmost.
    /// `spans`: what else reaches out, beyond the shapes laid out.
    fn fit(&mut self, mut spans: Vec<(f32, f32)>) {
        spans.extend(self.participants.iter().map(|p| (p.top.x, p.top.right())));
        spans.extend(self.notes.iter().map(|n| (n.rect.x, n.rect.right())));
        spans.extend(self.blocks.iter().map(|b| (b.rect.x, b.rect.right())));
        spans.extend(self.activations.iter().map(|r| (r.x, r.right())));
        let min = spans.iter().map(|s| s.0).fold(f32::INFINITY, f32::min);
        let max = spans.iter().map(|s| s.1).fold(f32::NEG_INFINITY, f32::max);
        if !min.is_finite() {
            return;
        }
        let dx = -min;
        for p in &mut self.participants {
            p.x += dx;
            p.top.x += dx;
            p.bottom.x += dx;
        }
        for m in &mut self.messages {
            m.from_x += dx;
            m.to_x += dx;
            m.label_at.0 += dx;
            for p in &mut m.points {
                p.0 += dx;
            }
        }
        for r in self.notes.iter_mut().map(|n| &mut n.rect).chain(self.blocks.iter_mut().map(|b| &mut b.rect)).chain(&mut self.activations) {
            r.x += dx;
        }
        self.width = max - min;
    }
}

#[cfg(test)]
mod tests;
