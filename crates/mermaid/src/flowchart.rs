//! Mermaid flowcharts (`graph` / `flowchart`): nodes with their shapes,
//! links, subgraphs. Styling statements (`classDef`, `class`, `style`,
//! `linkStyle`, `click`, `:::class`) are read past without error: Scroll
//! draws with its theme. `direction` inside a subgraph is ignored, as `dot`
//! lays the whole graph out one way.
//!
//! A node belongs to the innermost subgraph whose body mentions it, even if
//! it was first mentioned outside (Mermaid's rule). A link may end on a
//! subgraph by naming its id.

use std::collections::{HashMap, HashSet};

use crate::{ParseError, text};

pub mod layout;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    TopBottom,
    BottomTop,
    LeftRight,
    RightLeft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shape {
    /// `A[text]`, and a bare `A`.
    #[default]
    Rect,
    /// `A(text)`
    Round,
    /// `A([text])`
    Stadium,
    /// `A[[text]]`
    Subroutine,
    /// `A[(text)]`
    Cylinder,
    /// `A((text))`
    Circle,
    /// `A(((text)))`
    DoubleCircle,
    /// `A{text}`
    Rhombus,
    /// `A{{text}}`
    Hexagon,
    /// `A[/text/]`
    Parallelogram,
    /// `A[\text\]`
    ParallelogramAlt,
    /// `A[/text\]`: wide at the bottom.
    Trapezoid,
    /// `A[\text/]`: wide at the top.
    TrapezoidAlt,
    /// `A>text]`: a flag, notched on the left.
    Asymmetric,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: String,
    /// The id when the node is never given a label.
    pub label: String,
    pub shape: Shape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineStyle {
    /// `--`
    #[default]
    Solid,
    /// `-.-`
    Dotted,
    /// `==`
    Thick,
    /// `~~~`: placed by the layout, not drawn.
    Invisible,
}

/// What an edge's end is drawn with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Marker {
    #[default]
    None,
    Arrow,
    Circle,
    Cross,
}

