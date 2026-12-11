use super::*;
use crate::model::tests::SAMPLE;

fn sources(texts: &[&str]) -> Vec<(PathBuf, String)> {
    texts.iter().enumerate().map(|(i, t)| (PathBuf::from(format!("f{i}.c4")), t.to_string())).collect()
}

fn build(sources: &[(PathBuf, String)]) -> Model {
    Model::build(sources.iter().map(|(p, t)| (p.clone(), parse::parse(t))).collect())
}

fn apply(sources: &mut [(PathBuf, String)], changes: Vec<(usize, String)>) {
    for (i, text) in changes {
        sources[i].1 = text;
    }
}

/// Relations by full names.
fn relations(m: &Model) -> Vec<(String, String)> {
    m.relations.iter().map(|r| (m.elements[r.source].fqn.clone(), m.elements[r.target].fqn.clone())).collect()
}

#[test]
fn a_rename_follows_every_kind_of_reference() {
    let mut src = sources(&[SAMPLE]);
    let before = build(&src);
    assert!(before.problems.is_empty(), "{:?}", before.problems);
    let changes = rename(&src, "cloud.db", "store").unwrap();
    assert_eq!(changes.len(), 1);
    apply(&mut src, changes);
    let after = build(&src);
    assert!(after.problems.is_empty(), "{:?}", after.problems);
    assert!(after.element("cloud.store").is_some() && after.element("cloud.db").is_none());
    assert_eq!(after.elements.len(), before.elements.len());
    assert_eq!(after.views.len(), before.views.len());
    let renamed = |s: String| s.replace("cloud.db", "cloud.store");
    let expected: Vec<_> = relations(&before).into_iter().map(|(a, b)| (renamed(a), renamed(b))).collect();
    assert_eq!(relations(&after), expected);
    // Titles and the rest of the text stay as they were.
    assert_eq!(src[0].1, SAMPLE.replace("db = container", "store = container").replace("-> db 'reads'", "-> store 'reads'").replace("instanceOf db", "instanceOf store"));
}

#[test]
fn a_rename_reaches_descendants_paths_and_other_files() {
    let mut src = sources(&[
        "model { a = x { b = x { c = x } } }",
        "model { extend a.b { d = x \n d -> c } \n a.b.c -> a \n }\nviews { view v of a { include a.b.*, -> a.b ->, a.b._ } }",
    ]);
    let changes = rename(&src, "a.b", "q").unwrap();
    assert_eq!(changes.iter().map(|c| c.0).collect::<Vec<_>>(), [0, 1]);
    apply(&mut src, changes);
    assert_eq!(src[0].1, "model { a = x { q = x { c = x } } }");
    assert_eq!(
        src[1].1,
        "model { extend a.q { d = x \n d -> c } \n a.q.c -> a \n }\nviews { view v of a { include a.q.*, -> a.q ->, a.q._ } }"
    );
    let m = build(&src);
    assert!(m.problems.is_empty(), "{:?}", m.problems);
    assert!(m.element("a.q.c").is_some() && m.element("a.q.d").is_some());
}

#[test]
fn this_and_unresolved_references_are_left_alone() {
    let mut src = sources(&["model { a = x { b = x \n this -> b \n -> ghost.b } }"]);
    let changes = rename(&src, "a", "z").unwrap();
    apply(&mut src, changes);
    assert_eq!(src[0].1, "model { z = x { b = x \n this -> b \n -> ghost.b } }");
}

#[test]
fn errors_and_no_ops() {
    let src = sources(&["model { a = x { b = x \n c = x } \n d = x }"]);
    assert_eq!(rename(&src, "a.zz", "n"), Err(RenameError::NotFound));
    assert_eq!(rename(&src, "a.b", "c"), Err(RenameError::Collision));
    assert_eq!(rename(&src, "a", "d"), Err(RenameError::Collision));
    for bad in ["", "1a", "-a", "a b", "a.b", "a-", "a--b", "a'"] {
        assert_eq!(rename(&src, "a.b", bad), Err(RenameError::InvalidName), "{bad:?}");
    }
    assert_eq!(rename(&src, "a.b", "b"), Ok(vec![]));
    // The same name is fine under another parent.
    assert!(rename(&src, "a.b", "d").is_ok());
    assert!(rename(&src, "a.b", "x-y_1").is_ok());
}

#[test]
fn non_ascii_text_before_a_name_does_not_shift_the_edit() {
    let mut src = sources(&["model { é = x 'Ünï' \n a = x 'ü' \n a -> é }"]);
    let changes = rename(&src, "é", "e").unwrap();
    apply(&mut src, changes);
    assert_eq!(src[0].1, "model { e = x 'Ünï' \n a = x 'ü' \n a -> e }");
}

#[test]
fn an_unnamed_instance_keeps_its_name() {
    let mut src = sources(&[
        "model { cloud = x { api = x } \n db = x }\ndeployment { prod = node { instanceOf cloud.api \n d = instanceOf db \n api -> d } }",
    ]);
    let before = build(&src);
    assert!(before.problems.is_empty(), "{:?}", before.problems);
    let changes = rename(&src, "cloud.api", "gateway").unwrap();
    apply(&mut src, changes);
    assert_eq!(
        src[0].1,
        "model { cloud = x { gateway = x } \n db = x }\ndeployment { prod = node { api = instanceOf cloud.gateway \n d = instanceOf db \n api -> d } }"
    );
    let after = build(&src);
    assert!(after.problems.is_empty(), "{:?}", after.problems);
    assert_eq!(after.deploy_relations.len(), 1);
    // A named instance is not touched but for the reference.
    let changes = rename(&src, "db", "store").unwrap();
    assert!(changes[0].1.contains("d = instanceOf store"));
}

#[test]
fn a_rename_that_shadows_or_makes_a_name_ambiguous_changes_nothing() {
    // `p` resolves by being the only one; a second `p` makes it ambiguous.
    let src = sources(&["model { a = x { b = x \n -> p } \n c = x { p = x } \n d = x { q = x } }"]);
    let Err(RenameError::Breaks(why)) = rename(&src, "d.q", "p") else { panic!("expected Breaks") };
    assert!(why.iter().any(|m| m.contains("unknown element")), "{why:?}");
    assert!(why.iter().any(|m| m.contains("a -> c.p")), "{why:?}");
    // Problems the model already had do not count.
    let src = sources(&["model { a = x \n a -> ghost \n b = x }"]);
    assert!(rename(&src, "b", "c").is_ok());
}

#[test]
fn a_resolved_segment_is_named_even_when_its_relation_is_dropped() {
    let mut src = sources(&["model { a = x \n a -> ghost }"]);
    let m = build(&src);
    assert_eq!(m.relations.len(), 0);
    assert_eq!(m.occurrences(m.element("a").unwrap()).len(), 2);
    let changes = rename(&src, "a", "z").unwrap();
    apply(&mut src, changes);
    assert_eq!(src[0].1, "model { z = x \n z -> ghost }");
}
