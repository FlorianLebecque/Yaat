//! Parses LikeC4 source into a raw tree: names as written, references not
//! yet resolved (that is `model`'s job, across every file of a workspace).
//!
//! Covered: `specification`, `model` (nested elements, both declaration
//! forms, relations with kinds, `extend`), `views` (element, dynamic and
//! deployment views) and `deployment`. Properties Scroll does not read
//! (`link`, `icon`, `metadata`, `where`, `with`…) are skipped, not errors.

use crate::lexer::{Tok, Token, lex};

/// A dotted reference as written: `a.b.c`.
pub type Ref = Vec<String>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub shape: Option<String>,
    pub color: Option<String>,
    /// Percent, for nested boxes.
    pub opacity: Option<u8>,
    /// `line` for relations: solid, dashed, dotted.
    pub line: Option<String>,
    /// `head` for relations: normal, none, …
    pub head: Option<String>,
}

impl Style {
    /// `self` where set, else `base`.
    pub fn over(&self, base: &Style) -> Style {
        Style {
            shape: self.shape.clone().or_else(|| base.shape.clone()),
            color: self.color.clone().or_else(|| base.color.clone()),
            opacity: self.opacity.or(base.opacity),
            line: self.line.clone().or_else(|| base.line.clone()),
            head: self.head.clone().or_else(|| base.head.clone()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KindSpec {
    pub style: Style,
    pub notation: Option<String>,
    pub technology: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spec {
    pub elements: Vec<(String, KindSpec)>,
    pub relationships: Vec<(String, KindSpec)>,
    pub deployment_nodes: Vec<(String, KindSpec)>,
    pub tags: Vec<String>,
    /// `color name #hex`
    pub colors: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Props {
    pub title: Option<String>,
    pub description: Option<String>,
    pub technology: Option<String>,
    pub tags: Vec<String>,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawElement {
    pub name: String,
    pub kind: String,
    pub props: Props,
    pub children: Vec<RawElement>,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawRelation {
    /// Names of the elements the relation is written inside, outermost
    /// first: references resolve from there outward.
    pub scope: Vec<String>,
    /// `None`: the enclosing element (`-> target`).
    pub source: Option<Ref>,
    pub target: Ref,
    pub kind: Option<String>,
    pub props: Props,
    pub line: u32,
}

/// `extend a.b { … }`: children and relations added to an element declared
/// elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct RawExtend {
    pub target: Ref,
    pub children: Vec<RawElement>,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selector {
    /// `a`
    Itself,
    /// `a.*`
    Children,
    /// `a.**`
    Descendants,
    /// `a._`: the element and its children.
    Expanded,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ElementExpr {
    Wildcard,
    Ref(Ref, Selector),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// `*`
    Wildcard,
    Element(Ref, Selector),
    /// `a -> b`, `a <-> b`
    Relation { source: ElementExpr, target: ElementExpr, both: bool },
    /// `-> a`
    Incoming(ElementExpr),
    /// `a ->`
    Outgoing(ElementExpr),
    /// `-> a ->`
    InOut(ElementExpr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub include: bool,
    pub exprs: Vec<Expr>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub source: Ref,
    pub target: Ref,
    pub label: Option<String>,
    pub line: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    #[default]
    TopBottom,
    BottomTop,
    LeftRight,
    RightLeft,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RawViewKind {
    Element { of: Option<Ref> },
    Dynamic,
    Deployment,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawView {
    pub id: String,
    pub kind: RawViewKind,
    pub title: Option<String>,
    pub description: Option<String>,
    pub rules: Vec<Rule>,
    pub steps: Vec<Step>,
    pub direction: Direction,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawDeployNode {
    pub name: String,
    /// The node kind; `None` for an instance.
    pub kind: Option<String>,
    pub instance_of: Option<Ref>,
    pub props: Props,
    pub children: Vec<RawDeployNode>,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    pub line: u32,
    pub message: String,
}

/// One file, parsed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub spec: Spec,
    pub elements: Vec<RawElement>,
    pub relations: Vec<RawRelation>,
    pub extends: Vec<RawExtend>,
    pub views: Vec<RawView>,
    pub deployment: Vec<RawDeployNode>,
    /// Relations written in `deployment`: between deployment nodes and
    /// instances, scoped by node names.
    pub deploy_relations: Vec<RawRelation>,
    pub errors: Vec<ParseError>,
}

pub fn parse(src: &str) -> File {
    let mut p = Parser { toks: lex(src), pos: 0, file: File::default() };
    p.top();
    p.file
}

const ELEMENT_PROPS: &[&str] = &[
    "title",
    "description",
    "technology",
    "summary",
    "notation",
    "style",
    "link",
    "icon",
    "metadata",
    "navigateTo",
];

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    file: File,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }

    fn peek_at(&self, ahead: usize) -> Option<&Tok> {
        self.toks.get(self.pos + ahead).map(|t| &t.tok)
    }

    fn line(&self) -> u32 {
        self.toks.get(self.pos).or(self.toks.last()).map_or(0, |t| t.line)
    }

    fn line_at(&self, ahead: usize) -> u32 {
        self.toks.get(self.pos + ahead).map_or(u32::MAX, |t| t.line)
    }

    fn bump(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).map(|t| t.tok.clone());
        self.pos += 1;
        t
    }

    fn is_punct(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Punct(c))
    }

    fn eat_punct(&mut self, c: char) -> bool {
        let yes = self.is_punct(c);
        if yes {
            self.pos += 1;
        }
        yes
    }

    fn ident(&self) -> Option<&str> {
        match self.peek() {
            Some(Tok::Ident(s)) => Some(s),
            _ => None,
        }
    }

    fn ident_at(&self, ahead: usize) -> Option<&str> {
        match self.peek_at(ahead) {
            Some(Tok::Ident(s)) => Some(s),
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        match self.peek() {
            Some(Tok::Str(s)) => {
                let s = s.clone();
                self.pos += 1;
                Some(s)
            }
            _ => None,
        }
    }

    fn error(&mut self, message: impl Into<String>) {
        let line = self.line();
        self.file.errors.push(ParseError { line, message: message.into() });
    }

    fn at_end(&self) -> bool {
        self.pos >= self.toks.len()
    }

    /// Skips a `{ … }` block, the `{` next.
    fn skip_block(&mut self) {
        let mut depth = 0;
        while let Some(t) = self.bump() {
            match t {
                Tok::Punct('{') => depth += 1,
                Tok::Punct('}') => {
                    depth -= 1;
                    if depth <= 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    /// Skips the rest of the statement on this line, and a block that
    /// opens on it.
    fn skip_line(&mut self, line: u32) {
        while !self.at_end() && self.line() == line && !self.is_punct('}') {
            if self.is_punct('{') {
                self.skip_block();
                return;
            }
            self.pos += 1;
        }
    }

    /// Enters a block: `{` expected.
    fn open(&mut self) -> bool {
        if self.eat_punct('{') {
            true
        } else {
            self.error("expected {");
            false
        }
    }

    /// Whether the block ends here (`}` eaten) or the input did.
    fn close(&mut self) -> bool {
        self.eat_punct('}') || self.at_end()
    }

    fn top(&mut self) {
        while !self.at_end() {
            match self.ident() {
                Some("specification") => {
                    self.pos += 1;
                    self.specification();
                }
                Some("model") => {
                    self.pos += 1;
                    if self.open() {
                        let (children, _) = self.element_body(&[], None);
                        self.file.elements.extend(children);
                    }
                }
                Some("views") => {
                    self.pos += 1;
                    self.string(); // views 'Group' { … }
                    self.views();
                }
                Some("deployment") => {
                    self.pos += 1;
                    if self.open() {
                        let nodes = self.deployment_body();
                        self.file.deployment.extend(nodes);
                    }
                }
                _ => {
                    // `global`, `import`, anything else: skip it whole.
                    let line = self.line();
                    self.skip_line(line);
                    if self.is_punct('}') {
                        self.pos += 1;
                    }
                }
            }
        }
    }

    fn specification(&mut self) {
        if !self.open() {
            return;
        }
        while !self.close() {
            let line = self.line();
            let keyword = self.ident().map(str::to_string);
            match (keyword.as_deref(), self.ident_at(1).map(str::to_string)) {
                (Some(k @ ("element" | "relationship" | "deploymentNode")), Some(name)) => {
                    self.pos += 2;
                    let spec = if self.is_punct('{') { self.kind_spec() } else { KindSpec::default() };
                    let list = match k {
                        "element" => &mut self.file.spec.elements,
                        "relationship" => &mut self.file.spec.relationships,
                        _ => &mut self.file.spec.deployment_nodes,
                    };
                    list.push((name, spec));
                }
                (Some("tag"), Some(name)) => {
                    self.pos += 2;
                    self.file.spec.tags.push(name);
                    if self.is_punct('{') {
                        self.skip_block();
                    }
                }
                (Some("color"), Some(name)) => {
                    self.pos += 2;
                    let mut value = String::new();
                    // `#3b82f6` lexes as a tag, or as `#` then a number.
                    match self.bump() {
                        Some(Tok::Tag(hex)) => value = format!("#{hex}"),
                        Some(Tok::Punct('#')) => {
                            value.push('#');
                            while self.line() == line
                                && let Some(Tok::Num(s) | Tok::Ident(s)) = self.peek()
                            {
                                value.push_str(s);
                                self.pos += 1;
                            }
                        }
                        _ => {}
                    }
                    self.file.spec.colors.push((name, value));
                }
                _ => self.skip_line(line),
            }
        }
    }

    /// `{ notation '…'; technology '…'; style { … }; color …; line …; head … }`
    fn kind_spec(&mut self) -> KindSpec {
        let mut spec = KindSpec::default();
        if !self.open() {
            return spec;
        }
        while !self.close() {
            let line = self.line();
            match self.ident() {
                Some("notation") => {
                    self.pos += 1;
                    spec.notation = self.string();
                }
                Some("technology") => {
                    self.pos += 1;
                    spec.technology = self.string();
                }
                Some("style") => {
                    self.pos += 1;
                    let style = self.style_block();
                    spec.style = style.over(&spec.style);
                }
                _ => {
                    self.style_property(&mut spec.style);
                }
            }
            self.skip_line(line);
        }
        spec
    }

    fn style_block(&mut self) -> Style {
        let mut style = Style::default();
        if !self.open() {
            return style;
        }
        while !self.close() {
            let line = self.line();
            self.style_property(&mut style);
            self.skip_line(line);
        }
        style
    }

    /// One `key value` style line; whether it was one.
    fn style_property(&mut self, style: &mut Style) -> bool {
        let (Some(key), value) = (self.ident().map(str::to_string), self.peek_at(1).cloned()) else {
            return false;
        };
        let value = match value {
            Some(Tok::Ident(v) | Tok::Num(v) | Tok::Str(v)) => v,
            _ => return false,
        };
        match key.as_str() {
            "shape" => style.shape = Some(value),
            "color" => style.color = Some(value),
            "opacity" => style.opacity = value.parse().ok(),
            "line" => style.line = Some(value),
            "head" => style.head = Some(value),
            _ => return false,
        }
        self.pos += 2;
        true
    }

    /// A dotted reference; `None` (nothing eaten) if there is none here.
    fn reference(&mut self) -> Option<Ref> {
        let mut parts = vec![self.ident()?.to_string()];
        self.pos += 1;
        while self.is_punct('.') && self.ident_at(1).is_some() {
            parts.push(self.ident_at(1).unwrap().to_string());
            self.pos += 2;
        }
        Some(parts)
    }

    /// Strings after a declaration: title, description, technology.
    fn positional(&mut self, props: &mut Props) {
        for slot in [&mut props.title, &mut props.description, &mut props.technology] {
            match self.string() {
                Some(s) => *slot = Some(s),
                None => break,
            }
        }
    }

    /// One property line inside an element or relation block; whether it
    /// was one.
    fn property(&mut self, props: &mut Props) -> bool {
        match self.peek() {
            Some(Tok::Tag(t)) => {
                let t = t.clone();
                self.pos += 1;
                props.tags.push(t);
                return true;
            }
            Some(Tok::Ident(_)) => {}
            _ => return false,
        }
        let key = self.ident().unwrap().to_string();
        if !ELEMENT_PROPS.contains(&key.as_str()) && !matches!(key.as_str(), "color" | "line" | "head") {
            return false;
        }
        // A name followed by `=`, `.` or an arrow is a declaration or a
        // relation, not a property.
        if matches!(self.peek_at(1), Some(Tok::Punct('=' | '.') | Tok::Arrow | Tok::KindOpen | Tok::BiArrow)) {
            return false;
        }
        let line = self.line();
        self.pos += 1;
        match key.as_str() {
            "title" => props.title = self.string(),
            "description" | "summary" => {
                if let Some(s) = self.string() {
                    if key == "description" || props.description.is_none() {
                        props.description = Some(s);
                    }
                }
            }
            "technology" => props.technology = self.string(),
            "style" => props.style = self.style_block().over(&props.style),
            "color" | "line" | "head" => {
                self.pos -= 1;
                self.style_property(&mut props.style);
            }
            _ => {}
        }
        self.skip_line(line);
        true
    }

    /// The statements of a `model` block or an element's `{ … }`, `{` eaten.
    /// Returns child elements and the element's own properties.
    fn element_body(&mut self, scope: &[String], mut own: Option<&mut Props>) -> (Vec<RawElement>, Props) {
        let mut children = Vec::new();
        let mut props = Props::default();
        while !self.close() {
            let line = self.line();
            let start = self.pos;
            if own.is_some() && self.property(own.as_deref_mut().unwrap_or(&mut props)) {
                continue;
            }
            // `-> target`: from the enclosing element.
            if matches!(self.peek(), Some(Tok::Arrow | Tok::KindOpen)) && !scope.is_empty() {
                self.relation(scope, None, line);
                continue;
            }
            match (self.ident(), self.peek_at(1)) {
                (Some("extend"), Some(Tok::Ident(_))) => {
                    self.pos += 1;
                    let target = self.reference().unwrap_or_default();
                    if self.open() {
                        let (kids, _) = self.element_body(&target, None);
                        self.file.extends.push(RawExtend { target, children: kids, line });
                    }
                    continue;
                }
                (Some(_), Some(Tok::Punct('='))) => {
                    let name = self.ident().unwrap().to_string();
                    self.pos += 2;
                    match self.ident().map(str::to_string) {
                        Some(kind) => {
                            self.pos += 1;
                            children.push(self.element_decl(scope, name, kind, line));
                        }
                        None => {
                            self.error(format!("expected an element kind after {name} ="));
                            self.skip_line(line);
                        }
                    }
                    continue;
                }
                _ => {}
            }
            if let Some(source) = self.reference() {
                if matches!(self.peek(), Some(Tok::Arrow | Tok::KindOpen | Tok::BiArrow)) {
                    self.relation(scope, Some(source), line);
                    continue;
                }
                // `kind name 'title'`: the kind-first declaration.
                if source.len() == 1 && self.line() == line {
                    if let Some(name) = self.ident().map(str::to_string) {
                        self.pos += 1;
                        children.push(self.element_decl(scope, name, source[0].clone(), line));
                        continue;
                    }
                }
            }
            if self.pos == start {
                self.pos += 1;
            }
            self.skip_line(line);
        }
        (children, props)
    }

    fn element_decl(&mut self, scope: &[String], name: String, kind: String, line: u32) -> RawElement {
        let mut props = Props::default();
        self.positional(&mut props);
        while let Some(Tok::Tag(t)) = self.peek() {
            props.tags.push(t.clone());
            self.pos += 1;
        }
        let mut children = Vec::new();
        if self.eat_punct('{') {
            let inner: Vec<String> = scope.iter().cloned().chain([name.clone()]).collect();
            let (kids, _) = self.element_body(&inner, Some(&mut props));
            children = kids;
        }
        RawElement { name, kind, props, children, line }
    }

    /// After the source: an arrow, the target, strings and a block.
    fn relation(&mut self, scope: &[String], source: Option<Ref>, line: u32) {
        let mut kind = None;
        let both = match self.bump() {
            Some(Tok::KindOpen) => {
                kind = self.ident().map(str::to_string);
                self.pos += 1;
                if !matches!(self.bump(), Some(Tok::KindClose)) {
                    self.error("expected ]-> after the relationship kind");
                }
                false
            }
            Some(Tok::BiArrow) => true,
            _ => false,
        };
        let Some(target) = self.reference() else {
            self.error("expected the relation's target");
            self.skip_line(line);
            return;
        };
        let mut props = Props::default();
        props.title = self.string();
        props.technology = self.string();
        while let Some(Tok::Tag(t)) = self.peek() {
            props.tags.push(t.clone());
            self.pos += 1;
        }
        if self.eat_punct('{') {
            while !self.close() {
                let l = self.line();
                if !self.property(&mut props) {
                    self.skip_line(l);
                    if self.line() == l && !self.is_punct('}') {
                        self.pos += 1;
                    }
                }
            }
        }
        let relation = RawRelation { scope: scope.to_vec(), source: source.clone(), target: target.clone(), kind, props, line };
        if both {
            // `a <-> b`: one relation each way.
            let mut back = relation.clone();
            back.source = Some(target);
            back.target = source.unwrap_or_else(|| scope.to_vec());
            back.scope = Vec::new();
            if relation.source.is_none() {
                // Written inside the source: the reverse one resolves from
                // the same place.
                back.scope = scope.to_vec();
            }
            self.file.relations.push(relation);
            self.file.relations.push(back);
        } else {
            self.file.relations.push(relation);
        }
    }

    fn views(&mut self) {
        if !self.open() {
            return;
        }
        while !self.close() {
            let line = self.line();
            let kind = match (self.ident(), self.ident_at(1)) {
                (Some("view"), _) => {
                    self.pos += 1;
                    Some(RawViewKind::Element { of: None })
                }
                (Some("dynamic"), Some("view")) => {
                    self.pos += 2;
                    Some(RawViewKind::Dynamic)
                }
                (Some("deployment"), Some("view")) => {
                    self.pos += 2;
                    Some(RawViewKind::Deployment)
                }
                _ => None,
            };
            let Some(mut kind) = kind else {
                // Global `style …`, `styles`, anything else.
                self.skip_line(line);
                if self.line() == line && !self.is_punct('}') {
                    self.pos += 1;
                }
                continue;
            };
            let Some(id) = self.ident().map(str::to_string) else {
                self.error("expected a view name");
                self.skip_line(line);
                continue;
            };
            self.pos += 1;
            if let RawViewKind::Element { of } = &mut kind
                && self.ident() == Some("of")
            {
                self.pos += 1;
                *of = self.reference();
            }
            // `extends other`: not followed.
            if self.ident() == Some("extends") {
                self.pos += 2;
            }
            let mut view = RawView {
                id,
                kind,
                title: None,
                description: None,
                rules: Vec::new(),
                steps: Vec::new(),
                direction: Direction::default(),
                line,
            };
            if self.open() {
                self.view_body(&mut view);
            }
            self.file.views.push(view);
        }
    }

    fn view_body(&mut self, view: &mut RawView) {
        while !self.close() {
            let line = self.line();
            let start = self.pos;
            match self.ident() {
                Some("title") => {
                    self.pos += 1;
                    view.title = self.string();
                }
                Some("description") => {
                    self.pos += 1;
                    view.description = self.string();
                }
                Some(k @ ("include" | "exclude")) => {
                    let include = k == "include";
                    self.pos += 1;
                    let exprs = self.exprs();
                    view.rules.push(Rule { include, exprs });
                    continue;
                }
                Some("autoLayout") => {
                    self.pos += 1;
                    view.direction = match self.ident() {
                        Some("BottomTop") => Direction::BottomTop,
                        Some("LeftRight") => Direction::LeftRight,
                        Some("RightLeft") => Direction::RightLeft,
                        _ => Direction::TopBottom,
                    };
                }
                Some("parallel" | "par") if view.kind == RawViewKind::Dynamic && self.peek_at(1) == Some(&Tok::Punct('{')) => {
                    // Steps in parallel: drawn as consecutive steps.
                    self.pos += 2;
                    self.view_body(view);
                    continue;
                }
                Some(_) if view.kind == RawViewKind::Dynamic => {
                    if self.step(view, line) {
                        continue;
                    }
                }
                _ => {}
            }
            if self.pos == start {
                self.pos += 1;
            }
            self.skip_line(line);
        }
    }

    /// A dynamic view step; whether it was one.
    fn step(&mut self, view: &mut RawView, line: u32) -> bool {
        let start = self.pos;
        let Some(a) = self.reference() else { return false };
        let back = match self.peek() {
            Some(Tok::Arrow) => false,
            Some(Tok::BackArrow) => true,
            // `a -[kind]-> b`
            Some(Tok::KindOpen) if self.peek_at(2) == Some(&Tok::KindClose) => {
                self.pos += 2;
                false
            }
            _ => {
                self.pos = start;
                return false;
            }
        };
        self.pos += 1;
        let Some(b) = self.reference() else {
            self.pos = start;
            return false;
        };
        let label = self.string();
        if self.is_punct('{') {
            self.skip_block();
        }
        let (source, target) = if back { (b, a) } else { (a, b) };
        view.steps.push(Step { source, target, label, line });
        self.skip_line(line);
        true
    }

    /// A comma-separated predicate list.
    fn exprs(&mut self) -> Vec<Expr> {
        let mut out = Vec::new();
        loop {
            match self.expr() {
                Some(e) => out.push(e),
                None => {
                    self.error("expected an element or relation predicate");
                    let line = self.line();
                    self.skip_line(line);
                    return out;
                }
            }
            // `where …` and `with { … }` refine a predicate: not followed.
            let line = self.line();
            if self.ident() == Some("where") {
                while !self.at_end() && self.line() == line && !self.is_punct(',') && !self.is_punct('}') {
                    self.pos += 1;
                }
            }
            if self.ident() == Some("with") && self.peek_at(1) == Some(&Tok::Punct('{')) {
                self.pos += 1;
                self.skip_block();
            }
            if !self.eat_punct(',') {
                return out;
            }
        }
    }

    fn element_expr(&mut self) -> Option<ElementExpr> {
        if self.eat_punct('*') {
            return Some(ElementExpr::Wildcard);
        }
        let r = self.reference()?;
        let selector = match self.peek() {
            Some(Tok::DotStar) => Selector::Children,
            Some(Tok::DotStarStar) => Selector::Descendants,
            Some(Tok::DotUnderscore) => Selector::Expanded,
            _ => Selector::Itself,
        };
        if selector != Selector::Itself {
            self.pos += 1;
        }
        Some(ElementExpr::Ref(r, selector))
    }

    fn starts_element_expr(&self) -> bool {
        matches!(self.peek(), Some(Tok::Ident(_) | Tok::Punct('*')))
    }

    fn expr(&mut self) -> Option<Expr> {
        if matches!(self.peek(), Some(Tok::Arrow)) {
            self.pos += 1;
            let e = self.element_expr()?;
            if matches!(self.peek(), Some(Tok::Arrow)) && !self.next_is_target() {
                self.pos += 1;
                return Some(Expr::InOut(e));
            }
            return Some(Expr::Incoming(e));
        }
        let source = self.element_expr()?;
        match self.peek() {
            Some(Tok::Arrow | Tok::BiArrow) => {
                let both = matches!(self.peek(), Some(Tok::BiArrow));
                let arrow_line = self.line();
                self.pos += 1;
                // A target on the next line is the next statement, not this
                // relation's target (`a ->` ends the line).
                if self.starts_element_expr() && self.line() == arrow_line {
                    let target = self.element_expr()?;
                    return Some(Expr::Relation { source, target, both });
                }
                Some(Expr::Outgoing(source))
            }
            _ => Some(match source {
                ElementExpr::Wildcard => Expr::Wildcard,
                ElementExpr::Ref(r, s) => Expr::Element(r, s),
            }),
        }
    }

    /// After `-> a`, whether the next `->` leads to a target (`-> a -> b`
    /// is not a LikeC4 form; `-> a ->` is). A target follows when an
    /// element starts right after the arrow on the same line.
    fn next_is_target(&self) -> bool {
        matches!(self.peek_at(1), Some(Tok::Ident(_) | Tok::Punct('*'))) && self.line_at(1) == self.line_at(0)
    }

    /// The statements of a `deployment` block, `{` eaten.
    fn deployment_body(&mut self) -> Vec<RawDeployNode> {
        let mut nodes = Vec::new();
        while !self.close() {
            let line = self.line();
            let start = self.pos;
            match self.deployment_statement(&[]) {
                Some(node) => nodes.push(node),
                None => {
                    if self.pos == start {
                        self.pos += 1;
                    }
                    self.skip_line(line);
                }
            }
        }
        nodes
    }

    fn deploy_decl(
        &mut self,
        scope: &[String],
        name: String,
        kind: Option<String>,
        instance_of: Option<Ref>,
        line: u32,
    ) -> RawDeployNode {
        let mut props = Props::default();
        self.positional(&mut props);
        let mut children = Vec::new();
        if self.eat_punct('{') {
            let inner: Vec<String> = scope.iter().cloned().chain([name.clone()]).collect();
            // Properties, nested nodes and relations share the block.
            while !self.close() {
                let l = self.line();
                if self.property(&mut props) {
                    continue;
                }
                let before = self.pos;
                if let Some(n) = self.deployment_statement(&inner) {
                    children.push(n);
                } else {
                    if self.pos == before {
                        self.pos += 1;
                    }
                    self.skip_line(l);
                }
            }
        }
        RawDeployNode { name, kind, instance_of, props, children, line }
    }

    /// One nested node or instance, if one starts here. A relation is read
    /// into `deploy_relations` and gives `None`.
    fn deployment_statement(&mut self, scope: &[String]) -> Option<RawDeployNode> {
        let line = self.line();
        if self.ident() == Some("instanceOf") {
            self.pos += 1;
            let target = self.reference()?;
            return Some(self.deploy_decl(scope, target.last().cloned().unwrap_or_default(), None, Some(target), line));
        }
        if let (Some(name), Some(Tok::Punct('='))) = (self.ident().map(str::to_string), self.peek_at(1)) {
            self.pos += 2;
            if self.ident() == Some("instanceOf") {
                self.pos += 1;
                let target = self.reference();
                return Some(self.deploy_decl(scope, name, None, target, line));
            }
            let kind = self.ident().map(str::to_string)?;
            self.pos += 1;
            return Some(self.deploy_decl(scope, name, Some(kind), None, line));
        }
        if matches!(self.peek(), Some(Tok::Arrow | Tok::KindOpen)) && !scope.is_empty() {
            self.deploy_relation(scope, None, line);
            return None;
        }
        let start = self.pos;
        if let Some(source) = self.reference() {
            if matches!(self.peek(), Some(Tok::Arrow | Tok::KindOpen | Tok::BiArrow)) {
                self.deploy_relation(scope, Some(source), line);
                return None;
            }
            self.pos = start;
        }
        if let (Some(kind), Some(name)) = (self.ident().map(str::to_string), self.ident_at(1).map(str::to_string))
            && !ELEMENT_PROPS.contains(&kind.as_str())
            && self.line_at(1) == line
            && !matches!(self.peek_at(2), Some(Tok::Arrow | Tok::Punct('.')))
        {
            self.pos += 2;
            return Some(self.deploy_decl(scope, name, Some(kind), None, line));
        }
        None
    }

    /// A relation inside `deployment`: parsed like a model one, kept apart.
    fn deploy_relation(&mut self, scope: &[String], source: Option<Ref>, line: u32) {
        let before = self.file.relations.len();
        self.relation(scope, source, line);
        let added: Vec<_> = self.file.relations.drain(before..).collect();
        self.file.deploy_relations.extend(added);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(s: &str) -> Ref {
        s.split('.').map(str::to_string).collect()
    }

    #[test]
    fn specification_kinds_tags_and_colors() {
        let f = parse(
            "specification {
               element actor { notation 'Person'\n style { shape person\n color secondary } }
               element system
               relationship ros { color amber\n line dotted }
               deploymentNode machine
               tag external
               color brand #3b82f6
             }",
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        assert_eq!(f.spec.elements[0].0, "actor");
        assert_eq!(f.spec.elements[0].1.notation.as_deref(), Some("Person"));
        assert_eq!(f.spec.elements[0].1.style.shape.as_deref(), Some("person"));
        assert_eq!(f.spec.elements[1].0, "system");
        assert_eq!(f.spec.relationships[0].1.style.line.as_deref(), Some("dotted"));
        assert_eq!(f.spec.deployment_nodes[0].0, "machine");
        assert_eq!(f.spec.tags, ["external"]);
        assert_eq!(f.spec.colors, [("brand".to_string(), "#3b82f6".to_string())]);
    }

    #[test]
    fn model_elements_relations_and_props() {
        let f = parse(
            "model {
               dev = actor 'Developer' {
                 description 'Writes code'
               }
               system cloud 'Cloud' 'Hosts things' {
                 #external
                 technology 'k8s'
                 api = container 'API' {
                   style { color green }
                   -> db 'reads' 'SQL'
                   link https://example.com 'Docs'
                   icon tech:rust
                 }
                 db = database 'DB'
               }
               dev -> cloud.api 'calls' {
                 technology 'HTTPS'
                 line dashed
               }
               cloud.api -[grpc]-> cloud.db
             }",
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        let [dev, cloud] = &f.elements[..] else { panic!("{:#?}", f.elements) };
        assert_eq!((dev.name.as_str(), dev.kind.as_str()), ("dev", "actor"));
        assert_eq!(dev.props.description.as_deref(), Some("Writes code"));
        assert_eq!((cloud.name.as_str(), cloud.kind.as_str()), ("cloud", "system"));
        assert_eq!(cloud.props.description.as_deref(), Some("Hosts things"));
        assert_eq!(cloud.props.technology.as_deref(), Some("k8s"));
        assert_eq!(cloud.props.tags, ["external"]);
        assert_eq!(cloud.children.len(), 2);
        assert_eq!(cloud.children[0].props.style.color.as_deref(), Some("green"));

        assert_eq!(f.relations.len(), 3);
        let inner = &f.relations[0];
        assert_eq!(inner.scope, ["cloud", "api"]);
        assert_eq!(inner.source, None);
        assert_eq!(inner.target, r("db"));
        assert_eq!(inner.props.title.as_deref(), Some("reads"));
        assert_eq!(inner.props.technology.as_deref(), Some("SQL"));
        let calls = &f.relations[1];
        assert_eq!(calls.source, Some(r("dev")));
        assert_eq!(calls.props.technology.as_deref(), Some("HTTPS"));
        assert_eq!(calls.props.style.line.as_deref(), Some("dashed"));
        assert_eq!(f.relations[2].kind.as_deref(), Some("grpc"));
    }

    #[test]
    fn bidirectional_relation_is_two() {
        let f = parse("model { a = x\n b = x\n a <-> b 'sync' }");
        assert_eq!(f.relations.len(), 2);
        assert_eq!((f.relations[1].source.clone(), f.relations[1].target.clone()), (Some(r("b")), r("a")));
    }

    #[test]
    fn views_rules_and_layout() {
        let f = parse(
            "views 'Overview' {
               view index {
                 title 'Landscape'
                 include *, cloud.api.*, db.**
                 include -> cloud ->, -> api, api ->, a -> b, x <-> y
                 exclude cloud.db where kind is database
                 include api with { color red }
                 autoLayout LeftRight
               }
               view api of cloud.api {
                 include *
               }
             }",
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        let index = &f.views[0];
        assert_eq!(index.title.as_deref(), Some("Landscape"));
        assert_eq!(index.direction, Direction::LeftRight);
        assert_eq!(
            index.rules[0].exprs,
            [Expr::Wildcard, Expr::Element(r("cloud.api"), Selector::Children), Expr::Element(r("db"), Selector::Descendants)]
        );
        let e = |s: &str| ElementExpr::Ref(r(s), Selector::Itself);
        assert_eq!(
            index.rules[1].exprs,
            [
                Expr::InOut(e("cloud")),
                Expr::Incoming(e("api")),
                Expr::Outgoing(e("api")),
                Expr::Relation { source: e("a"), target: e("b"), both: false },
                Expr::Relation { source: e("x"), target: e("y"), both: true },
            ]
        );
        assert!(!index.rules[2].include);
        assert_eq!(index.rules[2].exprs, [Expr::Element(r("cloud.db"), Selector::Itself)]);
        assert_eq!(index.rules[3].exprs, [Expr::Element(r("api"), Selector::Itself)]);
        assert_eq!(f.views[1].kind, RawViewKind::Element { of: Some(r("cloud.api")) });
    }

    #[test]
    fn dynamic_view_steps() {
        let f = parse(
            "views {
               dynamic view flow {
                 title 'Flow'
                 dev -[http]-> cloud.api 'request'
                 parallel {
                   cloud.api -> cloud.db 'query' { notes 'fast' }
                 }
                 dev <- cloud.api 'response'
                 autoLayout LeftRight
               }
             }",
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        let v = &f.views[0];
        assert_eq!(v.kind, RawViewKind::Dynamic);
        let steps: Vec<_> = v.steps.iter().map(|s| (s.source.join("."), s.target.join("."), s.label.clone())).collect();
        assert_eq!(
            steps,
            [
                ("dev".into(), "cloud.api".into(), Some("request".into())),
                ("cloud.api".into(), "cloud.db".into(), Some("query".into())),
                ("cloud.api".into(), "dev".into(), Some("response".into())),
            ]
        );
        assert_eq!(v.direction, Direction::LeftRight);
    }

    #[test]
    fn deployment_nodes_and_instances() {
        let f = parse(
            "deployment {
               prod = environment 'Production' {
                 vm = machine 'VM' {
                   technology 'Linux'
                   instanceOf cloud.api
                   db = instanceOf cloud.db 'Primary'
                 }
               }
               environment dev {
                 instanceOf cloud.api
               }
               prod.vm.api -[http]-> prod.vm.db 'local'
             }
             views { deployment view prod { include prod.** } }",
        );
        assert!(f.errors.is_empty(), "{:?}", f.errors);
        let [prod, dev] = &f.deployment[..] else { panic!("{:#?}", f.deployment) };
        assert_eq!((prod.name.as_str(), prod.kind.as_deref()), ("prod", Some("environment")));
        let vm = &prod.children[0];
        assert_eq!(vm.props.technology.as_deref(), Some("Linux"));
        assert_eq!(vm.children.len(), 2);
        assert_eq!((vm.children[0].name.as_str(), vm.children[0].instance_of.clone()), ("api", Some(r("cloud.api"))));
        assert_eq!(vm.children[1].name, "db");
        assert_eq!(vm.children[1].props.title.as_deref(), Some("Primary"));
        assert_eq!(dev.kind.as_deref(), Some("environment"));
        assert_eq!(dev.children[0].instance_of, Some(r("cloud.api")));
        assert_eq!(f.deploy_relations.len(), 1);
        assert_eq!(f.deploy_relations[0].source, Some(r("prod.vm.api")));
        assert_eq!(f.deploy_relations[0].kind.as_deref(), Some("http"));
        assert!(f.relations.is_empty());
        assert_eq!(f.views[0].kind, RawViewKind::Deployment);
        assert_eq!(f.views[0].rules[0].exprs, [Expr::Element(r("prod"), Selector::Descendants)]);
    }

    #[test]
    fn extend_adds_children() {
        let f = parse("model { extend cloud.api { worker = component 'Worker' } }");
        assert_eq!(f.extends[0].target, r("cloud.api"));
        assert_eq!(f.extends[0].children[0].name, "worker");
    }
}