/// An edge's end: a node, or a subgraph's box when the link names its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Node(usize),
    Subgraph(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub from: End,
    pub to: End,
    pub style: LineStyle,
    /// At `from`: an arrow for `<-->`, a circle for `o--o`, a cross for `x--x`.
    pub start: Marker,
    pub end: Marker,
    pub label: Option<String>,
    /// Ranks the edge should span: 1 for `-->`, 2 for `--->`…
    pub length: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subgraph {
    pub id: String,
    pub title: String,
    pub parent: Option<usize>,
    /// The nodes directly inside, not those of nested subgraphs.
    pub nodes: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flowchart {
    pub direction: Direction,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub subgraphs: Vec<Subgraph>,
    pub errors: Vec<ParseError>,
}

/// Parses `lines` (from `crate::statements`), the first being the
/// `graph` / `flowchart` header.
pub(crate) fn parse(lines: &[(usize, &str)]) -> Flowchart {
    let mut b = Builder::default();
    for (k, &(line, src)) in lines.iter().enumerate() {
        for (j, stmt) in split(src).into_iter().enumerate() {
            if k == 0 && j == 0 {
                b.direction = header(stmt);
            } else if let Err(message) = b.statement(stmt) {
                b.errors.push(ParseError { line, message });
            }
        }
        b.line = line;
    }
    b.finish()
}

/// The direction a `graph TD` / `flowchart LR` header names.
fn header(stmt: &str) -> Direction {
    match stmt.split_whitespace().nth(1).unwrap_or("") {
        "BT" | "^" => Direction::BottomTop,
        "LR" | ">" => Direction::LeftRight,
        "RL" | "<" => Direction::RightLeft,
        _ => Direction::TopBottom,
    }
}

/// Splits a line at the `;`s separating statements, outside quotes.
fn split(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted) = (0, false);
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&line[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&line[start..]);
    out.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect()
}

/// A link as written between two node groups.
#[derive(Clone, Debug, Default, PartialEq)]
struct Link {
    style: LineStyle,
    start: Marker,
    end: Marker,
    label: Option<String>,
    length: usize,
}

/// A subgraph being read: the ids its body mentions, claimed at its `end`.
struct Open {
    index: usize,
    mentioned: Vec<String>,
}

#[derive(Default)]
struct Builder {
    direction: Direction,
    nodes: Vec<Node>,
    index: HashMap<String, usize>,
    edges: Vec<(String, String, Link)>,
    subgraphs: Vec<Subgraph>,
    members: Vec<Vec<String>>,
    open: Vec<Open>,
    claimed: HashSet<String>,
    errors: Vec<ParseError>,
    /// The line last read, for an unclosed subgraph's error.
    line: usize,
}

impl Builder {
    fn statement(&mut self, stmt: &str) -> Result<(), String> {
        let (word, rest) = stmt.split_once(char::is_whitespace).map_or((stmt, ""), |(w, r)| (w, r.trim()));
        match word {
            "subgraph" => {
                self.open_subgraph(rest);
                Ok(())
            }
            "end" => self.close_subgraph(),
            "direction" | "classDef" | "class" | "style" | "linkStyle" | "click" | "title" => Ok(()),
            _ if word.starts_with("accTitle") || word.starts_with("accDescr") => Ok(()),
            _ => self.chain(stmt),
        }
    }

    fn open_subgraph(&mut self, rest: &str) {
        let index = self.subgraphs.len();
        let (id, title) = match rest.find('[') {
            Some(i) if rest.ends_with(']') => (rest[..i].trim().to_string(), text(&rest[i + 1..rest.len() - 1])),
            _ if rest.starts_with('"') || rest.is_empty() => (format!("subGraph{index}"), text(rest)),
            _ => (rest.to_string(), text(rest)),
        };
        self.subgraphs.push(Subgraph { id, title, parent: self.open.last().map(|o| o.index), nodes: Vec::new() });
        self.members.push(Vec::new());
        self.open.push(Open { index, mentioned: Vec::new() });
    }

    fn close_subgraph(&mut self) -> Result<(), String> {
        let open = self.open.pop().ok_or("`end` without a `subgraph`")?;
        for id in open.mentioned {
            if self.claimed.insert(id.clone()) {
                self.members[open.index].push(id);
            }
        }
        Ok(())
    }

    fn mention(&mut self, id: &str) {
        if let Some(open) = self.open.last_mut() {
            open.mentioned.push(id.to_string());
        }
    }

    /// `A & B --> C -- text --- D`: node groups joined by links.
    fn chain(&mut self, stmt: &str) -> Result<(), String> {
        let mut cur = Cursor::new(stmt);
        let mut prev = self.group(&mut cur)?;
        loop {
            cur.skip_ws();
            if cur.done() {
                return Ok(());
            }
            let link = cur.link()?.ok_or_else(|| format!("expected a link at `{}`", cur.rest()))?;
            cur.skip_ws();
            let next = self.group(&mut cur)?;
            for a in &prev {
                for b in &next {
                    self.edges.push((a.clone(), b.clone(), link.clone()));
                }
            }
            prev = next;
        }
    }

    /// `A & B[text] & C`: the ids, each node declared or updated.
    fn group(&mut self, cur: &mut Cursor) -> Result<Vec<String>, String> {
        let mut ids = Vec::new();
        loop {
            let (id, shaped) = cur.node()?;
            let i = *self.index.entry(id.clone()).or_insert_with(|| {
                self.nodes.push(Node { id: id.clone(), label: id.clone(), shape: Shape::Rect });
                self.nodes.len() - 1
            });
            if let Some((shape, label)) = shaped {
                self.nodes[i].shape = shape;
                self.nodes[i].label = label;
            }
            self.mention(&id);
            ids.push(id);
            cur.skip_ws();
            if !cur.eat("&") {
                return Ok(ids);
            }
            cur.skip_ws();
        }
    }

    fn finish(mut self) -> Flowchart {
        while !self.open.is_empty() {
            self.errors.push(ParseError { line: self.line, message: "`subgraph` without its `end`".into() });
            let _ = self.close_subgraph();
        }
        let sub_of: HashMap<&str, usize> = self.subgraphs.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
        // A "node" named like a subgraph is that subgraph.
        let mut nodes = Vec::new();
        let mut node_of = HashMap::new();
        for n in self.nodes {
            if !sub_of.contains_key(n.id.as_str()) {
                node_of.insert(n.id.clone(), nodes.len());
                nodes.push(n);
            }
        }
        let end = |id: &str| match sub_of.get(id) {
            Some(&s) => End::Subgraph(s),
            None => End::Node(node_of[id]),
        };
        let edges = self
            .edges
            .iter()
            .map(|(a, b, l)| Edge {
                from: end(a),
                to: end(b),
                style: l.style,
                start: l.start,
                end: l.end,
                label: l.label.clone(),
                length: l.length,
            })
            .collect();
        for (s, ids) in self.subgraphs.iter_mut().zip(&self.members) {
            s.nodes = ids.iter().filter_map(|id| node_of.get(id).copied()).collect();
        }
        Flowchart { direction: self.direction, nodes, edges, subgraphs: self.subgraphs, errors: self.errors }
    }
}

/// Node shapes by their opening bracket, longest first, with the closers
/// that end them.
const SHAPES: &[(&str, &[(&str, Shape)])] = &[
    ("(((", &[(")))", Shape::DoubleCircle)]),
    ("((", &[("))", Shape::Circle)]),
    ("([", &[("])", Shape::Stadium)]),
    ("(", &[(")", Shape::Round)]),
    ("[[", &[("]]", Shape::Subroutine)]),
    ("[(", &[(")]", Shape::Cylinder)]),
    ("[/", &[("/]", Shape::Parallelogram), ("\\]", Shape::Trapezoid)]),
    ("[\\", &[("\\]", Shape::ParallelogramAlt), ("/]", Shape::TrapezoidAlt)]),
    ("[", &[("]", Shape::Rect)]),
    ("{{", &[("}}", Shape::Hexagon)]),
    ("{", &[("}", Shape::Rhombus)]),
    (">", &[("]", Shape::Asymmetric)]),
];

fn is_id_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Reads one flowchart statement.
struct Cursor {
    chars: Vec<char>,
    pos: usize,
}

impl Cursor {
    fn new(s: &str) -> Self {
        Cursor { chars: s.chars().collect(), pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos >= self.chars.len()
    }

    fn peek(&self, k: usize) -> Option<char> {
        self.chars.get(self.pos + k).copied()
    }

    fn rest(&self) -> String {
        self.chars[self.pos..].iter().collect()
    }

    fn looking_at(&self, s: &str) -> bool {
        s.chars().enumerate().all(|(k, c)| self.peek(k) == Some(c))
    }

    fn eat(&mut self, s: &str) -> bool {
        let hit = self.looking_at(s);
        if hit {
            self.pos += s.chars().count();
        }
        hit
    }

    fn skip_ws(&mut self) {
        while self.peek(0).is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn count(&mut self, c: char) -> usize {
        let start = self.pos;
        while self.peek(0) == Some(c) {
            self.pos += 1;
        }
        self.pos - start
    }

    /// Text up to the first of `ends`, which is consumed: the text and the
    /// index of the end found.
    fn until(&mut self, ends: &[&str]) -> Option<(String, usize)> {
        let start = self.pos;
        while !self.done() {
            if let Some(k) = ends.iter().position(|e| self.looking_at(e)) {
                let text = self.chars[start..self.pos].iter().collect();
                self.pos += ends[k].chars().count();
                return Some((text, k));
            }
            self.pos += 1;
        }
        self.pos = start;
        None
    }

    /// `id`, `id[label]`, `id(("label"))`…, then any `:::class`. A `-`
    /// belongs to the id only between id characters (`a-b`, not `a-->b`).
    fn node(&mut self) -> Result<(String, Option<(Shape, String)>), String> {
        let start = self.pos;
        while let Some(c) = self.peek(0) {
            let dash = c == '-' && self.pos > start && self.peek(1).is_some_and(is_id_char);
            if !(is_id_char(c) || dash) {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(format!("expected a node at `{}`", self.rest()));
        }
        let id: String = self.chars[start..self.pos].iter().collect();
        if self.looking_at("@{") {
            return Err("`@{ … }` node attributes are not supported".into());
        }
        let before = self.pos;
        if !self.looking_at(">") {
            self.skip_ws();
        }
        let shaped = match SHAPES.iter().find(|(open, _)| self.looking_at(open)) {
            Some((open, closers)) => {
                self.pos += open.chars().count();
                Some(self.shaped(&id, closers)?)
            }
            None => {
                self.pos = before;
                None
            }
        };
        if self.eat(":::") {
            while self.peek(0).is_some_and(|c| is_id_char(c) || c == '-') {
                self.pos += 1;
            }
        }
        Ok((id, shaped))
    }

    /// A shape's label (quoted or not) and its closer.
    fn shaped(&mut self, id: &str, closers: &[(&str, Shape)]) -> Result<(Shape, String), String> {
        let ends: Vec<&str> = closers.iter().map(|(c, _)| *c).collect();
        let unclosed = || format!("node `{id}`: its label is not closed with `{}`", ends.join("` or `"));
        let start = self.pos;
        self.skip_ws();
        if self.eat("\"") {
            let (label, _) = self.until(&["\""]).ok_or_else(unclosed)?;
            self.skip_ws();
            if let Some(k) = ends.iter().position(|e| self.looking_at(e)) {
                self.pos += ends[k].chars().count();
                return Ok((closers[k].1, text(&label)));
            }
            self.pos = start;
        }
        let (label, k) = self.until(&ends).ok_or_else(unclosed)?;
        Ok((closers[k].1, text(&label)))
    }

    /// A link and its `|label|`, or `None` when none starts here.
    fn link(&mut self) -> Result<Option<Link>, String> {
        let start = self.pos;
        let mut link = Link { length: 1, ..Link::default() };
        let next_is_line = |k| matches!(self.peek(k), Some('-' | '=' | '.'));
        link.start = match self.peek(0) {
            Some('<') => Marker::Arrow,
            Some('o') if next_is_line(1) => Marker::Circle,
            Some('x') if next_is_line(1) => Marker::Cross,
            _ => Marker::None,
        };
        if link.start != Marker::None {
            self.pos += 1;
        }
        let (style, line) = match (self.peek(0), self.peek(1)) {
            (Some('-'), Some('.')) => (LineStyle::Dotted, '.'),
            (Some('-'), _) => (LineStyle::Solid, '-'),
            (Some('='), _) => (LineStyle::Thick, '='),
            (Some('~'), _) => (LineStyle::Invisible, '~'),
            _ => {
                self.pos = start;
                return Ok(None);
            }
        };
        link.style = style;
        match style {
            LineStyle::Dotted => {
                self.pos += 1;
                let dots = self.count('.');
                if self.eat("-") {
                    link.length = dots;
                } else {
                    // `-. text .->`
                    let label = self.label(&[".-"]).ok_or("a `-.` link label is not closed with `.-`")?;
                    link.label = Some(label);
                }
                link.end = self.marker();
            }
            LineStyle::Invisible => {
                if self.count('~') < 3 {
                    return Err("an invisible link is `~~~`".into());
                }
            }
            _ => {
                let n = self.count(line);
                link.end = self.marker();
                match (n, link.end) {
                    (1, _) => return Err(format!("`{line}` is not a link")),
                    (_, Marker::None) if n >= 3 => link.length = n - 2,
                    (_, Marker::None) => {
                        // `-- text -->`, `== text ==>`
                        let close: String = [line, line].iter().collect();
                        let label = self.label(&[&close]).ok_or(format!("a `{close}` link label is not closed"))?;
                        link.label = Some(label);
                        let m = self.count(line) + 2;
                        link.end = self.marker();
                        link.length = if link.end == Marker::None { m.saturating_sub(2).max(1) } else { m - 1 };
                    }
                    _ => link.length = n - 1,
                }
            }
        }
        self.skip_ws();
        if self.eat("|") {
            link.label = Some(self.label(&["|"]).ok_or("a `|label|` is not closed")?);
        }
        Ok(Some(link))
    }

    /// A link label up to the first of `ends`; when quoted, up to the end
    /// after its closing quote, so the quotes may hold the end.
    fn label(&mut self, ends: &[&str]) -> Option<String> {
        let start = self.pos;
        self.skip_ws();
        if self.eat("\"") {
            if let Some((label, _)) = self.until(&["\""]) {
                self.skip_ws();
                if ends.iter().any(|e| self.eat(e)) {
                    return Some(text(&label));
                }
            }
            self.pos = start;
        }
        self.until(ends).map(|(label, _)| text(&label))
    }

    fn marker(&mut self) -> Marker {
        let m = match self.peek(0) {
            Some('>') => Marker::Arrow,
            Some('o') => Marker::Circle,
            Some('x') => Marker::Cross,
            _ => return Marker::None,
        };
        self.pos += 1;
        m
    }
}

#[cfg(test)]
mod tests {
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
}
