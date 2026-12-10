//! A parsed Mermaid diagram as text an agent reads (Yaat's `mermaid_check`):
//! whether Yaat draws it, what it shows, the lines it could not read, and
//! those it draws but other Mermaid renderers reject.
//! Line numbers are offset by `first_line - 1`, so they point into the file
//! the diagram came from.

use std::fmt::Write;

use crate::{
    Diagram, ParseError,
    flowchart::{self, End, Flowchart, LineStyle, Shape},
    sequence::{Head, Item, NotePlace, Sequence},
};

/// `first_line`: the line of the file the diagram's source starts on.
pub fn diagram(d: &Diagram, first_line: usize) -> String {
    let mut out = String::new();
    let (errors, warnings) = match d {
        Diagram::Flowchart(f) => {
            flowchart_text(f, &mut out);
            (&f.errors, f.warnings.as_slice())
        }
        Diagram::Sequence(s) => {
            sequence_text(s, &mut out);
            (&s.errors, [].as_slice())
        }
        Diagram::Unsupported { kind } if kind.is_empty() => return "Empty: no diagram.\n".into(),
        Diagram::Unsupported { kind } => {
            return format!(
                "A `{kind}` diagram: Yaat does not draw this type, it shows the source. Use a flowchart or a sequence diagram.\n"
            );
        }
    };
    problems("Lines Yaat could not read (skipped in the drawing):", errors, first_line, &mut out);
    problems("Lines Yaat draws but other Mermaid renderers (GitHub, mermaid.js) reject:", warnings, first_line, &mut out);
    out
}

fn flowchart_text(f: &Flowchart, out: &mut String) {
    let direction = match f.direction {
        flowchart::Direction::TopBottom => "top to bottom",
        flowchart::Direction::BottomTop => "bottom to top",
        flowchart::Direction::LeftRight => "left to right",
        flowchart::Direction::RightLeft => "right to left",
    };
    let _ = writeln!(out, "A flowchart, {direction}: Yaat draws it.");
    let in_subgraph = |i: usize| f.subgraphs.iter().position(|s| s.nodes.contains(&i));
    out.push_str("Nodes:\n");
    for (i, n) in f.nodes.iter().enumerate() {
        let _ = write!(out, "- {}: {} ({})", n.id, n.label.replace('\n', " "), shape(n.shape));
        if let Some(s) = in_subgraph(i) {
            let _ = write!(out, " in {}", f.subgraphs[s].id);
        }
        out.push('\n');
    }
    for s in &f.subgraphs {
        let _ = write!(out, "Subgraph {}: {}", s.id, s.title);
        if let Some(p) = s.parent {
            let _ = write!(out, " in {}", f.subgraphs[p].id);
        }
        out.push('\n');
    }
    if f.edges.is_empty() {
        out.push_str("No edges.\n");
        return;
    }
    out.push_str("Edges:\n");
    let end = |e: End| match e {
        End::Node(i) => f.nodes[i].id.as_str(),
        End::Subgraph(i) => f.subgraphs[i].id.as_str(),
    };
    for e in &f.edges {
        let line = match e.style {
            LineStyle::Solid => "",
            LineStyle::Dotted => " (dotted)",
            LineStyle::Thick => " (thick)",
            LineStyle::Invisible => " (invisible)",
        };
        let _ = write!(out, "- {} -> {}{line}", end(e.from), end(e.to));
        if let Some(l) = &e.label {
            let _ = write!(out, ": {}", l.replace('\n', " "));
        }
        out.push('\n');
    }
}

fn shape(s: Shape) -> &'static str {
    match s {
        Shape::Rect => "box",
        Shape::Round => "rounded",
        Shape::Stadium => "stadium",
        Shape::Subroutine => "subroutine",
        Shape::Cylinder => "cylinder",
        Shape::Circle => "circle",
        Shape::DoubleCircle => "double circle",
        Shape::Rhombus => "decision",
        Shape::Hexagon => "hexagon",
        Shape::Parallelogram | Shape::ParallelogramAlt => "parallelogram",
        Shape::Trapezoid | Shape::TrapezoidAlt => "trapezoid",
        Shape::Asymmetric => "flag",
    }
}

