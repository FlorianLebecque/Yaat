//! Mermaid flowcharts (`graph` / `flowchart`): nodes with their shapes,
//! links, subgraphs. Styling statements (`classDef`, `class`, `style`,
//! `linkStyle`, `click`, `:::class`) are read past without error: Yaat
//! draws with its theme. `direction` inside a subgraph is ignored, as `dot`
//! lays the whole graph out one way.
//!
//! Yaat reads any word as a node id, but mermaid.js (GitHub, GitLab, most
//! other renderers) fails on a diagram naming a node after one of its
//! keywords: Yaat draws it and reports the line in `warnings`.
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
    /// Lines Yaat draws but mermaid.js rejects: a keyword as a node id.
    pub warnings: Vec<ParseError>,
}

/// Words mermaid.js's flowchart lexer reads as keywords wherever they stand,
/// so no node may be named one (`End` or `END` is fine).
const KEYWORDS: &[&str] = &[
    "graph",
    "flowchart",
    "flowchart-elk",
    "subgraph",
    "end",
    "style",
    "linkStyle",
    "classDef",
    "class",
    "click",
    "call",
    "href",
    "direction",
    "default",
    "interpolate",
];

/// Parses `lines` (from `crate::statements`), the first being the
/// `graph` / `flowchart` header.
pub(crate) fn parse(lines: &[(usize, &str)]) -> Flowchart {
    let mut b = Builder::default();
    for (k, &(line, src)) in lines.iter().enumerate() {
        b.line = line;
        for (j, stmt) in split(src).into_iter().enumerate() {
            if k == 0 && j == 0 {
                b.direction = header(stmt);
            } else if let Err(message) = b.statement(stmt) {
                b.errors.push(ParseError { line, message });
            }
        }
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
    warnings: Vec<ParseError>,
    /// The line being read (the last one, once all are).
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
            self.check_id(&id);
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

    /// Warns, once per line, about an id mermaid.js reads as a keyword.
    fn check_id(&mut self, id: &str) {
        if !KEYWORDS.contains(&id) {
            return;
        }
        let message =
            format!("node id `{id}` is a Mermaid keyword: GitHub and mermaid.js fail on this diagram; rename it (e.g. `{id}_`)");
        if !self.warnings.iter().any(|w| w.line == self.line && w.message == message) {
            self.warnings.push(ParseError { line: self.line, message });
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
        Flowchart {
            direction: self.direction,
            nodes,
            edges,
            subgraphs: self.subgraphs,
            errors: self.errors,
            warnings: self.warnings,
        }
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
mod tests;
