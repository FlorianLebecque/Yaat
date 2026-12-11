//! What Stele needs from the crate (contract C0): token spans, element
//! occurrences, the line of a relation, and rename. Public API only.

use std::path::PathBuf;

use yaat_c4::lexer::{lex, Tok};
use yaat_c4::model::{Model, Occurrence, Source};
use yaat_c4::parse;
use yaat_c4::rename::{rename, RenameError};

// ---------------------------------------------------------------- helpers

fn model(files: &[&str]) -> Model {
    Model::build(files.iter().enumerate().map(|(i, s)| (PathBuf::from(format!("f{i}.c4")), parse::parse(s))).collect())
}

fn sources(files: &[&str]) -> Vec<(PathBuf, String)> {
    files.iter().enumerate().map(|(i, s)| (PathBuf::from(format!("f{i}.c4")), s.to_string())).collect()
}

fn build(srcs: &[(PathBuf, String)]) -> Model {
    Model::build(srcs.iter().map(|(p, s)| (p.clone(), parse::parse(s))).collect())
}

/// The occurrences of `fqn` as `(file, line)`, after checking that each span
/// slices back to exactly the element's name and that the line is the span's.
fn at(files: &[&str], fqn: &str) -> Vec<(usize, u32)> {
    let m = model(files);
    assert!(m.problems.is_empty(), "{:?}", m.problems);
    let id = m.element(fqn).unwrap_or_else(|| panic!("no element {fqn}"));
    let name = m.elements[id].name.clone();
    let occ = m.occurrences(id);
    check_occurrences(files, &occ, &name);
    occ.iter().map(|o| (o.file, o.line)).collect()
}

fn check_occurrences(files: &[&str], occ: &[Occurrence], name: &str) {
    for o in occ {
        let src = files[o.file];
        assert_eq!(&src[o.span.clone()], name, "{o:?}");
        let line = src[..o.span.start].matches('\n').count() as u32 + 1;
        assert_eq!(o.line, line, "{o:?}");
    }
    let keys: Vec<_> = occ.iter().map(|o| (o.file, o.span.start)).collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]), "sorted, no duplicates: {occ:?}");
}

fn f0(lines: &[(u32, usize)]) -> Vec<(usize, u32)> {
    lines.iter().map(|&(l, f)| (f, l)).collect()
}

fn lines0(lines: &[u32]) -> Vec<(usize, u32)> {
    lines.iter().map(|&l| (0, l)).collect()
}

// ------------------------------------------------------------- A: tokens

#[test]
fn spans_slice_back_to_ident_str_and_tag() {
    let src = "model { a = x 'The A' #external }\n";
    let toks = lex(src);
    let mut seen = 0;
    for t in &toks {
        let text = &src[t.span.clone()];
        match &t.tok {
            Tok::Ident(n) => {
                assert_eq!(text, n);
                seen += 1;
            }
            Tok::Str(_) => {
                assert_eq!(text, "'The A'", "a string covers its quotes");
                seen += 1;
            }
            Tok::Tag(_) => {
                assert_eq!(text, "#external", "a tag covers its #");
                seen += 1;
            }
            _ => {}
        }
    }
    assert_eq!(seen, 5, "model a x 'The A' #external: {toks:?}");
}

#[test]
fn spans_of_double_quoted_strings_and_operators() {
    let src = "a -> b \"two\" <-> c";
    let toks = lex(src);
    let texts: Vec<&str> = toks.iter().map(|t| &src[t.span.clone()]).collect();
    assert_eq!(texts, ["a", "->", "b", "\"two\"", "<->", "c"]);
}

#[test]
fn spans_are_byte_offsets_after_non_ascii_text() {
    let src = "model {\n  ed = x 'Éditeur ✓' \n  z = y 'né' #tag\n}\n";
    let toks = lex(src);
    for t in &toks {
        // slicing must not panic, and the slice must be non-empty
        assert!(!src[t.span.clone()].is_empty(), "{t:?}");
    }
    let z = toks.iter().find(|t| t.tok == Tok::Ident("z".into())).unwrap();
    assert_eq!(&src[z.span.clone()], "z");
    assert_eq!(z.span.start, src.find("z =").unwrap(), "a byte offset, not a char index");
    let title = toks.iter().find(|t| t.tok == Tok::Str("Éditeur ✓".into())).unwrap();
    assert_eq!(&src[title.span.clone()], "'Éditeur ✓'");
    let tag = toks.iter().find(|t| matches!(t.tok, Tok::Tag(_))).unwrap();
    assert_eq!(&src[tag.span.clone()], "#tag");
    assert_eq!(tag.span.start, src.find("#tag").unwrap());
}

#[test]
fn lines_are_unchanged_by_spans() {
    let src = "a\n'multi\nline' b\n\n  c";
    let toks = lex(src);
    let lines: Vec<(String, u32)> = toks.iter().map(|t| (src[t.span.clone()].to_string(), t.line)).collect();
    assert_eq!(
        lines,
        [("a".to_string(), 1), ("'multi\nline'".to_string(), 2), ("b".to_string(), 3), ("c".to_string(), 5)]
    );
}

