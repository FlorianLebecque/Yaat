//! A workspace's views, a computed view and the problems found, as text an
//! agent reads (Yaat's `c4_*` tools): what a diagram shows, without its
//! pixels. Paths are relative to the folder given.

use std::{fmt::Write, path::Path};

use crate::{
    model::{Model, Source, ViewKind},
    parse::Direction,
    view::{self, ComputedView},
};

/// One line per view: its id, title, kind and where it is written.
pub fn views(model: &Model, root: &Path) -> String {
    if model.views.is_empty() {
        return "No views.".into();
    }
    let mut out = String::new();
    for v in &model.views {
        let _ = writeln!(out, "{}: \"{}\", {}, {}", v.id, v.title, kind(model, &v.kind), place(model, v.source, root));
    }
    out
}

/// The nodes a view shows, each under its parent, and its edges.
pub fn view(model: &Model, v: &ComputedView) -> String {
    let mut out = format!("View {}: \"{}\"", v.id, v.title);
    if let Some(view) = model.view(&v.id) {
        let _ = write!(out, ", {}", kind(model, &view.kind));
    }
    let _ = writeln!(out, ", laid out {}.", direction(v.direction));
    if let Some(d) = &v.description {
        let _ = writeln!(out, "{d}");
    }
    if v.nodes.is_empty() {
        out.push_str("It shows nothing.\n");
        return out;
    }
    out.push_str("Nodes:\n");
    let mut stack: Vec<(usize, usize)> = v.nodes.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| (i, 0)).rev().collect();
    while let Some((i, depth)) = stack.pop() {
        let n = &v.nodes[i];
        let _ = write!(out, "{}- {}: {} [{}", "  ".repeat(depth), n.fqn, n.title, n.kind);
        if let Some(t) = &n.technology {
            let _ = write!(out, "; {t}");
        }
        out.push(']');
        if let Some(d) = &n.description {
            let _ = write!(out, " ({})", one_line(d));
        }
        if let Some(to) = n.navigate_to.as_deref().filter(|to| *to != v.id) {
            let _ = write!(out, ", opens view {to}");
        }
        out.push('\n');
        stack.extend(n.children.iter().rev().map(|&c| (c, depth + 1)));
    }
    if v.edges.is_empty() {
        out.push_str("No edges.\n");
        return out;
    }
    out.push_str("Edges:\n");
    for e in &v.edges {
        out.push_str("- ");
        if let Some(step) = e.step {
            let _ = write!(out, "{step}. ");
        }
        let _ = write!(out, "{} -> {}", v.nodes[e.source].fqn, v.nodes[e.target].fqn);
        // The diagram labels merged relations `[...]`; here each one is named.
        let mut labels: Vec<&str> = e.relations.iter().filter_map(|&r| view::relation(model, r).title.as_deref()).collect();
        labels.dedup();
        match (labels.len(), &e.label) {
            (0 | 1, Some(l)) => {
                let _ = write!(out, ": {l}");
            }
            (0 | 1, None) => {}
            _ => {
                let _ = write!(out, ": {}", labels.join("; "));
            }
        }
        if let Some(t) = &e.technology {
            let _ = write!(out, " [{t}]");
        }
        out.push('\n');
    }
    out
}

/// One line per problem, with where it is.
pub fn problems(model: &Model, root: &Path) -> String {
    if model.problems.is_empty() {
        return "No problems.".into();
    }
    let mut out = String::new();
    for p in &model.problems {
        if p.source.line == 0 {
            let _ = writeln!(out, "{}", p.message);
        } else {
            let _ = writeln!(out, "{}: {}", place(model, p.source, root), p.message);
        }
    }
    out
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn kind(model: &Model, kind: &ViewKind) -> String {
    match kind {
        ViewKind::Element { of: Some(of) } => format!("element view of {}", model.elements[*of].fqn),
        ViewKind::Element { of: None } => "element view".into(),
        ViewKind::Dynamic { .. } => "dynamic view".into(),
        ViewKind::Deployment => "deployment view".into(),
    }
}

fn direction(d: Direction) -> &'static str {
    match d {
        Direction::TopBottom => "top to bottom",
        Direction::BottomTop => "bottom to top",
        Direction::LeftRight => "left to right",
        Direction::RightLeft => "right to left",
    }
}

fn place(model: &Model, source: Source, root: &Path) -> String {
    let file = model.files.get(source.file).map(|f| f.strip_prefix(root).unwrap_or(f).display().to_string()).unwrap_or_default();
    format!("{file}:{}", source.line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        model::tests::{SAMPLE, model},
        view::compute,
    };

    #[test]
    fn views_say_what_they_are_and_where() {
        let m = model(&[SAMPLE]);
        assert_eq!(
            views(&m, Path::new("")),
            "index: \"index\", element view, f0.c4:31\ncloud: \"Cloud\", element view of cloud, f0.c4:32\n"
        );
    }

    #[test]
    fn a_view_lists_nested_nodes_and_edges() {
        let m = model(&[SAMPLE]);
        let text = view(&m, &compute(&m, "cloud").unwrap());
        assert_eq!(
            text,
            "View cloud: \"Cloud\", element view of cloud, laid out top to bottom.\n\
             Nodes:\n\
             - cloud: Cloud [system]\n\
             \x20 - cloud.api: API [container; Rust]\n\
             \x20 - cloud.db: DB [container; Rust]\n\
             - dev: Developer [actor]\n\
             - mail: Mail [system]\n\
             Edges:\n\
             - cloud.api -> cloud.db: reads\n\
             - dev -> cloud.api: calls\n\
             - cloud.api -> mail: sends\n"
        );
        assert!(view(&m, &compute(&m, "index").unwrap()).contains("- cloud: Cloud [system], opens view cloud\n"));
    }

    #[test]
    fn merged_edges_name_each_relation_and_descriptions_fit_one_line() {
        let m = model(&["model {\n  a = system {\n    description '\n      two\n      lines'\n  }\n  b = system\n  a -> b 'reads'\n  a -> b 'writes'\n}\nviews { view v { include * } }"]);
        let text = view(&m, &compute(&m, "v").unwrap());
        assert!(text.contains("- a: a [system] (two lines)\n"), "{text}");
        assert!(text.contains("- a -> b: reads; writes\n"), "{text}");
    }

    #[test]
    fn problems_point_at_their_line() {
        assert_eq!(problems(&model(&[SAMPLE]), Path::new("")), "No problems.");
        let m = model(&["model {\n  a = system\n  a -> nowhere\n}"]);
        let text = problems(&m, Path::new(""));
        assert!(text.starts_with("f0.c4:3: "), "{text}");
    }
}
