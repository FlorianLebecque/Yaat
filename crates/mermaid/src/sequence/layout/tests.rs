use super::*;
use crate::sequence::tests::seq;

/// 7 points per character, 16 per line.
fn fake(s: &str) -> (f32, f32) {
    let w = s.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32 * 7.;
    (w, s.lines().count().max(1) as f32 * 16.)
}

fn lay(src: &str) -> SequenceLayout {
    layout(&seq(src), &fake)
}

fn inside(outer: Rect, inner: Rect) -> bool {
    outer.contains(inner.x, inner.y) && outer.contains(inner.right(), inner.bottom())
}

fn bounds(l: &SequenceLayout) -> Rect {
    Rect { x: 0., y: 0., w: l.width, h: l.height }
}

#[test]
fn participants_side_by_side_in_bounds() {
    let l = lay("sequenceDiagram
            participant Alice
            actor Bob
            participant C as A very long participant name indeed
            Alice->>Bob: hi
            Bob->>C: there");
    let b = bounds(&l);
    for pair in l.participants.windows(2) {
        assert!(pair[0].top.right() + COLUMN_GAP <= pair[1].top.x + 0.01, "{pair:?}");
        assert!(pair[0].x < pair[1].x);
    }
    for p in &l.participants {
        assert!(inside(b, p.top) && inside(b, p.bottom), "{p:?} in {b:?}");
        assert!(p.top.bottom() < p.bottom.y);
        assert_eq!(p.top.w, p.bottom.w);
        assert!((p.top.x + p.top.w / 2. - p.x).abs() < 0.01, "lifeline at the box centre");
    }
    assert_eq!(l.participants[0].top.x, 0.);
    assert!(l.participants[2].top.w > 7. * 30.);
}

#[test]
fn long_labels_push_columns_apart() {
    let label = "a message label that is much wider than two boxes side by side";
    let l = lay(&format!("sequenceDiagram\nA->>B: {label}\nB-->>A: ok"));
    let m = &l.messages[0];
    let lw = fake(label).0;
    assert!((m.to_x - m.from_x) >= lw, "{m:?}");
    assert!(m.label_at.0 - lw / 2. >= m.from_x && m.label_at.0 + lw / 2. <= m.to_x);
    assert!(m.label_at.1 < m.y);
    assert!(l.messages[1].y > m.y);
    assert_eq!(l.messages[1].from_x, m.to_x);
    assert_eq!(l.messages[1].points, [(m.to_x, l.messages[1].y), (m.from_x, l.messages[1].y)]);
}

#[test]
fn rows_go_down_and_stay_between_the_boxes() {
    let l = lay("sequenceDiagram
            Alice->>John: Hello John, how are you?
            John-->>Alice: Great!
            Note over Alice,John: A typical<br>interaction
            Alice-)John: See you later!");
    let top = l.participants[0].top.bottom();
    let bottom = l.participants[0].bottom.y;
    let mut last = top;
    for m in &l.messages {
        assert!(m.y > last && m.y < bottom && m.label_at.1 > top);
        last = m.y;
    }
    let n = l.notes[0].rect;
    assert!(n.y > l.messages[1].y && n.bottom() < l.messages[2].label_at.1);
    assert!(n.x < l.participants[0].x && n.right() > l.participants[1].x, "spans both lifelines");
    assert!(n.h >= 32.);
}

#[test]
fn self_messages_loop_right() {
    let l = lay("sequenceDiagram\nA->>B: hi\nB->>B: think about it for a while\nB->>A: done");
    let m = &l.messages[1];
    assert_eq!(m.points.len(), 4);
    assert_eq!(m.points[0], (l.participants[1].x, m.y));
    assert!(m.points[1].0 > m.points[0].0 && m.points[2].1 > m.points[1].1);
    assert_eq!(m.points[3].0, m.points[0].0);
    assert!(l.messages[2].y > m.points[3].1);
    assert!(m.label_at.0 + fake(&m.label).0 / 2. <= l.width);
}

#[test]
fn notes_beside_their_participant() {
    let l = lay("sequenceDiagram\nA->>B: hi\nNote left of A: on the left\nNote right of B: on the right\nNote over A: over");
    let (a, b) = (l.participants[0].x, l.participants[1].x);
    assert!(l.notes[0].rect.right() < a);
    assert!(l.notes[1].rect.x > b);
    let over = l.notes[2].rect;
    assert!(over.x < a && over.right() > a);
    for n in &l.notes {
        assert!(inside(bounds(&l), n.rect));
    }
}

#[test]
fn activations_meet_their_messages() {
    let l = lay("sequenceDiagram
            Alice->>+John: Hello John, how are you?
            Alice->>+John: John, can you hear me?
            John-->>-Alice: Hi Alice, I can hear you!
            John-->>-Alice: I feel great!
            Alice->>John: activate by keyword
            activate John
            John-->>Alice: Great!
            deactivate John");
    assert_eq!(l.activations.len(), 3);
    let john = l.participants[1].x;
    let [inner, outer, kw] = [l.activations[0], l.activations[1], l.activations[2]];
    assert!(inner.x > outer.x, "a nested bar shifts right");
    assert!(inner.y > outer.y && inner.bottom() < outer.bottom());
    let m = &l.messages;
    assert_eq!(m[0].to_x, outer.x, "the line ends at the bar's side");
    assert_eq!(outer.y, m[0].y);
    assert_eq!(inner.y, m[1].y);
    assert_eq!(m[2].from_x, inner.x);
    assert_eq!(inner.bottom(), m[2].y);
    assert_eq!(outer.bottom(), m[3].y);
    assert_eq!(m[4].to_x, john);
    assert_eq!((kw.y, kw.bottom()), (m[4].y, m[5].y));
    assert_eq!(m[5].from_x, kw.x);
}

#[test]
fn blocks_wrap_their_rows() {
    let l = lay("sequenceDiagram
            Alice->>Bob: Hello Bob, how are you?
            loop Every minute
                alt is sick
                    Bob->>Alice: Not so good :(
                else is well
                    Bob->>Alice: Feeling fresh like a daisy
                end
            end
            Bob->>Carl: after");
    assert_eq!(l.blocks.len(), 2);
    let (alt, lp) = (&l.blocks[0], &l.blocks[1]);
    assert_eq!((alt.kind, lp.kind), (BlockKind::Alt, BlockKind::Loop));
    assert!(inside(lp.rect, alt.rect) && lp.rect.x < alt.rect.x && lp.rect.bottom() > alt.rect.bottom());
    let (sick, well) = (&l.messages[1], &l.messages[2]);
    assert!(alt.rect.y < sick.label_at.1 && sick.y < alt.dividers[0].y && alt.dividers[0].y < well.label_at.1);
    assert!(well.y < alt.rect.bottom());
    assert!(alt.rect.x < sick.to_x && alt.rect.right() > sick.from_x);
    assert_eq!(alt.dividers[0].label, "is well");
    assert!(l.messages[3].y > lp.rect.bottom());
    assert!(inside(bounds(&l), lp.rect));
}

#[test]
fn autonumbers_and_empty_diagrams() {
    let l = lay("sequenceDiagram\nautonumber\nA->>B: one\nB->>A: two");
    assert_eq!(l.messages.iter().map(|m| m.number).collect::<Vec<_>>(), [Some(1), Some(2)]);
    let empty = lay("sequenceDiagram");
    assert_eq!((empty.width, empty.participants.len()), (0., 0));
}