// ------------------------------------------------------ B: occurrences

#[test]
fn declaration_in_both_forms() {
    let src = "model {\n  a = x 'A'\n  x b 'B'\n}\n";
    assert_eq!(at(&[src], "a"), lines0(&[2]));
    assert_eq!(at(&[src], "b"), lines0(&[3]));
    let m = model(&[src]);
    let o = &m.occurrences(m.element("b").unwrap())[0];
    assert_eq!(o.span.start, src.find(" b ").unwrap() + 1);
    assert_eq!(o.file, 0);
}

#[test]
fn full_relation_endpoints() {
    let src = "model {\n  a = x\n  b = x\n  c = x\n  a -> b 'one'\n  c -> a\n}\n";
    assert_eq!(at(&[src], "a"), lines0(&[2, 5, 6]));
    assert_eq!(at(&[src], "b"), lines0(&[3, 5]));
    assert_eq!(at(&[src], "c"), lines0(&[4, 6]));
}

#[test]
fn each_segment_of_a_dotted_path_names_its_own_ancestor() {
    let src = "model {\n  top = x {\n    mid = x {\n      leaf = x\n    }\n  }\n  other = x\n  other -> top.mid.leaf\n}\n";
    assert_eq!(at(&[src], "top"), lines0(&[2, 8]));
    assert_eq!(at(&[src], "top.mid"), lines0(&[3, 8]));
    assert_eq!(at(&[src], "top.mid.leaf"), lines0(&[4, 8]));
    let m = model(&[src]);
    let o = m.occurrences(m.element("top.mid").unwrap());
    assert_eq!(o[1].span.start, src.find("top.mid.leaf").unwrap() + "top.".len());
    // the three occurrences on line 8 are three different spans
    let spans: Vec<_> = ["top", "top.mid", "top.mid.leaf"]
        .iter()
        .map(|f| m.occurrences(m.element(f).unwrap()).last().unwrap().span.clone())
        .collect();
    assert!(spans[0].end < spans[1].start && spans[1].end < spans[2].start, "{spans:?}");
}

#[test]
fn short_names_resolved_from_the_enclosing_element() {
    let src = "model {\n  s = x {\n    p = x\n    q = x\n    p -> q 'in body'\n  }\n  t = x\n  t -> s.p\n}\n";
    assert_eq!(at(&[src], "s.p"), lines0(&[3, 5, 8]));
    assert_eq!(at(&[src], "s.q"), lines0(&[4, 5]));
    assert_eq!(at(&[src], "s"), lines0(&[2, 8]));
}

#[test]
fn source_less_relation_names_only_its_target() {
    let src = "model {\n  s = x {\n    api = x {\n      -> db 'reads'\n    }\n    db = x\n  }\n}\n";
    assert_eq!(at(&[src], "s.api"), lines0(&[3]), "the enclosing element is not named");
    assert_eq!(at(&[src], "s.db"), lines0(&[4, 6]));
    let m = model(&[src]);
    assert_eq!(m.relations.len(), 1);
}

#[test]
fn extend_targets() {
    let src = "model {\n  s = x { a = x }\n  extend s.a {\n    n = x\n  }\n}\n";
    assert_eq!(at(&[src], "s"), lines0(&[2, 3]));
    assert_eq!(at(&[src], "s.a"), lines0(&[2, 3]));
    assert_eq!(at(&[src], "s.a.n"), lines0(&[4]));
}

#[test]
fn view_of_names_its_element() {
    let src = "model {\n  s = x { a = x }\n}\nviews {\n  view v of s.a {\n    include *\n  }\n}\n";
    assert_eq!(at(&[src], "s"), lines0(&[2, 5]));
    assert_eq!(at(&[src], "s.a"), lines0(&[2, 5]));
}

#[test]
fn include_and_exclude_predicates_with_selectors() {
    let src = "model {
  a = x { b = x }
  c = x
  d = x
  e = x
}
views {
  view v {
    include a
    include c.*
    include d.**
    exclude e._
    include a.b
  }
}
";
    assert_eq!(at(&[src], "a"), lines0(&[2, 9, 13]));
    assert_eq!(at(&[src], "a.b"), lines0(&[2, 13]));
    assert_eq!(at(&[src], "c"), lines0(&[3, 10]));
    assert_eq!(at(&[src], "d"), lines0(&[4, 11]));
    assert_eq!(at(&[src], "e"), lines0(&[5, 12]));
    // the selector is not part of the name
    let m = model(&[src]);
    let o = m.occurrences(m.element("c").unwrap());
    assert_eq!(&src[o[1].span.end..o[1].span.end + 2], ".*");
}

#[test]
fn relation_predicates_both_sides() {
    let src = "model {
  a = x
  b = x
  c = x
  d = x
  e = x
}
views {
  view v {
    include a -> b
    include -> c
    include d ->
    include -> e ->
  }
}
";
    assert_eq!(at(&[src], "a"), lines0(&[2, 10]));
    assert_eq!(at(&[src], "b"), lines0(&[3, 10]));
    assert_eq!(at(&[src], "c"), lines0(&[4, 11]));
    assert_eq!(at(&[src], "d"), lines0(&[5, 12]));
    assert_eq!(at(&[src], "e"), lines0(&[6, 13]));
}

