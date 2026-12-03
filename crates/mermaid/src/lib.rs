//! Scroll's Mermaid pipeline (Stele: project/scroll/architecture/markdown-and-mermaid):
//! parse a Mermaid diagram and lay it out into plain geometry the app draws
//! natively, so diagrams follow the theme, work offline and update as you
//! type. No GPUI.
//!
//! Flowcharts are laid out by Graphviz `dot`, like C4 views; sequence
//! diagrams directly, in columns and rows. Other diagram types parse to
//! `Diagram::Unsupported` naming their kind.
//!
//! Parsing never fails as a whole: a statement it cannot read is skipped and
//! reported in the diagram's `errors` with its line, so a diagram being typed
//! still shows everything around the line being edited.
//!
//! Layout never guesses font metrics: it takes a `measure` callback giving
//! the size (width, height) of a label, which may hold `\n` line breaks.

pub mod flowchart;
pub mod sequence;

pub use flowchart::Flowchart;
pub use sequence::Sequence;

#[derive(Clone, Debug, PartialEq)]
pub enum Diagram {
    Flowchart(Flowchart),
    Sequence(Sequence),
    /// A diagram type Scroll does not draw yet; `kind` is its first keyword
    /// (`gantt`, `pie`, `classDiagram`…), empty for an empty source.
    Unsupported { kind: String },
}

/// A statement that could not be read; the rest of the diagram still is.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    /// 1-based, in the source given to `parse`.
    pub line: usize,
    pub message: String,
}

/// In points, origin top left, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

/// Measures a label: its (width, height) in points, `\n` breaking lines.
pub type Measure<'a> = &'a dyn Fn(&str) -> (f32, f32);

/// Parses a Mermaid diagram (the body of a ```` ```mermaid ```` block).
pub fn parse(src: &str) -> Diagram {
    let lines = statements(src);
    let Some(&(_, first)) = lines.first() else { return Diagram::Unsupported { kind: String::new() } };
    let kind = first.split(|c: char| c.is_whitespace() || c == ';').next().unwrap_or("");
    match kind {
        "graph" | "flowchart" | "flowchart-elk" => Diagram::Flowchart(flowchart::parse(&lines)),
        "sequenceDiagram" => Diagram::Sequence(sequence::parse(&lines)),
        _ => Diagram::Unsupported { kind: kind.to_string() },
    }
}

/// The source's lines worth reading, trimmed, with their 1-based numbers:
/// without blank lines, `%%` comments (and `%%{init}%%` directives) or a
/// leading `---` front matter block.
fn statements(src: &str) -> Vec<(usize, &str)> {
    let mut lines = src.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).peekable();
    while lines.next_if(|(_, l)| l.is_empty()).is_some() {}
    if lines.next_if(|(_, l)| *l == "---").is_some() {
        for (_, l) in lines.by_ref() {
            if l == "---" {
                break;
            }
        }
    }
    lines.filter(|(_, l)| !l.is_empty() && !l.starts_with("%%")).collect()
}

/// A label as drawn: surrounding quotes and Markdown-string backticks
/// dropped, `<br>` (`<br/>`, `<br />`) turned into `\n`, each line trimmed.
fn text(s: &str) -> String {
    let mut s = s.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = s[1..s.len() - 1].trim();
    }
    if s.len() >= 2 && s.starts_with('`') && s.ends_with('`') {
        s = &s[1..s.len() - 1];
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.to_ascii_lowercase().find("<br") {
        let after = rest[i + 3..].trim_start_matches(' ');
        let after = after.strip_prefix('/').unwrap_or(after);
        let Some(after) = after.strip_prefix('>') else {
            out.push_str(&rest[..i + 3]);
            rest = &rest[i + 3..];
            continue;
        };
        out.push_str(&rest[..i]);
        out.push('\n');
        rest = after;
    }
    out.push_str(rest);
    out.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert!(matches!(parse("graph TD\nA-->B"), Diagram::Flowchart(_)));
        assert!(matches!(parse("  \n flowchart LR; A-->B"), Diagram::Flowchart(_)));
        assert!(matches!(parse("sequenceDiagram\nA->>B: hi"), Diagram::Sequence(_)));
        assert_eq!(parse("gantt\n title x"), Diagram::Unsupported { kind: "gantt".into() });
        assert_eq!(parse("classDiagram\n A <|-- B"), Diagram::Unsupported { kind: "classDiagram".into() });
        assert_eq!(parse(""), Diagram::Unsupported { kind: String::new() });
    }

    #[test]
    fn skips_front_matter_directives_and_comments() {
        let src = "---\ntitle: Hello\n---\n%%{init: {'theme':'dark'}}%%\n%% a comment\npie\n";
        assert_eq!(parse(src), Diagram::Unsupported { kind: "pie".into() });
        assert_eq!(statements("---\ntitle: x\n---\ngraph\n\n%% c\nA"), [(4, "graph"), (7, "A")]);
    }

    #[test]
    fn labels_break_at_br() {
        assert_eq!(text("a<br>b<br/>c<BR />d"), "a\nb\nc\nd");
        assert_eq!(text(" \"quoted (parens)\" "), "quoted (parens)");
        assert_eq!(text("\"`markdown`\""), "markdown");
        assert_eq!(text("a <brand> b"), "a <brand> b");
    }
}
