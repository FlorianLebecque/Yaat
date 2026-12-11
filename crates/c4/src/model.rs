//! One resolved model from every parsed file of a workspace: elements with
//! their full names, relations and views pointing at element ids, the
//! deployment tree, and the problems found (references that resolve to
//! nothing, duplicate names, syntax errors).
//!
//! A reference resolves like LikeC4's: its first name is looked up from the
//! innermost enclosing element outward, then as a name unique in the whole
//! model; the rest of the dotted path descends through children.

use std::{collections::HashMap, ops::Range, path::PathBuf};

use crate::parse::{self, Direction, ElementExpr, Expr, File, KindSpec, Props, RawDeployNode, RawElement, RawViewKind, Ref, Selector, Style};

pub type Id = usize;

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// `cloud.api`
    pub fqn: String,
    pub name: String,
    pub kind: String,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub title: String,
    pub description: Option<String>,
    pub technology: Option<String>,
    pub notation: Option<String>,
    pub tags: Vec<String>,
    pub style: Style,
    pub source: Source,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// Index into `Model::files`.
    pub file: usize,
    pub line: u32,
}

/// A place a source names an element by its own name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Occurrence {
    /// Index into `Model::files`.
    pub file: usize,
    /// Byte range of the name in that file's source: exactly the element's
    /// own `name`.
    pub span: Range<usize>,
    /// 1-based line of the name.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub source: Id,
    pub target: Id,
    pub title: Option<String>,
    pub technology: Option<String>,
    pub kind: Option<String>,
    pub tags: Vec<String>,
    pub style: Style,
    /// Where the relation is written.
    pub at: Source,
}

/// A predicate side: an element (with a selector), or any (`*`).
pub type Side = Option<(Id, Selector)>;