#[test]
fn relation_predicates_with_selectors_and_paths() {
    let src = "model {
  s = x { a = x }
  t = x { b = x }
}
views {
  view v {
    include s.a.* -> t.b
  }
}
";
    assert_eq!(at(&[src], "s"), lines0(&[2, 7]));
    assert_eq!(at(&[src], "s.a"), lines0(&[2, 7]));
    assert_eq!(at(&[src], "t"), lines0(&[3, 7]));
    assert_eq!(at(&[src], "t.b"), lines0(&[3, 7]));
}

#[test]
fn dynamic_view_steps() {
    let src = "model {
  a = x
  b = x { c = x }
}
views {
  dynamic view flow {
    a -> b.c 'request'
    b.c -> a 'response'
  }
}
";
    assert_eq!(at(&[src], "a"), lines0(&[2, 7, 8]));
    assert_eq!(at(&[src], "b"), lines0(&[3, 7, 8]));
    assert_eq!(at(&[src], "b.c"), lines0(&[3, 7, 8]));
}

const DEPLOY_SPEC: &str = "specification {\n  element x\n  deploymentNode node\n}\n";

#[test]
fn deployment_instance_of_but_not_node_names() {
    let src = format!(
        "{DEPLOY_SPEC}model {{
  s = x {{ api = x }}
  api2 = x
}}
deployment {{
  prod = node {{
    api = instanceOf s.api
    instanceOf api2
    api -> api
  }}
}}
"
    );
    // the spec is 4 lines, the model starts at line 5
    let src = src.as_str();
    assert_eq!(at(&[src], "s.api"), lines0(&[6, 11]), "the node `api` and its relation are deployment names");
    assert_eq!(at(&[src], "s"), lines0(&[6, 11]));
    assert_eq!(at(&[src], "api2"), lines0(&[7, 12]));
    let m = model(&[src]);
    assert!(m.deploy_node("prod.api").is_some());
}

#[test]
fn deployment_node_named_like_an_element_is_not_an_occurrence() {
    let src = format!(
        "{DEPLOY_SPEC}model {{\n  a = x\n}}\ndeployment {{\n  a = node {{\n    instanceOf a\n  }}\n}}\n"
    );
    // element a on line 6; the deployment node `a` (line 9) does not count, instanceOf a (line 10) does
    assert_eq!(at(&[src.as_str()], "a"), lines0(&[6, 10]));
}

#[test]
fn occurrences_across_two_files_carry_the_file_index() {
    let f0s = "model {\n  s = x { a = x }\n}\n";
    let f1s = "model {\n  t = x\n  t -> s.a\n  s.a -> t\n}\nviews {\n  view v of s { include s.a }\n}\n";
    let files = [f0s, f1s];
    assert_eq!(at(&files, "s.a"), f0(&[(2, 0), (3, 1), (4, 1), (7, 1)]));
    assert_eq!(at(&files, "s"), f0(&[(2, 0), (3, 1), (4, 1), (7, 1), (7, 1)]));
    assert_eq!(at(&files, "t"), f0(&[(2, 1), (3, 1), (4, 1)]));
    // and reversed file order
    let files = [f1s, f0s];
    let m = model(&files);
    let o = m.occurrences(m.element("s.a").unwrap());
    assert_eq!(o.iter().map(|o| (o.file, o.line)).collect::<Vec<_>>(), f0(&[(3, 0), (4, 0), (7, 0), (2, 1)]));
}

#[test]
fn extend_in_another_file_names_the_element_there() {
    let files = ["model { s = x }\n", "model {\n  extend s {\n    n = x\n  }\n}\n"];
    assert_eq!(at(&files, "s"), f0(&[(1, 0), (2, 1)]));
    assert_eq!(at(&files, "s.n"), f0(&[(3, 1)]));
}

#[test]
fn occurrences_are_sorted_with_several_per_line() {
    let src = "model {\n  a = x\n  b = x\n  a -> a\n  b -> a\n}\nviews { view v { include a, a } }\n";
    let m = model(&[src]);
    let id = m.element("a").unwrap();
    let occ = m.occurrences(id);
    check_occurrences(&[src], &occ, "a");
    assert_eq!(occ.len(), 6, "{occ:?}");
    assert_eq!(occ[1].line, 4);
    assert_eq!(occ[2].line, 4);
    assert_ne!(occ[1].span, occ[2].span);
}

#[test]
fn unresolved_references_give_no_occurrence() {
    let src = "model {\n  a = x\n  c = x\n  nope.a -> c\n}\nviews { view v { include ghost.a } }\n";
    let m = model(&[src]);
    assert!(!m.problems.is_empty());
    let a = m.element("a").unwrap();
    let occ = m.occurrences(a);
    assert_eq!(occ.iter().map(|o| o.line).collect::<Vec<_>>(), [2], "{occ:?}");
}

