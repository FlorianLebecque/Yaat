use super::*;
use crate::{Diagram, parse as parse_any};

pub(crate) fn chart(src: &str) -> Flowchart {
    match parse_any(src) {
        Diagram::Flowchart(f) => f,
        other => panic!("not a flowchart: {other:?}"),
    }
}

fn node<'a>(f: &'a Flowchart, id: &str) -> &'a Node {
    f.nodes.iter().find(|n| n.id == id).unwrap_or_else(|| panic!("no node {id}"))
}

fn ends(f: &Flowchart) -> Vec<(String, String)> {
    let name = |e: End| match e {
        End::Node(i) => f.nodes[i].id.clone(),
        End::Subgraph(i) => format!("[{}]", f.subgraphs[i].id),
    };
    f.edges.iter().map(|e| (name(e.from), name(e.to))).collect()
}

#[test]
fn directions() {
    assert_eq!(chart("graph TD\nA").direction, Direction::TopBottom);
    assert_eq!(chart("flowchart TB\nA").direction, Direction::TopBottom);
    assert_eq!(chart("flowchart BT\nA").direction, Direction::BottomTop);
    assert_eq!(chart("graph LR;A-->B").direction, Direction::LeftRight);
    assert_eq!(chart("flowchart RL\nA").direction, Direction::RightLeft);
    assert_eq!(chart("graph\nA").direction, Direction::TopBottom);
}

#[test]
fn every_shape() {
    let f = chart(
        "flowchart LR
                id1[This is the text in the box]
                id2(This is the text in the box)
                id3([This is the text in the box])
                id4[[This is the text in the box]]
                id5[(Database)]
                id6((This is the text in the circle))
                id7>This is the text in the box]
                id8{This is the text in the box}
                id9{{This is the text in the box}}
                id10[/This is the text in the box/]
                id11[\\This is the text in the box\\]
                id12[/Christmas\\]
                id13[\\Go shopping/]
                id14(((This is the text in the circle)))
                bare",
    );
    let shapes: Vec<Shape> = f.nodes.iter().map(|n| n.shape).collect();
    use Shape::*;
    assert_eq!(
        shapes,
        [
            Rect, Round, Stadium, Subroutine, Cylinder, Circle, Asymmetric, Rhombus, Hexagon, Parallelogram,
            ParallelogramAlt, Trapezoid, TrapezoidAlt, DoubleCircle, Rect
        ]
    );
    assert_eq!(node(&f, "id5").label, "Database");
    assert_eq!(node(&f, "id12").label, "Christmas");
    assert_eq!(node(&f, "bare").label, "bare");
    assert!(f.errors.is_empty(), "{:?}", f.errors);
}

#[test]
fn quoted_labels_and_line_breaks() {
    let f = chart("flowchart LR\n    id1[\"This is the (text) in the box\"]\n    A(\"a [b] {c}\") --> B[one<br>two<br/>three]");
    assert_eq!(node(&f, "id1").label, "This is the (text) in the box");
    assert_eq!(node(&f, "A").label, "a [b] {c}");
    assert_eq!(node(&f, "A").shape, Shape::Round);
    assert_eq!(node(&f, "B").label, "one\ntwo\nthree");
}

#[test]
fn a_later_mention_keeps_the_label() {
    let f = chart("graph TD\nA[Start] --> B{Is it?}\nB -->|Yes| C[OK]\nC --> D[Rethink]\nD --> B\nB ---->|No| E[End]");
    assert_eq!(f.nodes.len(), 5);
    assert_eq!(node(&f, "B").label, "Is it?");
    assert_eq!(node(&f, "B").shape, Shape::Rhombus);
    assert_eq!(f.edges[4].label.as_deref(), Some("No"));
    assert_eq!(f.edges[4].length, 3);
}

#[test]
fn link_kinds() {
    let f = chart(
        "flowchart LR
                A-->B
                A --- B
                A-.->B
                A-.-B
                A ==> B
                A===B
                A --o B
                A --x B
                A <--> B
                A o--o B
                A x--x B
                A ~~~ B
                A ---> B
                A -..-> B",
    );
    let kinds: Vec<(LineStyle, Marker, Marker, usize)> = f.edges.iter().map(|e| (e.style, e.start, e.end, e.length)).collect();
    use {LineStyle::*, Marker::*};
    assert_eq!(
        kinds,
        [
            (Solid, None, Arrow, 1),
            (Solid, None, None, 1),
            (Dotted, None, Arrow, 1),
            (Dotted, None, None, 1),
            (Thick, None, Arrow, 1),
            (Thick, None, None, 1),
            (Solid, None, Circle, 1),
            (Solid, None, Cross, 1),
            (Solid, Arrow, Arrow, 1),
            (Solid, Circle, Circle, 1),
            (Solid, Cross, Cross, 1),
            (Invisible, None, None, 1),
            (Solid, None, Arrow, 2),
            (Dotted, None, Arrow, 2),
        ]
    );
    assert_eq!(f.nodes.len(), 2);
    assert!(f.errors.is_empty(), "{:?}", f.errors);
}

