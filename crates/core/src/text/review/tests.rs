use super::*;

fn agent(s: &str) -> Author {
    Author::Agent(s.into())
}

const BASE: &str = "fn a() {}\nfn b() {}\nfn c() {}\n";

#[test]
fn agent_change_opens_review_and_keep_closes_it() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn a() {}\nfn b2() {}\nfn c() {}\n").unwrap();
    assert!(!b.is_dirty(), "the agent already wrote the file");
    let hunks = b.hunks("s1");
    assert_eq!(hunks.len(), 1);
    assert_eq!((hunks[0].base_lines.clone(), hunks[0].current_lines.clone()), (1..2, 1..2));
    b.keep_hunk(&hunks[0]).unwrap();
    assert_eq!(b.sessions_in_review().count(), 0);
    assert_eq!(b.text(), "fn a() {}\nfn b2() {}\nfn c() {}\n");
}

#[test]
fn revert_one_hunk_keeps_the_other() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn A() {}\nfn b() {}\nfn C() {}\n").unwrap();
    let hunks = b.hunks("s1");
    assert_eq!(hunks.len(), 2);
    b.revert_hunk(&hunks[0]).unwrap();
    assert_eq!(b.text(), "fn a() {}\nfn b() {}\nfn C() {}\n");
    assert!(b.is_dirty(), "the revert still has to be saved");
    let left = b.hunks("s1");
    assert_eq!(left.len(), 1);
    assert_eq!(b.slice(left[0].current.clone()), "fn C() {}\n");
    // The first hunk list is stale now.
    assert_eq!(b.keep_hunk(&hunks[1]), Err(EditError::StaleHunk));
}

#[test]
fn user_edits_outside_hunks_fold_into_the_baseline() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn a() {}\nfn B() {}\nfn c() {}\n").unwrap();
    // The user edits line 3, which the agent did not touch.
    let at = b.text().find("fn c").unwrap();
    b.edit(Author::User, [Change::new(at..at + 4, "fn z")]).unwrap();
    let hunks = b.hunks("s1");
    assert_eq!(hunks.len(), 1, "only the agent's line is a hunk: {hunks:?}");
    assert_eq!(b.baseline("s1").unwrap(), "fn a() {}\nfn b() {}\nfn z() {}\n");
}

#[test]
fn revert_of_a_deletion_restores_the_lines() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn a() {}\nfn c() {}\n").unwrap();
    let h = b.hunks("s1");
    assert_eq!(h.len(), 1);
    assert!(h[0].current.is_empty());
    b.revert_all("s1").unwrap();
    assert_eq!(b.text(), BASE);
    assert_eq!(b.sessions_in_review().count(), 0);
}

#[test]
fn two_sessions_review_apart() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn A() {}\nfn b() {}\nfn c() {}\n").unwrap();
    let now = b.text();
    b.apply_external(agent("s2"), &now, "fn A() {}\nfn b() {}\nfn C() {}\n").unwrap();
    assert_eq!(b.hunks("s1").len(), 1, "s2's change is not s1's");
    assert_eq!(b.hunks("s2").len(), 1, "s1's change predates s2's baseline");
    b.revert_all("s2").unwrap();
    assert_eq!(b.text(), "fn A() {}\nfn b() {}\nfn c() {}\n");
    assert_eq!(b.hunks("s1").len(), 1);
}

#[test]
fn undoing_the_agent_closes_its_review() {
    let mut b = Buffer::new(BASE);
    b.apply_external(agent("s1"), BASE, "fn a() {}\nfn B() {}\nfn c() {}\n").unwrap();
    b.undo(&agent("s1")).unwrap();
    assert_eq!(b.text(), BASE);
    assert_eq!(b.sessions_in_review().count(), 0);
}

/// Small seeded generator, so the randomized tests are reproducible.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

fn random_change(b: &Buffer, rng: &mut Lcg) -> Change {
    let text = b.text();
    let len = text.len();
    let start = rng.next(len + 1);
    let end = (start + rng.next(6)).min(len);
    let words = ["x", "yy\n", "", "zz", "\n", "é"];
    let mut r = start..end;
    while !text.is_char_boundary(r.start) { r.start -= 1 }
    while !text.is_char_boundary(r.end) { r.end += 1 }
    Change::new(r, words[rng.next(words.len())])
}

#[test]
fn randomized_undo_everything_restores_the_original() {
    for seed in 0..200 {
        let mut rng = Lcg(seed);
        let original = "line one\nline two\nline three\n";
        let mut b = Buffer::new(original);
        for _ in 0..12 {
            let c = random_change(&b, &mut rng);
            b.edit(Author::User, [c]).unwrap();
        }
        let edited = b.text();
        while b.undo(&Author::User).unwrap().is_some() {}
        assert_eq!(b.text(), original, "seed {seed}");
        while b.redo(&Author::User).unwrap().is_some() {}
        assert_eq!(b.text(), edited, "seed {seed}: redo");
    }
}

#[test]
fn randomized_revert_all_leaves_no_hunks() {
    for seed in 0..200 {
        let mut rng = Lcg(seed);
        let mut b = Buffer::new("alpha\nbeta\ngamma\ndelta\nepsilon\n");
        for i in 0..10 {
            let author = if i % 3 == 0 { Author::User } else { agent("s1") };
            let c = random_change(&b, &mut rng);
            b.edit(author, [c]).unwrap();
        }
        b.revert_all("s1").unwrap();
        assert!(b.hunks("s1").is_empty(), "seed {seed}: {:?}", b.hunks("s1"));
        if let Some(base) = b.baseline("s1") {
            assert_eq!(base, b.text(), "seed {seed}");
        }
    }
}