#[test]
fn ambiguous_short_names_give_no_occurrence() {
    let src = "model {\n  a = x { n = x }\n  b = x { n = x }\n  a -> n\n}\n";
    let m = model(&[src]);
    for f in ["a.n", "b.n"] {
        let occ = m.occurrences(m.element(f).unwrap());
        assert_eq!(occ.len(), 1, "{f}: {occ:?}");
    }
}

#[test]
fn every_occurrence_slices_to_its_elements_name() {
    let files = [
        "specification { element x \n deploymentNode node }\nmodel {\n  top = x 'Éditeur ✓' {\n    inner = x 'Ü'\n    -> top2\n  }\n  x top2 'né'\n  top.inner -> top2\n}\n",
        "model { extend top { more = x }\n more -> top.inner }\nviews { view v of top { include inner, more -> top2, top.* } }\ndeployment { env = node { instanceOf top } }",
    ];
    let m = model(&files);
    assert!(m.problems.is_empty(), "{:?}", m.problems);
    let mut total = 0;
    for (id, e) in m.elements.iter().enumerate() {
        let occ = m.occurrences(id);
        assert!(!occ.is_empty(), "{} has at least its declaration", e.fqn);
        check_occurrences(&files, &occ, &e.name);
        total += occ.len();
    }
    assert!(total >= 12, "{total}");
}

// ---------------------------------------------------- C: relation lines

#[test]
fn relation_at_gives_file_and_line() {
    let files = [
        "model {\n  a = x {\n    -> b 'in body'\n  }\n  b = x\n}\n",
        "model {\n\n  a -> b 'one'\n\n\n  b -> a 'two'\n}\n",
    ];
    let m = model(&files);
    assert!(m.problems.is_empty(), "{:?}", m.problems);
    let by_title: Vec<(Option<&str>, Source)> = m.relations.iter().map(|r| (r.title.as_deref(), r.at)).collect();
    assert_eq!(by_title.len(), 3);
    assert!(by_title.contains(&(Some("in body"), Source { file: 0, line: 3 })), "{by_title:?}");
    assert!(by_title.contains(&(Some("one"), Source { file: 1, line: 3 })), "{by_title:?}");
    assert!(by_title.contains(&(Some("two"), Source { file: 1, line: 6 })), "{by_title:?}");
    // source and target stay element ids
    let r = m.relations.iter().find(|r| r.title.as_deref() == Some("one")).unwrap();
    assert_eq!((r.source, r.target), (m.element("a").unwrap(), m.element("b").unwrap()));
}

#[test]
fn bidirectional_relation_is_written_at_one_line() {
    let m = model(&["model {\n  a = x\n  b = x\n\n  a <-> b 'sync'\n}\n"]);
    assert_eq!(m.relations.len(), 2);
    assert!(m.relations.iter().all(|r| r.at == Source { file: 0, line: 5 }), "{:?}", m.relations);
}

#[test]
fn deploy_relation_at_gives_file_and_line() {
    let files = [
        "specification { element x\n deploymentNode node }\nmodel { s = x { api = x\n db = x } }\n",
        "deployment {\n  env = node {\n    a = instanceOf s.api\n    b = instanceOf s.db\n\n    a -> b 'local'\n  }\n}\n",
    ];
    let m = model(&files);
    assert!(m.problems.is_empty(), "{:?}", m.problems);
    assert_eq!(m.deploy_relations.len(), 1);
    assert_eq!(m.deploy_relations[0].at, Source { file: 1, line: 6 });
}

// ------------------------------------------------------------- D: rename

const R0: &str = "specification {
  element system
  element container
  deploymentNode node
}
model {
  cloud = system 'Cloud' {
    api = container 'API' {
      -> db 'reads'
      worker = container 'Worker'
    }
    db = container 'DB'
  }
  mail = system 'Mail'
  cloud.api -> mail 'sends'
}
";

const R1: &str = "model {
  extend cloud.api {
    cache = container 'Cache'
  }
  mail -> api.worker 'notifies'
  api -> cloud.db 'stores'
  cloud.api.cache -> mail
}
views {
  view v of cloud.api {
    include *, api.*, api.**, -> api ->
    exclude api.worker
  }
  dynamic view flow {
    mail -> api 'call'
    api -> cloud.api.worker 'delegate'
  }
}
deployment {
  prod = node {
    gw = instanceOf cloud.api
    instanceOf mail
    gw -> gw
  }
}
";

const R2: &str = "model { unrelated = system 'Unrelated' }\n";

/// The new text a rename should give: the old text with every occurrence span replaced.
fn expected(srcs: &[(PathBuf, String)], fqn: &str, new_name: &str) -> Vec<(usize, String)> {
    let m = build(srcs);
    let occ = m.occurrences(m.element(fqn).unwrap());
    let mut out = Vec::new();
    for (i, (_, text)) in srcs.iter().enumerate() {
        let mut mine: Vec<_> = occ.iter().filter(|o| o.file == i).collect();
        if mine.is_empty() {
            continue;
        }
        mine.sort_by_key(|o| o.span.start);
        let mut t = text.clone();
        for o in mine.iter().rev() {
            t.replace_range(o.span.clone(), new_name);
        }
        out.push((i, t));
    }
    out
}