#[derive(Clone, Debug, PartialEq)]
pub enum Pred {
    Wildcard,
    Element(Id, Selector),
    Relation { source: Side, target: Side, both: bool },
    Incoming(Side),
    Outgoing(Side),
    InOut(Side),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub include: bool,
    pub preds: Vec<Pred>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub source: Id,
    pub target: Id,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewKind {
    /// Predicates name elements.
    Element { of: Option<Id> },
    /// Predicates name elements; steps are the edges.
    Dynamic { steps: Vec<Step> },
    /// Predicates name deployment nodes.
    Deployment,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub id: String,
    pub kind: ViewKind,
    pub title: String,
    pub description: Option<String>,
    pub rules: Vec<Rule>,
    pub direction: Direction,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeployNode {
    /// `prod.vm.api`
    pub fqn: String,
    pub name: String,
    /// The node kind; `None` for an instance.
    pub kind: Option<String>,
    /// The element an instance deploys.
    pub instance_of: Option<Id>,
    pub parent: Option<Id>,
    pub children: Vec<Id>,
    pub title: String,
    pub description: Option<String>,
    pub technology: Option<String>,
    pub tags: Vec<String>,
    pub style: Style,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub source: Source,
    pub message: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub files: Vec<PathBuf>,
    pub elements: Vec<Element>,
    pub relations: Vec<Relation>,
    pub views: Vec<View>,
    pub deployment: Vec<DeployNode>,
    /// Relations written in `deployment`: `source` and `target` are
    /// deployment node ids.
    pub deploy_relations: Vec<Relation>,
    /// `color name #hex` from the specification.
    pub colors: Vec<(String, String)>,
    pub problems: Vec<Problem>,
    by_fqn: HashMap<String, Id>,
    /// Where each element is named, in the order found.
    occurrences: HashMap<Id, Vec<Occurrence>>,
    /// Deployment instances written without a name: element, file, byte
    /// offset of `instanceOf`, the name the instance takes.
    unnamed: Vec<(Id, usize, usize, String)>,
    deploy_by_fqn: HashMap<String, Id>,
}

impl Model {
    /// Builds the model from parsed files, in the order given.
    pub fn build(files: Vec<(PathBuf, File)>) -> Model {
        let mut m = Model::default();
        let mut element_kinds: HashMap<String, KindSpec> = HashMap::new();
        let mut relation_kinds: HashMap<String, KindSpec> = HashMap::new();
        let mut node_kinds: HashMap<String, KindSpec> = HashMap::new();
        for (_, f) in &files {
            element_kinds.extend(f.spec.elements.iter().cloned());
            relation_kinds.extend(f.spec.relationships.iter().cloned());
            node_kinds.extend(f.spec.deployment_nodes.iter().cloned());
            m.colors.extend(f.spec.colors.iter().cloned());
        }

        for (i, (path, f)) in files.iter().enumerate() {
            m.files.push(path.clone());
            for e in &f.errors {
                m.problem(Source { file: i, line: e.line }, e.message.clone());
            }
            for e in &f.elements {
                m.add_element(e, None, i, &element_kinds);
            }
        }
        for (i, (_, f)) in files.iter().enumerate() {
            for x in &f.extends {
                let source = Source { file: i, line: x.line };
                match m.resolve_at(i, &[], &x.target) {
                    Some(parent) => {
                        for e in &x.children {
                            m.add_element(e, Some(parent), i, &element_kinds);
                        }
                    }
                    None => m.problem(source, format!("extend: no element {}", x.target.join("."))),
                }
            }
        }
        for (i, (_, f)) in files.iter().enumerate() {
            for r in &f.relations {
                let source = Source { file: i, line: r.line };
                let from = match &r.source {
                    Some(s) => m.resolve_at(i, &r.scope, s),
                    None => m.by_fqn.get(&r.scope.join(".")).copied(),
                };
                let to = m.resolve_at(i, &r.scope, &r.target);
                let (Some(from), Some(to)) = (from, to) else {
                    let name = |o: &Option<Ref>| o.as_ref().map_or_else(|| r.scope.join("."), |x| x.join("."));
                    m.problem(source, format!("relation {} -> {}: unknown element", name(&r.source), r.target.join(".")));
                    continue;
                };
                let base = r.kind.as_ref().and_then(|k| relation_kinds.get(k)).cloned().unwrap_or_default();
                m.relations.push(Relation {
                    source: from,
                    target: to,
                    title: r.props.title.clone(),
                    technology: r.props.technology.clone().or(base.technology),
                    kind: r.kind.clone(),
                    tags: r.props.tags.clone(),
                    style: r.props.style.over(&base.style),
                    at: source,
                });
            }
        }
        for (i, (_, f)) in files.iter().enumerate() {
            for n in &f.deployment {
                m.add_deploy_node(n, None, i, &node_kinds);
            }
        }
        for (i, (_, f)) in files.iter().enumerate() {
            for r in &f.deploy_relations {
                let source = Source { file: i, line: r.line };
                let from = match &r.source {
                    Some(s) => m.resolve_deploy(&r.scope, s),
                    None => m.deploy_by_fqn.get(&r.scope.join(".")).copied(),
                };
                let to = m.resolve_deploy(&r.scope, &r.target);
                let (Some(from), Some(to)) = (from, to) else {
                    m.problem(source, format!("deployment relation to {}: unknown node", r.target.join(".")));
                    continue;
                };
                let base = r.kind.as_ref().and_then(|k| relation_kinds.get(k)).cloned().unwrap_or_default();
                m.deploy_relations.push(Relation {
                    source: from,
                    target: to,
                    title: r.props.title.clone(),
                    technology: r.props.technology.clone().or(base.technology),
                    kind: r.kind.clone(),
                    tags: r.props.tags.clone(),
                    style: r.props.style.over(&base.style),
                    at: source,
                });
            }
        }
        for (i, (_, f)) in files.iter().enumerate() {
            for v in &f.views {
                m.add_view(v, i);
            }
        }
        m
    }

    fn problem(&mut self, source: Source, message: impl Into<String>) {
        self.problems.push(Problem { source, message: message.into() });
    }

    fn add_element(&mut self, raw: &RawElement, parent: Option<Id>, file: usize, kinds: &HashMap<String, KindSpec>) {
        let source = Source { file, line: raw.line };
        let fqn = match parent {
            Some(p) => format!("{}.{}", self.elements[p].fqn, raw.name),
            None => raw.name.clone(),
        };
        if self.by_fqn.contains_key(&fqn) {
            self.problem(source, format!("{fqn} is declared twice"));
            return;
        }
        let spec = kinds.get(&raw.kind).cloned().unwrap_or_default();
        if !kinds.is_empty() && !kinds.contains_key(&raw.kind) {
            self.problem(source, format!("{fqn}: unknown element kind {}", raw.kind));
        }
        let id = self.elements.len();
        self.elements.push(element_from(raw, fqn.clone(), parent, &spec, source));
        self.by_fqn.insert(fqn, id);
        let name = &raw.name_loc;
        self.occurrences.entry(id).or_default().push(Occurrence { file, span: name.span.clone(), line: name.line });
        if let Some(p) = parent {
            self.elements[p].children.push(id);
        }
        for child in &raw.children {
            self.add_element(child, Some(id), file, kinds);
        }
    }

    fn add_deploy_node(&mut self, raw: &RawDeployNode, parent: Option<Id>, file: usize, kinds: &HashMap<String, KindSpec>) {
        let source = Source { file, line: raw.line };
        let fqn = match parent {
            Some(p) => format!("{}.{}", self.deployment[p].fqn, raw.name),
            None => raw.name.clone(),
        };
        if self.deploy_by_fqn.contains_key(&fqn) {
            self.problem(source, format!("deployment {fqn} is declared twice"));
            return;
        }
        let instance_of = match &raw.instance_of {
            Some(r) => match self.resolve_at(file, &[], r) {
                Some(e) => Some(e),
                None => {
                    self.problem(source, format!("{fqn}: instanceOf unknown element {}", r.join(".")));
                    return;
                }
            },
            None => None,
        };
        let (title, description, technology, style) = match instance_of {
            Some(e) => {
                let el = &self.elements[e];
                (
                    raw.props.title.clone().unwrap_or_else(|| el.title.clone()),
                    raw.props.description.clone().or_else(|| el.description.clone()),
                    raw.props.technology.clone().or_else(|| el.technology.clone()),
                    raw.props.style.over(&el.style),
                )
            }
            None => {
                let spec = raw.kind.as_ref().and_then(|k| kinds.get(k)).cloned().unwrap_or_default();
                (
                    raw.props.title.clone().unwrap_or_else(|| raw.name.clone()),
                    raw.props.description.clone(),
                    raw.props.technology.clone().or(spec.technology),
                    raw.props.style.over(&spec.style),
                )
            }
        };
        let id = self.deployment.len();
        self.deployment.push(DeployNode {
            fqn: fqn.clone(),
            name: raw.name.clone(),
            kind: raw.kind.clone(),
            instance_of,
            parent,
            children: Vec::new(),
            title,
            description,
            technology,
            tags: raw.props.tags.clone(),
            style,
            source,
        });
        self.deploy_by_fqn.insert(fqn, id);
        if let (Some(e), Some(at)) = (instance_of, raw.unnamed_at) {
            self.unnamed.push((e, file, at, raw.name.clone()));
        }
        if let Some(p) = parent {
            self.deployment[p].children.push(id);
        }
        for child in &raw.children {
            self.add_deploy_node(child, Some(id), file, kinds);
        }
    }

    fn add_view(&mut self, raw: &parse::RawView, file: usize) {
        let source = Source { file, line: raw.line };
        let deployment = raw.kind == RawViewKind::Deployment;
        let mut problems = Vec::new();
        let mut found = Vec::new();
        let mut side = |m: &Model, e: &ElementExpr| -> Result<Side, ()> {
            match e {
                ElementExpr::Wildcard => Ok(None),
                ElementExpr::Ref(r, sel) => {
                    let id = if deployment { m.resolve_deploy(&[], r) } else { m.resolve_found(file, &[], r, &mut found) };
                    match id {
                        Some(id) => Ok(Some((id, *sel))),
                        None => {
                            problems.push(format!("view {}: unknown {}", raw.id, r.join(".")));
                            Err(())
                        }
                    }
                }
            }
        };
        let mut rules = Vec::new();
        for rule in &raw.rules {
            let mut preds = Vec::new();
            for expr in &rule.exprs {
                let pred = match expr {
                    Expr::Wildcard => Ok(Pred::Wildcard),
                    Expr::Element(r, sel) => {
                        side(self, &ElementExpr::Ref(r.clone(), *sel)).map(|s| s.map_or(Pred::Wildcard, |(id, sel)| Pred::Element(id, sel)))
                    }
                    Expr::Relation { source, target, both } => side(self, source)
                        .and_then(|s| side(self, target).map(|t| Pred::Relation { source: s, target: t, both: *both })),
                    Expr::Incoming(e) => side(self, e).map(Pred::Incoming),
                    Expr::Outgoing(e) => side(self, e).map(Pred::Outgoing),
                    Expr::InOut(e) => side(self, e).map(Pred::InOut),
                };
                if let Ok(p) = pred {
                    preds.push(p);
                }
            }
            rules.push(Rule { include: rule.include, preds });
        }
        let kind = match &raw.kind {
            RawViewKind::Element { of } => {
                let of = of.as_ref().and_then(|r| {
                    let id = self.resolve_at(file, &[], r);
                    if id.is_none() {
                        problems.push(format!("view {}: of unknown element {}", raw.id, r.join(".")));
                    }
                    id
                });
                ViewKind::Element { of }
            }
            RawViewKind::Dynamic => {
                let mut steps = Vec::new();
                for s in &raw.steps {
                    match (self.resolve_at(file, &[], &s.source), self.resolve_at(file, &[], &s.target)) {
                        (Some(a), Some(b)) => steps.push(Step { source: a, target: b, label: s.label.clone() }),
                        _ => problems.push(format!(
                            "view {}: step {} -> {}: unknown element",
                            raw.id,
                            s.source.join("."),
                            s.target.join(".")
                        )),
                    }
                }
                ViewKind::Dynamic { steps }
            }
            RawViewKind::Deployment => ViewKind::Deployment,
        };
        for (id, o) in found {
            self.occurrences.entry(id).or_default().push(o);
        }
        for p in problems {
            self.problem(source, p);
        }
        if self.views.iter().any(|v| v.id == raw.id) {
            self.problem(source, format!("view {} is declared twice", raw.id));
            return;
        }
        let title = raw.title.clone().unwrap_or_else(|| match &kind {
            ViewKind::Element { of: Some(e) } => self.elements[*e].title.clone(),
            _ => raw.id.clone(),
        });
        self.views.push(View {
            id: raw.id.clone(),
            kind,
            title,
            description: raw.description.clone(),
            rules,
            direction: raw.direction,
            source,
        });
    }

    pub fn element(&self, fqn: &str) -> Option<Id> {
        self.by_fqn.get(fqn).copied()
    }

    pub fn deploy_node(&self, fqn: &str) -> Option<Id> {
        self.deploy_by_fqn.get(fqn).copied()
    }

    pub fn view(&self, id: &str) -> Option<&View> {
        self.views.iter().find(|v| v.id == id)
    }

    /// Every place a source names element `id` by its own name: its
    /// declaration and each segment of a resolved reference that stands for
    /// it (`a.b.c` naming `x.a.b.c` names `x.a` by `a`, `x.a.b` by `b`).
    /// Sorted by file and position, without duplicates.
    pub fn occurrences(&self, id: Id) -> Vec<Occurrence> {
        let mut out = self.occurrences.get(&id).cloned().unwrap_or_default();
        out.sort_by_key(|o| (o.file, o.span.start));
        out.dedup();
        out
    }

    /// The deployment instances of element `id` written without a name
    /// (`instanceOf a.b`, which takes the element's name): `(file, byte
    /// offset of instanceOf, the name it takes)`.
    pub fn unnamed_instances(&self, id: Id) -> Vec<(usize, usize, String)> {
        self.unnamed.iter().filter(|u| u.0 == id).map(|u| (u.1, u.2, u.3.clone())).collect()
    }

    /// `ancestor` is `id` or one of its parents.
    pub fn is_self_or_ancestor(&self, ancestor: Id, mut id: Id) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.elements[id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    pub fn is_deploy_self_or_ancestor(&self, ancestor: Id, mut id: Id) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.deployment[id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Resolves a reference written inside the element `scope` (full name
    /// segments, outermost first).
    pub fn resolve(&self, scope: &[String], r: &Ref) -> Option<Id> {
        self.resolve_path(scope, r).and_then(|p| p.last().copied())
    }

    /// Like `resolve`, and notes where the reference names each element on
    /// its way, for [`Model::occurrences`].
    fn resolve_at(&mut self, file: usize, scope: &[String], r: &Ref) -> Option<Id> {
        let mut found = Vec::new();
        let id = self.resolve_found(file, scope, r, &mut found);
        for (id, o) in found {
            self.occurrences.entry(id).or_default().push(o);
        }
        id
    }

    fn resolve_found(&self, file: usize, scope: &[String], r: &Ref, found: &mut Vec<(Id, Occurrence)>) -> Option<Id> {
        let path = self.resolve_path(scope, r)?;
        // `this` and `it` name the enclosing element without its name.
        let keyword = !scope.is_empty() && r.first().is_some_and(|f| matches!(f.as_str(), "this" | "it"));
        for (k, (id, loc)) in path.iter().zip(&r.locs).enumerate() {
            if !(keyword && k == 0) {
                found.push((*id, Occurrence { file, span: loc.span.clone(), line: loc.line }));
            }
        }
        path.last().copied()
    }

    /// The element each name of the reference stands for, outermost first.
    fn resolve_path(&self, scope: &[String], r: &Ref) -> Option<Vec<Id>> {
        let (first, rest) = r.split_first()?;
        let mut id = if matches!(first.as_str(), "this" | "it") && !scope.is_empty() {
            self.by_fqn.get(&scope.join(".")).copied()
        } else {
            (0..=scope.len())
                .rev()
                .find_map(|k| {
                    let fqn: Vec<&str> = scope[..k].iter().map(String::as_str).chain([first.as_str()]).collect();
                    self.by_fqn.get(&fqn.join(".")).copied()
                })
                .or_else(|| unique(self.elements.iter().enumerate().filter(|(_, e)| e.name == *first).map(|(i, _)| i)))
        }?;
        let mut path = vec![id];
        for name in rest {
            id = *self.elements[id].children.iter().find(|c| self.elements[**c].name == *name)?;
            path.push(id);
        }
        Some(path)
    }

    /// Resolves a deployment reference written inside node `scope`, like
    /// `resolve` does for elements.
    pub fn resolve_deploy(&self, scope: &[String], r: &Ref) -> Option<Id> {
        let (first, rest) = r.split_first()?;
        let mut id = (0..=scope.len())
            .rev()
            .find_map(|k| {
                let fqn: Vec<&str> = scope[..k].iter().map(String::as_str).chain([first.as_str()]).collect();
                self.deploy_by_fqn.get(&fqn.join(".")).copied()
            })
            .or_else(|| unique(self.deployment.iter().enumerate().filter(|(_, n)| n.name == *first).map(|(i, _)| i)))?;
        for name in rest {
            id = *self.deployment[id].children.iter().find(|c| self.deployment[**c].name == *name)?;
        }
        Some(id)
    }
}

fn unique(mut it: impl Iterator<Item = Id>) -> Option<Id> {
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

fn element_from(raw: &RawElement, fqn: String, parent: Option<Id>, spec: &KindSpec, source: Source) -> Element {
    let Props { title, description, technology, tags, style } = &raw.props;
    Element {
        fqn,
        name: raw.name.clone(),
        kind: raw.kind.clone(),
        parent,
        children: Vec::new(),
        title: title.clone().unwrap_or_else(|| raw.name.clone()),
        description: description.clone(),
        technology: technology.clone().or_else(|| spec.technology.clone()),
        notation: spec.notation.clone(),
        tags: tags.clone(),
        style: style.over(&spec.style),
        source,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn model(files: &[&str]) -> Model {
        Model::build(files.iter().enumerate().map(|(i, s)| (PathBuf::from(format!("f{i}.c4")), parse::parse(s))).collect())
    }

    pub const SAMPLE: &str = "
        specification {
          element actor { style { shape person } }
          element system
          element container { technology 'Rust' }
          relationship grpc { line dotted }
          deploymentNode node
        }
        model {
          dev = actor 'Developer'
          cloud = system 'Cloud' {
            api = container 'API' {
              -> db 'reads'
            }
            db = container 'DB' { style { shape storage } }
          }
          mail = system 'Mail'
          dev -> api 'calls'
          cloud.api -[grpc]-> mail 'sends'
        }
        deployment {
          prod = node 'Prod' {
            vm = node {
              instanceOf cloud.api
              store = instanceOf db
              api -> store 'local socket'
            }
          }
        }
        views {
          view index { include * }
          view cloud of cloud { include * }
        }
    ";

    #[test]
    fn elements_get_full_names_titles_and_kind_styles() {
        let m = model(&[SAMPLE]);
        assert!(m.problems.is_empty(), "{:?}", m.problems);
        let api = &m.elements[m.element("cloud.api").unwrap()];
        assert_eq!(api.title, "API");
        assert_eq!(api.technology.as_deref(), Some("Rust"), "from its kind");
        assert_eq!(api.parent, m.element("cloud"));
        assert_eq!(m.elements[m.element("dev").unwrap()].style.shape.as_deref(), Some("person"));
        assert_eq!(m.elements[m.element("cloud.db").unwrap()].style.shape.as_deref(), Some("storage"));
    }

    #[test]
    fn relations_resolve_from_scope_then_by_unique_name() {
        let m = model(&[SAMPLE]);
        let id = |f: &str| m.element(f).unwrap();
        let pairs: Vec<_> = m.relations.iter().map(|r| (r.source, r.target)).collect();
        assert_eq!(pairs, [(id("cloud.api"), id("cloud.db")), (id("dev"), id("cloud.api")), (id("cloud.api"), id("mail"))]);
        assert_eq!(m.relations[2].style.line.as_deref(), Some("dotted"), "from its kind");
    }

    #[test]
    fn deployment_instances_point_at_elements() {
        let m = model(&[SAMPLE]);
        let api = &m.deployment[m.deploy_node("prod.vm.api").unwrap()];
        assert_eq!(api.instance_of, m.element("cloud.api"));
        assert_eq!(api.title, "API");
        assert_eq!(m.deployment[m.deploy_node("prod.vm.store").unwrap()].instance_of, m.element("cloud.db"));
        assert_eq!(m.deployment[m.deploy_node("prod.vm").unwrap()].title, "vm");
        let r = &m.deploy_relations[0];
        assert_eq!((r.source, r.target), (m.deploy_node("prod.vm.api").unwrap(), m.deploy_node("prod.vm.store").unwrap()));
    }

    #[test]
    fn views_resolve_and_scoped_views_take_their_element_title() {
        let m = model(&[SAMPLE]);
        assert_eq!(m.view("cloud").unwrap().kind, ViewKind::Element { of: m.element("cloud") });
        assert_eq!(m.view("cloud").unwrap().title, "Cloud");
        assert_eq!(m.view("index").unwrap().rules[0].preds, [Pred::Wildcard]);
    }

    #[test]
    fn files_combine_and_problems_are_reported() {
        let m = model(&[
            "model { a = x }",
            "model { extend a { b = x } \n a -> nowhere \n a = x }\n views { view v { include ghost } }",
        ]);
        assert!(m.element("a.b").is_some());
        let messages: Vec<_> = m.problems.iter().map(|p| (p.source.file, p.message.as_str())).collect();
        assert!(messages.contains(&(1, "a is declared twice")), "{messages:?}");
        assert!(messages.contains(&(1, "relation a -> nowhere: unknown element")), "{messages:?}");
        assert!(messages.contains(&(1, "view v: unknown ghost")), "{messages:?}");
    }

    #[test]
    fn ambiguous_short_names_do_not_resolve() {
        let m = model(&["model { a = x { n = x } \n b = x { n = x } \n a -> n }"]);
        assert_eq!(m.relations.len(), 0);
        assert_eq!(m.problems.len(), 1);
    }

    #[test]
    fn occurrences_list_the_declaration_and_each_resolved_segment() {
        let src = "model { a = x { b = x \n -> c } \n c = x \n a.b -> c 'x' \n a -> ghost.c }";
        let m = model(&[src]);
        let at = |fqn: &str| -> Vec<&str> {
            m.occurrences(m.element(fqn).unwrap()).iter().map(|o| &src[o.span.clone()]).collect()
        };
        assert_eq!((at("a"), at("a.b"), at("c")), (vec!["a", "a", "a"], vec!["b", "b"], vec!["c", "c", "c"]));
        let lines: Vec<_> = m.occurrences(m.element("c").unwrap()).iter().map(|o| o.line).collect();
        assert_eq!(lines, [2, 3, 4]);
        assert!(m.occurrences(usize::MAX).is_empty());
    }

    #[test]
    fn relations_know_where_they_are_written() {
        let m = model(&[SAMPLE]);
        let lines: Vec<_> = m.relations.iter().map(|r| r.at.line).collect();
        assert_eq!(lines, [13, 18, 19]);
        assert!(m.relations.iter().all(|r| r.at.file == 0));
        assert_eq!(m.deploy_relations[0].at, Source { file: 0, line: 26 });
    }
}
