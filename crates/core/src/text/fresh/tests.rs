use super::*;
use crate::text::buffer::{Author, Change};

const LIFE: Duration = Duration::from_millis(150);

fn ranges(f: &Fresh, now: Instant) -> Vec<Range<usize>> {
    f.spans(now).map(|(r, _)| r).collect()
}

#[test]
fn typing_makes_one_span_per_insert_and_old_ones_follow() {
    let mut b = Buffer::new("ab");
    let mut f = Fresh::new(&b);
    let t0 = Instant::now();
    b.edit(Author::User, [Change::insert(1, "XY")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(ranges(&f, t0), [1..3]);
    // Typing right after the span does not grow it.
    b.edit(Author::User, [Change::insert(3, "Z")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(ranges(&f, t0), [1..3, 3..4]);
    // An edit before both moves them.
    b.edit(Author::User, [Change::insert(0, "__")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(ranges(&f, t0), [3..5, 5..6, 0..2]);
    assert_eq!(b.text(), "__aXYZb");
}

#[test]
fn deletes_shrink_and_spans_expire() {
    let mut b = Buffer::new("");
    let mut f = Fresh::new(&b);
    let t0 = Instant::now();
    b.edit(Author::User, [Change::insert(0, "hello")]).unwrap();
    f.sync(&b, t0, LIFE);
    b.edit(Author::User, [Change::delete(1..4)]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(ranges(&f, t0), [0..2]);
    b.edit(Author::User, [Change::delete(0..2)]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(f.spans(t0).count(), 0, "an emptied span is dropped");

    b.edit(Author::User, [Change::insert(0, "x")]).unwrap();
    f.sync(&b, t0, LIFE);
    f.expire(t0 + LIFE, LIFE);
    assert!(f.is_empty());
}

#[test]
fn deleted_text_stays_as_ghosts_where_it_was() {
    let mut b = Buffer::new("abc def");
    let mut f = Fresh::new(&b);
    let t0 = Instant::now();
    // Backspace twice at the end.
    b.edit(Author::User, [Change::delete(6..7)]).unwrap();
    f.sync(&b, t0, LIFE);
    b.edit(Author::User, [Change::delete(5..6)]).unwrap();
    f.sync(&b, t0, LIFE);
    let ghosts: Vec<(usize, &str)> = f.ghosts(t0).map(|(g, _)| (g.at, g.text.as_str())).collect();
    assert_eq!(ghosts, [(5, "e"), (5, "f")], "newest first, both at the gap");
    // Typing before them moves them.
    b.edit(Author::User, [Change::insert(0, ">")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert!(f.ghosts(t0).all(|(g, _)| g.at == 6));
    // A replacement leaves its ghost after the new text.
    let mut b = Buffer::new("one two");
    let mut f = Fresh::new(&b);
    b.edit(Author::User, [Change::new(0..3, "1")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(f.ghosts(t0).map(|(g, _)| (g.at, g.text.clone())).collect::<Vec<_>>(), [(1, "one".to_string())]);
    f.expire(t0 + LIFE, LIFE);
    assert!(f.is_empty());
}

#[test]
fn replacements_and_existing_text() {
    let mut b = Buffer::new("one two");
    let f0 = Fresh::new(&b);
    assert!(f0.is_empty(), "loaded text is not fresh");
    let mut f = f0;
    let t0 = Instant::now();
    b.edit(Author::Agent("s".into()), [Change::new(0..3, "1"), Change::new(4..7, "2!")]).unwrap();
    f.sync(&b, t0, LIFE);
    assert_eq!(b.text(), "1 2!");
    assert_eq!(ranges(&f, t0), [0..1, 2..4]);
}