fn apply(srcs: &[(PathBuf, String)], changed: &[(usize, String)]) -> Vec<(PathBuf, String)> {
    let mut out = srcs.to_vec();
    for (i, t) in changed {
        out[*i].1 = t.clone();
    }
    out
}

fn rel_set(m: &Model, map: &dyn Fn(&str) -> String) -> Vec<(String, String, Option<String>)> {
    let mut v: Vec<_> = m
        .relations
        .iter()
        .map(|r| (map(&m.elements[r.source].fqn), map(&m.elements[r.target].fqn), r.title.clone()))
        .collect();
    v.sort();
    v
}

#[test]
fn rename_nested_element_across_files() {
    let srcs = sources(&[R0, R1, R2]);
    let old = build(&srcs);
    assert!(old.problems.is_empty(), "{:?}", old.problems);

    let out = rename(&srcs, "cloud.api", "gateway").unwrap();
    assert_eq!(out, expected(&srcs, "cloud.api", "gateway"));
    assert_eq!(out.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 1], "index order, unchanged file 2 omitted");

    let new_srcs = apply(&srcs, &out);
    let new = build(&new_srcs);
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    assert_eq!(new.elements.len(), old.elements.len());
    assert_eq!(new.relations.len(), old.relations.len());
    assert_eq!(new.views.len(), old.views.len());
    assert_eq!(new.views, old.views, "views point at the same elements");

    for f in ["cloud.api", "cloud.api.worker", "cloud.api.cache"] {
        assert!(old.element(f).is_some());
        assert!(new.element(f).is_none(), "{f} is gone");
    }
    for f in ["cloud.gateway", "cloud.gateway.worker", "cloud.gateway.cache", "cloud.db", "mail", "cloud"] {
        assert!(new.element(f).is_some(), "{f}");
    }
    assert_eq!(new.element("cloud.gateway"), old.element("cloud.api"));
    assert_eq!(new.elements[new.element("cloud.gateway").unwrap()].name, "gateway");
    assert_eq!(new.elements[new.element("cloud.gateway").unwrap()].title, "API", "titles are kept");

    let map = |f: &str| {
        if f == "cloud.api" || f.starts_with("cloud.api.") {
            format!("cloud.gateway{}", &f["cloud.api".len()..])
        } else {
            f.to_string()
        }
    };
    assert_eq!(rel_set(&old, &map), rel_set(&new, &|f| f.to_string()));
    assert_eq!(new.deployment.iter().map(|d| d.instance_of).collect::<Vec<_>>(), old.deployment.iter().map(|d| d.instance_of).collect::<Vec<_>>());
    assert_eq!(new.deploy_relations.len(), old.deploy_relations.len());
}

#[test]
fn rename_changes_only_the_names_byte_for_byte() {
    let a = "model {\n  s = x 'S' {\n    old = x 'Old'\n    -> t\n  }\n  t = x\n  t -> s.old 'uses'\n}\n";
    let b = "views { view v of s { include s.old } }\n";
    let srcs = sources(&[a, b]);
    let out = rename(&srcs, "s.old", "fresh").unwrap();
    let want_a = "model {\n  s = x 'S' {\n    fresh = x 'Old'\n    -> t\n  }\n  t = x\n  t -> s.fresh 'uses'\n}\n";
    let want_b = "views { view v of s { include s.fresh } }\n";
    assert_eq!(out, [(0, want_a.to_string()), (1, want_b.to_string())]);
}

#[test]
fn rename_a_top_level_element_with_children_renames_every_path_segment() {
    let a = "model {\n  cloud = x { api = x }\n  dev = x\n  dev -> cloud.api\n}\n";
    let srcs = sources(&[a]);
    let out = rename(&srcs, "cloud", "platform").unwrap();
    assert_eq!(out, [(0, "model {\n  platform = x { api = x }\n  dev = x\n  dev -> platform.api\n}\n".to_string())]);
    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    assert!(new.element("platform.api").is_some());
    assert!(new.element("cloud").is_none());
}

#[test]
fn rename_with_the_source_less_relation_form() {
    let a = "model {\n  s = x {\n    api = x { -> db }\n    db = x\n  }\n}\n";
    let srcs = sources(&[a]);
    let out = rename(&srcs, "s.db", "store").unwrap();
    assert_eq!(out, [(0, "model {\n  s = x {\n    api = x { -> store }\n    store = x\n  }\n}\n".to_string())]);
    // renaming the element whose body holds the relation leaves the relation alone
    let out = rename(&srcs, "s.api", "front").unwrap();
    assert_eq!(out, [(0, "model {\n  s = x {\n    front = x { -> db }\n    db = x\n  }\n}\n".to_string())]);
}