fn sequence_text(s: &Sequence, out: &mut String) {
    out.push_str("A sequence diagram: Yaat draws it.\nParticipants: ");
    let names: Vec<String> =
        s.participants.iter().map(|p| if p.actor { format!("{} (actor)", p.label) } else { p.label.clone() }).collect();
    out.push_str(&names.join(", "));
    out.push('\n');
    let name = |i: usize| s.participants[i].label.as_str();
    let mut depth = 0;
    for item in &s.items {
        let indent = "  ".repeat(depth);
        match item {
            Item::Message(m) => {
                let arrow = match (m.dotted, m.head) {
                    (false, Head::None) => "->",
                    (true, Head::None) => "-->",
                    (false, Head::Arrow) => "->>",
                    (true, Head::Arrow) => "-->>",
                    (false, Head::Cross) => "-x",
                    (true, Head::Cross) => "--x",
                    (false, Head::Open) => "-)",
                    (true, Head::Open) => "--)",
                };
                let number = m.number.map(|n| format!("{n}. ")).unwrap_or_default();
                let _ = writeln!(out, "{indent}- {number}{} {arrow} {}: {}", name(m.from), name(m.to), m.text);
            }
            Item::Note(n) => {
                let place = match n.place {
                    NotePlace::LeftOf(p) => format!("left of {}", name(p)),
                    NotePlace::RightOf(p) => format!("right of {}", name(p)),
                    NotePlace::Over(a, b) if a == b => format!("over {}", name(a)),
                    NotePlace::Over(a, b) => format!("over {} and {}", name(a), name(b)),
                };
                let _ = writeln!(out, "{indent}- note {place}: {}", n.text);
            }
            Item::Activate(_) | Item::Deactivate(_) => {}
            Item::Start { kind, label } => {
                let _ = writeln!(out, "{indent}- {} {label}", kind.keyword());
                depth += 1;
            }
            Item::Divider { label } => {
                let _ = writeln!(out, "{}- else {label}", "  ".repeat(depth.saturating_sub(1)));
            }
            Item::End => depth = depth.saturating_sub(1),
        }
    }
}

fn problems(heading: &str, errors: &[ParseError], first_line: usize, out: &mut String) {
    if errors.is_empty() {
        return;
    }
    out.push_str(heading);
    out.push('\n');
    for e in errors {
        let _ = writeln!(out, "- line {}: {}", e.line + first_line - 1, e.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;

    #[test]
    fn a_flowchart_lists_nodes_subgraphs_and_edges() {
        let d = parse("flowchart LR\n  A([Start]) --> B{Paid?}\n  subgraph S [Shipping]\n    C[(Orders)]\n  end\n  B -- yes --> C\n  B -.-> A");
        assert_eq!(
            diagram(&d, 1),
            "A flowchart, left to right: Yaat draws it.\n\
             Nodes:\n\
             - A: Start (stadium)\n\
             - B: Paid? (decision)\n\
             - C: Orders (cylinder) in S\n\
             Subgraph S: Shipping\n\
             Edges:\n\
             - A -> B\n\
             - B -> C: yes\n\
             - B -> A (dotted)\n"
        );
    }

    #[test]
    fn a_sequence_lists_messages_inside_their_blocks() {
        let d = parse("sequenceDiagram\n  actor U as User\n  U->>API: order\n  alt paid\n    API-->>U: ok\n  else refused\n    API-xU: error\n  end\n  Note over U,API: done");
        assert_eq!(
            diagram(&d, 1),
            "A sequence diagram: Yaat draws it.\n\
             Participants: User (actor), API\n\
             - User ->> API: order\n\
             - alt paid\n\
             \x20 - API -->> User: ok\n\
             - else refused\n\
             \x20 - API -x User: error\n\
             - note over User and API: done\n"
        );
    }

    #[test]
    fn unreadable_lines_point_into_the_file_and_other_types_are_named() {
        let d = parse("flowchart TD\n  A --> B\n  A --> ((\n");
        let text = diagram(&d, 10);
        assert!(text.contains("- line 12: "), "{text}");
        assert!(diagram(&parse("gantt\n  title Plan"), 1).starts_with("A `gantt` diagram: Yaat does not draw this type"));
    }

    #[test]
    fn keyword_node_ids_are_drawn_but_warned_about() {
        let d = parse("graph LR\n  c4 --> graph[graph: Graphviz]\n  mermaid --> graph & graph\n  A --> End");
        let text = diagram(&d, 5);
        assert!(text.contains("Yaat draws it."), "{text}");
        assert!(text.contains("reject:\n- line 6: node id `graph` is a Mermaid keyword"), "{text}");
        assert_eq!(text.matches("- line 7: node id `graph`").count(), 1, "{text}");
        assert!(!text.contains("`End`"), "{text}");
    }
}