#[test]
fn link_labels() {
    let f = chart(
        "flowchart LR
                A-- This is the text! ---B
                A---|This is the text|B
                A-->|text|B
                A-- text -->B
                A-. text .-> B
                A == text ==> B
                A -->|\"quoted | pipe\"| B
                A -- \"a -- b\" --> B",
    );
    let labels: Vec<Option<&str>> = f.edges.iter().map(|e| e.label.as_deref()).collect();
    let text = Some("text");
    assert_eq!(labels, [Some("This is the text!"), Some("This is the text"), text, text, text, text, Some("quoted | pipe"), Some("a -- b")]);
    assert_eq!(f.edges[0].end, Marker::None);
    assert_eq!(f.edges[3].end, Marker::Arrow);
    assert_eq!(f.edges[4].style, LineStyle::Dotted);
    assert_eq!(f.edges[5].style, LineStyle::Thick);
}

#[test]
fn chains_and_groups() {
    let f = chart("flowchart LR\n   A -- text --> B -- text2 --> C\n   a --> b & c--> d\n   E & F--> G & H");
    assert_eq!(
        ends(&f),
        [("A", "B"), ("B", "C"), ("a", "b"), ("a", "c"), ("b", "d"), ("c", "d"), ("E", "G"), ("E", "H"), ("F", "G"), ("F", "H")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
    );
    assert_eq!(f.edges[1].label.as_deref(), Some("text2"));
}

#[test]
fn styling_is_ignored() {
    let f = chart(
        "flowchart LR
                %% a comment
                A:::someclass --> B[Label]:::other
                classDef someclass fill:#f96
                class A,B someclass
                style A fill:#f9f,stroke:#333,stroke-width:4px
                linkStyle 0 stroke:#ff3,stroke-width:4px
                click A callback \"Tooltip\"
                accTitle: a title",
    );
    assert!(f.errors.is_empty(), "{:?}", f.errors);
    assert_eq!(ends(&f), [("A".to_string(), "B".to_string())]);
    assert_eq!(node(&f, "B").label, "Label");
}

#[test]
fn subgraphs() {
    let f = chart(
        "flowchart TB
                c1-->a2
                subgraph one
                a1-->a2
                end
                subgraph two [Second one]
                b1-->b2
                end
                subgraph \"Third\"
                c1-->c2
                end
                one --> two
                three --> two
                two --> c2",
    );
    let titles: Vec<(&str, &str)> = f.subgraphs.iter().map(|s| (s.id.as_str(), s.title.as_str())).collect();
    assert_eq!(titles, [("one", "one"), ("two", "Second one"), ("subGraph2", "Third")]);
    let names = |s: usize| f.subgraphs[s].nodes.iter().map(|&i| f.nodes[i].id.as_str()).collect::<Vec<_>>();
    assert_eq!(names(0), ["a1", "a2"]);
    assert_eq!(names(1), ["b1", "b2"]);
    assert_eq!(names(2), ["c1", "c2"]);
    let e = ends(&f);
    assert_eq!(e[4], ("[one]".to_string(), "[two]".to_string()));
    assert_eq!(e[5], ("three".to_string(), "[two]".to_string()));
    assert!(f.nodes.iter().all(|n| n.id != "one" && n.id != "two"));
}

#[test]
fn nested_subgraphs() {
    let f = chart(
        "flowchart LR
              subgraph TOP
                direction TB
                subgraph B1
                    direction RL
                    i1 -->f1
                end
                subgraph B2
                    direction BT
                    i2 -->f2
                end
              end
              A --> TOP --> B
              B1 --> B2",
    );
    assert!(f.errors.is_empty(), "{:?}", f.errors);
    assert_eq!(f.subgraphs[1].parent, Some(0));
    assert_eq!(f.subgraphs[2].parent, Some(0));
    assert!(f.subgraphs[0].nodes.is_empty());
    assert_eq!(f.subgraphs[1].nodes.len(), 2);
}

#[test]
fn errors_have_lines_and_the_rest_still_parses() {
    let f = chart("graph TD\nA --> B\nA --> \nC[unclosed\nend\nD --> E\nsubgraph x");
    let lines: Vec<usize> = f.errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, [3, 4, 5, 7]);
    assert_eq!(ends(&f), [("A", "B"), ("D", "E")].map(|(a, b)| (a.to_string(), b.to_string())));
}

#[test]
fn dashes_inside_ids_and_semicolons() {
    let f = chart("graph LR; my-node --> other_node; x-1-->y");
    assert_eq!(ends(&f), [("my-node", "other_node"), ("x-1", "y")].map(|(a, b)| (a.to_string(), b.to_string())));
}