#[test]
fn rename_keeps_non_ascii_text_intact() {
    let a = "model {\n  ed = x 'Éditeur ✓'\n  old = x 'Ünï'\n  old -> ed 'à ✓'\n}\n";
    let srcs = sources(&[a]);
    let out = rename(&srcs, "old", "new").unwrap();
    assert_eq!(out, [(0, "model {\n  ed = x 'Éditeur ✓'\n  new = x 'Ünï'\n  new -> ed 'à ✓'\n}\n".to_string())]);
}

#[test]
fn rename_does_not_touch_substrings_or_strings() {
    let a = "model {
  api = x 'api gateway'
  apiary = x 'The api'
  rapid = x
  my-api = x 'api'
  api_2 = x
  rapid -> api 'calls api'
  apiary -> my-api
  api_2 -> api
}
";
    let srcs = sources(&[a]);
    let out = rename(&srcs, "api", "gw").unwrap();
    let want = "model {
  gw = x 'api gateway'
  apiary = x 'The api'
  rapid = x
  my-api = x 'api'
  api_2 = x
  rapid -> gw 'calls api'
  apiary -> my-api
  api_2 -> gw
}
";
    assert_eq!(out, [(0, want.to_string())]);
    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
}

#[test]
fn rename_to_names_with_dash_digit_and_underscore() {
    let srcs = sources(&["model { a = x\n b = x\n b -> a }\n"]);
    for n in ["my-name", "_x", "a1", "Z9_-z", "ab"] {
        let out = rename(&srcs, "a", n).unwrap_or_else(|e| panic!("{n}: {e:?}"));
        let new = build(&apply(&srcs, &out));
        assert!(new.element(n).is_some(), "{n}");
        assert!(new.problems.is_empty(), "{n}: {:?}", new.problems);
    }
}

#[test]
fn rename_to_the_same_name_is_empty() {
    let srcs = sources(&[R0, R1]);
    assert_eq!(rename(&srcs, "cloud.api", "api"), Ok(vec![]));
    assert_eq!(rename(&srcs, "mail", "mail"), Ok(vec![]));
}

#[test]
fn rename_not_found() {
    let srcs = sources(&[R0, R1]);
    assert_eq!(rename(&srcs, "cloud.ghost", "x1"), Err(RenameError::NotFound));
    assert_eq!(rename(&srcs, "ghost", "x1"), Err(RenameError::NotFound));
    assert_eq!(rename(&srcs, "api", "x1"), Err(RenameError::NotFound), "a full name, not a short one");
    assert_eq!(rename(&srcs, "prod", "x1"), Err(RenameError::NotFound), "deployment nodes are not elements");
    assert_eq!(rename(&[], "a", "b"), Err(RenameError::NotFound));
}

#[test]
fn rename_invalid_names() {
    let srcs = sources(&[R0, R1]);
    for n in ["1abc", "-a", "a b", "a.b", "", "a'b", "é!", " a", "a\n"] {
        assert_eq!(rename(&srcs, "cloud.api", n), Err(RenameError::InvalidName), "{n:?}");
    }
}

#[test]
fn rename_collision_with_a_sibling() {
    let srcs = sources(&[R0, R1]);
    assert_eq!(rename(&srcs, "cloud.api", "db"), Err(RenameError::Collision));
    // `cache` is api's child, not its sibling: no Collision; the short names it makes ambiguous break (point 7)
    assert!(matches!(rename(&srcs, "cloud.api", "cache"), Err(RenameError::Breaks(_))));
    assert_eq!(rename(&srcs, "cloud.api.worker", "cache"), Err(RenameError::Collision), "a sibling added by extend");
}

#[test]
fn rename_collision_at_top_level() {
    let srcs = sources(&[R0, R1]);
    assert_eq!(rename(&srcs, "mail", "cloud"), Err(RenameError::Collision));
    assert_eq!(rename(&srcs, "cloud", "mail"), Err(RenameError::Collision));
    assert!(rename(&srcs, "mail", "post").is_ok());
}

#[test]
fn rename_collision_with_a_sibling_declared_in_another_file() {
    let srcs = sources(&["model { a = x }\n", "model { b = x }\n"]);
    assert_eq!(rename(&srcs, "a", "b"), Err(RenameError::Collision));
}

#[test]
fn rename_works_when_another_file_has_a_problem() {
    let broken = "model {\n  ghost -> nowhere\n  a = x\n  dup = x\n  dup = x\n}\nviews { view v { include missing } }\n";
    let srcs = sources(&["model { a = x\n b = x\n b -> a }\n", broken]);
    // `a` is declared in both files; rename the one that is unambiguous
    let m = build(&srcs);
    assert!(!m.problems.is_empty());
    let out = rename(&srcs, "b", "bee").unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].0, 0);
    assert_eq!(out[0].1, "model { a = x\n bee = x\n bee -> a }\n");
    let new = build(&apply(&srcs, &out));
    assert_eq!(new.problems.len(), m.problems.len(), "no new problem");
    assert!(new.element("bee").is_some());
}

#[test]
fn rename_with_a_problem_in_the_same_model_elsewhere() {
    let srcs = sources(&["model {\n  a = x\n  b = x\n  b -> a\n}\n", "model { c = x\n c -> nowhere }\nviews { view v { include ghost } }\n"]);
    let before = build(&srcs).problems.len();
    assert!(before > 0);
    let out = rename(&srcs, "a", "alpha").unwrap();
    assert_eq!(out, [(0, "model {\n  alpha = x\n  b = x\n  b -> alpha\n}\n".to_string())]);
    assert_eq!(build(&apply(&srcs, &out)).problems.len(), before);
}

#[test]
fn rename_returns_results_in_index_order_and_omits_unchanged_files() {
    let srcs = sources(&["model { z = x }\n", "model { a = x }\n", "model { b = x\n b -> a }\n", "model { y = x }\n", "views { view v { include a } }\n"]);
    let out = rename(&srcs, "a", "aa").unwrap();
    assert_eq!(out.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [1, 2, 4]);
    assert_eq!(out[0].1, "model { aa = x }\n");
    assert_eq!(out[1].1, "model { b = x\n b -> aa }\n");
    assert_eq!(out[2].1, "views { view v { include aa } }\n");
}

#[test]
fn rename_there_and_back_restores_the_texts() {
    let srcs = sources(&[R0, R1, R2]);
    let out = rename(&srcs, "cloud.api", "gateway").unwrap();
    let mid = apply(&srcs, &out);
    let back = rename(&mid, "cloud.gateway", "api").unwrap();
    assert_eq!(apply(&mid, &back), srcs);
}

// ------------------------------------- D6: unnamed deployment instances

const DEP: &str = "specification {
  element x
  deploymentNode node
}
model {
  cloud = x {
    api = x
    db = x
  }
}
deployment {
  prod = node {
    instanceOf cloud.api
    store = instanceOf cloud.db
    instanceOf cloud.db
    api -> store 'local'
    store -> prod.api 'back'
  }
}
views {
  deployment view dv { include prod.** }
}
";

fn deploy_shape(m: &Model) -> Vec<(String, Option<usize>)> {
    m.deployment.iter().map(|d| (d.fqn.clone(), d.instance_of)).collect()
}

fn deploy_rels(m: &Model) -> Vec<(String, String, Option<String>)> {
    m.deploy_relations
        .iter()
        .map(|r| (m.deployment[r.source].fqn.clone(), m.deployment[r.target].fqn.clone(), r.title.clone()))
        .collect()
}

#[test]
fn renaming_an_element_writes_the_old_name_on_its_unnamed_instance() {
    let srcs = sources(&[DEP]);
    let old = build(&srcs);
    assert!(old.problems.is_empty(), "{:?}", old.problems);
    assert!(old.deploy_node("prod.api").is_some());

    let out = rename(&srcs, "cloud.api", "gateway").unwrap();
    assert_eq!(out.len(), 1);
    let text = &out[0].1;
    assert!(text.contains("api = instanceOf cloud.gateway"), "the old name is written out:\n{text}");
    assert!(!text.contains("cloud.api"), "{text}");

    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    assert!(new.element("cloud.gateway").is_some());
    // the node keeps its name, so every deployment reference still resolves
    assert!(new.deploy_node("prod.api").is_some());
    assert!(new.deploy_node("prod.gateway").is_none());
    assert_eq!(deploy_shape(&new), deploy_shape(&old), "same nodes, same instanceOf ids");
    assert_eq!(deploy_rels(&new), deploy_rels(&old));
    assert_eq!(new.deploy_relations.len(), 2);
    assert_eq!(new.views, old.views);
    assert_eq!(new.relations.len(), old.relations.len());
}

#[test]
fn only_the_unnamed_instance_changes_in_deployment() {
    let srcs = sources(&[DEP]);
    let out = rename(&srcs, "cloud.api", "gateway").unwrap();
    let old_lines: Vec<&str> = DEP.lines().collect();
    let new_lines: Vec<&str> = out[0].1.lines().collect();
    assert_eq!(old_lines.len(), new_lines.len(), "no line added or removed");
    let diff: Vec<usize> = (0..old_lines.len()).filter(|&i| old_lines[i] != new_lines[i]).collect();
    // the model's `api = x` line (7) and the instance line (13)
    assert_eq!(diff, [6, 12], "{diff:?}");
    assert_eq!(new_lines[6], "    gateway = x");
    assert_eq!(new_lines[12].trim(), "api = instanceOf cloud.gateway");
    // named instances, unnamed instances of other elements and relations are untouched
    assert_eq!(new_lines[13], "    store = instanceOf cloud.db");
    assert_eq!(new_lines[14], "    instanceOf cloud.db");
    assert_eq!(new_lines[15], "    api -> store 'local'");
}

#[test]
fn renaming_an_ancestor_leaves_unnamed_instances_unnamed() {
    let srcs = sources(&[DEP]);
    let out = rename(&srcs, "cloud", "platform").unwrap();
    let text = &out[0].1;
    assert!(text.contains("    instanceOf platform.api\n"), "{text}");
    assert!(text.contains("    instanceOf platform.db\n"), "{text}");
    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    assert!(new.deploy_node("prod.api").is_some());
}

#[test]
fn renaming_an_element_with_a_named_instance_changes_no_node_name() {
    let srcs = sources(&[DEP]);
    let out = rename(&srcs, "cloud.db", "store2").unwrap();
    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    let old = build(&srcs);
    assert_eq!(deploy_shape(&new), deploy_shape(&old));
    assert_eq!(deploy_rels(&new), deploy_rels(&old));
    // the second, unnamed instance of db now keeps the name `db`
    assert!(new.deploy_node("prod.db").is_some());
    assert!(out[0].1.contains("db = instanceOf cloud.store2"), "{}", out[0].1);
}

#[test]
fn unnamed_instance_in_another_file_is_fixed_there() {
    let model_src = "model { cloud = x { api = x } }\n";
    let dep_src = "specification { element x\n deploymentNode node }\ndeployment {\n  prod = node {\n    instanceOf cloud.api\n    api -> api\n  }\n}\n";
    let srcs = sources(&[model_src, dep_src]);
    let out = rename(&srcs, "cloud.api", "gateway").unwrap();
    assert_eq!(out.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [0, 1]);
    assert!(out[1].1.contains("api = instanceOf cloud.gateway"), "{}", out[1].1);
    let new = build(&apply(&srcs, &out));
    assert!(new.problems.is_empty(), "{:?}", new.problems);
    assert!(new.deploy_node("prod.api").is_some());
    assert_eq!(new.deploy_relations.len(), 1);
}

// ---------------------------------------------------- D7: Breaks

fn assert_breaks(srcs: &[(PathBuf, String)], fqn: &str, new_name: &str) -> Vec<String> {
    let before = srcs.to_vec();
    let r = rename(srcs, fqn, new_name);
    assert_eq!(srcs, &before[..], "the sources are not touched");
    match r {
        Err(RenameError::Breaks(msgs)) => {
            assert!(!msgs.is_empty(), "Breaks says what broke");
            msgs
        }
        other => panic!("expected Breaks, got {other:?}"),
    }
}

#[test]
fn rename_that_shadows_a_name_breaks() {
    // `-> w` in t means the top-level w; renaming w to n makes it mean t.n
    let srcs = sources(&["model {\n  t = x {\n    n = x\n    -> w\n  }\n  w = x\n}\n"]);
    assert!(build(&srcs).problems.is_empty());
    assert_breaks(&srcs, "w", "n");
}

#[test]
fn rename_that_shadows_in_another_file_breaks() {
    let srcs = sources(&["model {\n  t = x { n = x }\n  w = x\n}\n", "model {\n  extend t {\n    -> w\n  }\n}\n"]);
    assert!(build(&srcs).problems.is_empty(), "{:?}", build(&srcs).problems);
    assert_breaks(&srcs, "w", "n");
}

#[test]
fn rename_that_makes_a_short_name_ambiguous_breaks() {
    let srcs = sources(&["model {\n  a = x { m = x }\n  b = x { n = x }\n  z = x\n  z -> m\n}\n"]);
    let old = build(&srcs);
    assert!(old.problems.is_empty(), "{:?}", old.problems);
    assert_eq!(old.relations.len(), 1);
    assert_breaks(&srcs, "b.n", "m");
}

#[test]
fn rename_that_makes_a_view_reference_ambiguous_breaks() {
    let srcs = sources(&["model {\n  a = x { m = x }\n  b = x { n = x }\n}\nviews { view v { include m } }\n"]);
    assert!(build(&srcs).problems.is_empty());
    assert_breaks(&srcs, "b.n", "m");
}

#[test]
fn breaks_changes_nothing_and_the_same_sources_still_rename_to_a_good_name() {
    let srcs = sources(&["model {\n  a = x { m = x }\n  b = x { n = x }\n  z = x\n  z -> m\n}\n"]);
    let before = srcs.clone();
    assert_breaks(&srcs, "b.n", "m");
    assert_eq!(srcs, before);
    let out = rename(&srcs, "b.n", "k").unwrap();
    assert_eq!(out, [(0, "model {\n  a = x { m = x }\n  b = x { k = x }\n  z = x\n  z -> m\n}\n".to_string())]);
}

#[test]
fn breaks_is_reported_after_not_found_invalid_and_collision() {
    let srcs = sources(&["model {\n  t = x {\n    n = x\n    -> w\n  }\n  w = x\n}\n"]);
    assert_eq!(rename(&srcs, "ghost", "n"), Err(RenameError::NotFound));
    assert_eq!(rename(&srcs, "w", "1n"), Err(RenameError::InvalidName));
    assert_eq!(rename(&srcs, "t", "w"), Err(RenameError::Collision));
}

#[test]
fn old_problems_and_old_dropped_relations_do_not_count_as_breaks() {
    let srcs = sources(&["model {\n  a = x\n  b = x\n  a -> ghost\n  b -> a\n}\nviews { view v { include nowhere } }\n"]);
    let old = build(&srcs);
    assert!(!old.problems.is_empty());
    let out = rename(&srcs, "a", "alpha").unwrap();
    assert!(out[0].1.contains("b -> alpha"), "{}", out[0].1);
}
