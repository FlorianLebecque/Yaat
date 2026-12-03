//! Computes a view: the nodes its rules include, nested when an element and
//! its descendants are both in, and the edges between them.
//!
//! Edges come from model relations, each end lifted to its nearest visible
//! self-or-ancestor; relations between one pair of nodes merge into one edge,
//! labelled `[...]` when their titles differ. In a dynamic view each step is
//! its own numbered edge. In a deployment view, relations between deployed
//! elements become edges between their instances in the same environment.

use std::collections::{HashMap, HashSet};

use crate::{
    model::{Id, Model, Pred, Side, ViewKind},
    parse::{Direction, Selector, Style},
};

/// What a node shows: a model element or a deployment node (an instance or
/// an infrastructure node).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Element(Id),
    Deploy(Id),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub subject: Subject,
    /// Its full name: what the view's predicates call it.
    pub fqn: String,
    /// Index of the nearest visible ancestor.
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub title: String,
    pub description: Option<String>,
    pub technology: Option<String>,
    /// The element kind as people read it (`notation`, else the kind).
    pub kind: String,
    pub style: Style,
    /// The view a click opens: a view scoped to this element.
    pub navigate_to: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edge {
    pub source: usize,
    pub target: usize,
    pub label: Option<String>,
    pub technology: Option<String>,
    pub style: Style,
    /// The model relations it stands for.
    pub relations: Vec<usize>,
    /// Its number, in a dynamic view (from 1).
    pub step: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ComputedView {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub direction: Direction,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

pub fn compute(model: &Model, view_id: &str) -> Option<ComputedView> {
    let view = model.view(view_id)?;
    let (nodes, edges) = match &view.kind {
        ViewKind::Element { of } => element_view(model, view_id, *of, &view.rules),
        ViewKind::Dynamic { steps } => {
            let mut set = Ordered::default();
            for s in steps {
                set.insert(s.source);
                set.insert(s.target);
            }
            apply_element_rules(model, None, &view.rules, &mut set, &mut Vec::new());
            let nodes = element_nodes(model, view_id, &set.items);
            let index = node_index(&nodes);
            let edges = steps
                .iter()
                .enumerate()
                .filter_map(|(i, s)| {
                    let (a, b) = (lift(model, &index, s.source)?, lift(model, &index, s.target)?);
                    // The model relation it follows, for its style.
                    let relation = model.relations.iter().position(|r| r.source == s.source && r.target == s.target);
                    let style = relation.map(|r| model.relations[r].style.clone()).unwrap_or_default();
                    Some(Edge {
                        source: a,
                        target: b,
                        label: s.label.clone().or_else(|| relation.and_then(|r| model.relations[r].title.clone())),
                        technology: relation.and_then(|r| model.relations[r].technology.clone()),
                        style,
                        relations: relation.into_iter().collect(),
                        step: Some(i + 1),
                    })
                })
                .collect();
            (nodes, edges)
        }
        ViewKind::Deployment => deployment_view(model, view_id, &view.rules),
    };
    Some(ComputedView {
        id: view.id.clone(),
        title: view.title.clone(),
        description: view.description.clone(),
        direction: view.direction,
        nodes,
        edges,
    })
}

/// A set that remembers insertion order, so layouts are stable.
#[derive(Default)]
struct Ordered {
    items: Vec<Id>,
    seen: HashSet<Id>,
    /// Added by an element predicate (`*`, `a`, `a.*`…) rather than a
    /// relation one: only their connections bring in implicit boxes.
    by_element: HashSet<Id>,
    /// Brought in only as a neighbour by a scoped `*`: connected to the
    /// scope's elements, not to each other.
    neighbours: HashSet<Id>,
}

impl Ordered {
    fn insert(&mut self, id: Id) {
        if self.seen.insert(id) {
            self.items.push(id);
        }
    }

    fn remove(&mut self, id: Id) {
        if self.seen.remove(&id) {
            self.items.retain(|x| *x != id);
        }
        self.by_element.remove(&id);
        self.neighbours.remove(&id);
    }

    fn clear(&mut self) {
        self.items.clear();
        self.seen.clear();
        self.by_element.clear();
        self.neighbours.clear();
    }

    fn insert_named(&mut self, id: Id) {
        self.insert(id);
        self.by_element.insert(id);
        self.neighbours.remove(&id);
    }

    fn insert_neighbour(&mut self, id: Id) {
        if !self.seen.contains(&id) {
            self.neighbours.insert(id);
        }
        self.insert(id);
        self.by_element.insert(id);
    }
}

/// The elements a selector names.
fn expand(model: &Model, id: Id, sel: Selector) -> Vec<Id> {
    let el = &model.elements[id];
    match sel {
        Selector::Itself => vec![id],
        Selector::Children => el.children.clone(),
        Selector::Expanded => std::iter::once(id).chain(el.children.iter().copied()).collect(),
        Selector::Descendants => {
            let mut out = Vec::new();
            let mut stack: Vec<Id> = el.children.iter().rev().copied().collect();
            while let Some(c) = stack.pop() {
                out.push(c);
                stack.extend(model.elements[c].children.iter().rev().copied());
            }
            out
        }
    }
}

/// Whether element `x` falls under a predicate side.
fn matches(model: &Model, side: &Side, x: Id) -> bool {
    match side {
        None => true,
        Some((id, Selector::Children | Selector::Descendants)) => x != *id && model.is_self_or_ancestor(*id, x),
        Some((id, _)) => model.is_self_or_ancestor(*id, x),
    }
}

/// `x` seen from outside `scope`: its ancestor that sits beside `scope` or
/// beside one of `scope`'s ancestors.
fn lift_outside(model: &Model, x: Id, scope: Id) -> Id {
    let mut a = x;
    while let Some(p) = model.elements[a].parent {
        if model.is_self_or_ancestor(p, scope) {
            break;
        }
        a = p;
    }
    a
}

/// Edge filters from `exclude` relation predicates: (source, target).
type Excluded = Vec<(Side, Side)>;

fn apply_element_rules(model: &Model, of: Option<Id>, rules: &[crate::model::Rule], set: &mut Ordered, excluded: &mut Excluded) {
    for rule in rules {
        for pred in &rule.preds {
            if rule.include {
                include(model, of, pred, set);
            } else {
                match pred {
                    Pred::Wildcard => set.clear(),
                    Pred::Element(id, sel) => {
                        for x in expand(model, *id, *sel) {
                            set.remove(x);
                        }
                    }
                    Pred::Relation { source, target, both } => {
                        excluded.push((*source, *target));
                        if *both {
                            excluded.push((*target, *source));
                        }
                    }
                    Pred::Incoming(side) => excluded.push((None, *side)),
                    Pred::Outgoing(side) => excluded.push((*side, None)),
                    Pred::InOut(side) => {
                        excluded.push((None, *side));
                        excluded.push((*side, None));
                    }
                }
            }
        }
    }
}

fn include(model: &Model, of: Option<Id>, pred: &Pred, set: &mut Ordered) {
    let side_nodes = |side: &Side| -> Vec<Id> { side.map(|(id, sel)| expand(model, id, sel)).unwrap_or_default() };
    match pred {
        Pred::Wildcard => match of {
            Some(e) => {
                set.insert_named(e);
                for c in &model.elements[e].children {
                    set.insert_named(*c);
                }
                for r in &model.relations {
                    let (s_in, t_in) = (model.is_self_or_ancestor(e, r.source), model.is_self_or_ancestor(e, r.target));
                    if s_in && !t_in {
                        set.insert_neighbour(lift_outside(model, r.target, e));
                    } else if t_in && !s_in {
                        set.insert_neighbour(lift_outside(model, r.source, e));
                    }
                }
            }
            None => {
                for (i, el) in model.elements.iter().enumerate() {
                    if el.parent.is_none() {
                        set.insert_named(i);
                    }
                }
            }
        },
        Pred::Element(id, sel) => {
            for x in expand(model, *id, *sel) {
                set.insert_named(x);
            }
        }
        Pred::Relation { source, target, both } => {
            let hit = model.relations.iter().filter(|r| {
                (matches(model, source, r.source) && matches(model, target, r.target))
                    || (*both && matches(model, target, r.source) && matches(model, source, r.target))
            });
            let hits: Vec<_> = hit.collect();
            if hits.is_empty() {
                return;
            }
            for (side, end) in [(source, true), (target, false)] {
                if side.is_some() {
                    for x in side_nodes(side) {
                        set.insert(x);
                    }
                } else {
                    for r in &hits {
                        set.insert(if end { r.source } else { r.target });
                    }
                }
            }
        }
        Pred::Incoming(side) | Pred::Outgoing(side) | Pred::InOut(side) => {
            let Some((anchor, _)) = side else { return };
            let (incoming, outgoing) = match pred {
                Pred::Incoming(_) => (true, false),
                Pred::Outgoing(_) => (false, true),
                _ => (true, true),
            };
            let mut found = false;
            for r in &model.relations {
                if incoming && matches(model, side, r.target) && !matches(model, side, r.source) {
                    set.insert(lift_outside(model, r.source, *anchor));
                    found = true;
                }
                if outgoing && matches(model, side, r.source) && !matches(model, side, r.target) {
                    set.insert(lift_outside(model, r.target, *anchor));
                    found = true;
                }
            }
            if found {
                for x in side_nodes(side) {
                    set.insert(x);
                }
            }
        }
    }
}

/// A tree of ids (elements or deployment nodes), for the final stage.
struct Tree<'a> {
    parent: &'a dyn Fn(Id) -> Option<Id>,
    children: &'a dyn Fn(Id) -> &'a [Id],
    roots: Vec<Id>,
}

impl Tree<'_> {
    /// `x` and its ancestors, root first.
    fn chain(&self, x: Id) -> Vec<Id> {
        let mut out = vec![x];
        let mut at = x;
        while let Some(p) = (self.parent)(at) {
            out.push(p);
            at = p;
        }
        out.reverse();
        out
    }

    fn is_self_or_ancestor(&self, ancestor: Id, x: Id) -> bool {
        let mut at = Some(x);
        while let Some(a) = at {
            if a == ancestor {
                return true;
            }
            at = (self.parent)(a);
        }
        false
    }

    /// The nearest self-or-ancestor of `x` in `set`.
    fn lift(&self, set: &HashSet<Id>, x: Id) -> Option<Id> {
        let mut at = Some(x);
        while let Some(a) = at {
            if set.contains(&a) {
                return Some(a);
            }
            at = (self.parent)(a);
        }
        None
    }

    /// Where two elements part: their deepest common ancestor, and the two
    /// ancestors-or-selves that sit side by side under it. `None` when one
    /// contains the other.
    fn split(&self, s: Id, t: Id) -> Option<(Option<Id>, Id, Id)> {
        let (cs, ct) = (self.chain(s), self.chain(t));
        let k = cs.iter().zip(&ct).position(|(a, b)| a != b)?;
        Some((k.checked_sub(1).map(|i| cs[i]), cs[k], ct[k]))
    }

    /// LikeC4's final stage over what the rules included. `candidates` are
    /// ancestors brought in implicitly: each becomes a box when it groups at
    /// least two shown things, or one beside a shown sibling. Then a lone
    /// root that was not named goes away, and so does a box around a single
    /// unconnected child that nothing connects to. `conns`: the connections
    /// between explicit things; `strict_boundaries`: a boundary that is an
    /// end of its connection does not protect it (element views).
    fn finalize(&self, explicit: &[Id], candidates: &[Id], conns: &[(Id, Id)], strict_boundaries: bool) -> Vec<Id> {
        let named: HashSet<Id> = explicit.iter().copied().collect();
        let has_final = |e: Id| named.iter().any(|x| self.is_self_or_ancestor(e, *x));
        let mut finals: Vec<Id> = explicit.to_vec();
        let mut seen = named.clone();
        for &c in candidates {
            if seen.contains(&c) {
                continue;
            }
            let shown = (self.children)(c).iter().filter(|x| has_final(**x)).count();
            let siblings: Vec<Id> = match (self.parent)(c) {
                Some(p) => (self.children)(p).to_vec(),
                None => self.roots.clone(),
            };
            if shown >= 2 || (shown == 1 && siblings.iter().any(|x| *x != c && has_final(*x))) {
                finals.push(c);
                seen.insert(c);
            }
        }

        let boundaries: HashSet<Id> = conns
            .iter()
            .filter_map(|&(s, t)| {
                let b = self.split(s, t)?.0?;
                (!strict_boundaries || (b != s && b != t)).then_some(b)
            })
            .collect();
        let in_final: HashSet<Id> = finals.iter().copied().collect();
        let parent_in_final = |x: Id| (self.parent)(x).and_then(|p| self.lift(&in_final, p));
        let roots: Vec<Id> = finals.iter().copied().filter(|x| parent_in_final(*x).is_none()).collect();
        let has_inout = |x: Id| conns.iter().any(|(s, t)| *s == x || *t == x);
        let mut removed = HashSet::new();
        if let [root] = roots[..]
            && !named.contains(&root)
        {
            removed.insert(root);
        }
        for &t in &finals {
            let kids: Vec<Id> = finals.iter().copied().filter(|x| parent_in_final(*x) == Some(t)).collect();
            let removable = !(boundaries.contains(&t) || named.contains(&t) || has_inout(t) || roots.contains(&t));
            if let [only] = kids[..]
                && !has_inout(only)
                && removable
            {
                removed.insert(t);
            }
        }
        finals.retain(|x| !removed.contains(x));
        finals
    }
}

fn element_view(model: &Model, view_id: &str, of: Option<Id>, rules: &[crate::model::Rule]) -> (Vec<Node>, Vec<Edge>) {
    let mut set = Ordered::default();
    let mut excluded = Excluded::new();
    apply_element_rules(model, of, rules, &mut set, &mut excluded);
    let parent = |x: Id| model.elements[x].parent;
    let children = |x: Id| model.elements[x].children.as_slice();
    let roots = model.elements.iter().enumerate().filter(|(_, e)| e.parent.is_none()).map(|(i, _)| i).collect();
    let tree = Tree { parent: &parent, children: &children, roots };

    // Connections between the elements the rules named: each relation, its
    // ends lifted to the nearest named self-or-ancestor. A named element
    // with named descendants takes only relations to itself: one to a hidden
    // descendant of it is not drawn.
    let lift_end = |named: &HashSet<Id>, x: Id| {
        let at = tree.lift(named, x)?;
        let shown_inside = at != x && named.iter().any(|n| *n != at && model.is_self_or_ancestor(at, *n));
        (!shown_inside).then_some(at)
    };
    let conns: Vec<(usize, Id, Id)> = model
        .relations
        .iter()
        .enumerate()
        .filter(|(_, r)| !excluded.iter().any(|(s, t)| matches(model, s, r.source) && matches(model, t, r.target)))
        .filter_map(|(i, r)| {
            let (s, t) = (lift_end(&set.seen, r.source)?, lift_end(&set.seen, r.target)?);
            if set.neighbours.contains(&s) && set.neighbours.contains(&t) {
                return None;
            }
            tree.split(s, t).map(|_| (i, s, t))
        })
        .collect();

    // Ancestors that connections cross: candidates for boxes. In a scoped
    // view, only inside the scope.
    let in_scope = |x: Id| of.is_none_or(|e| x != e && model.is_self_or_ancestor(e, x));
    let mut candidates = Vec::new();
    for &(_, s, t) in &conns {
        if !set.by_element.contains(&s) && !set.by_element.contains(&t) {
            continue;
        }
        let Some((boundary, a, b)) = tree.split(s, t) else { continue };
        let found: Vec<Id> = if a == s && b == t {
            boundary.into_iter().collect()
        } else {
            [(a != s).then_some(a), (b != t).then_some(b)].into_iter().flatten().collect()
        };
        candidates.extend(found.into_iter().filter(|x| in_scope(*x)));
    }
    let pairs: Vec<(Id, Id)> = conns.iter().map(|&(_, s, t)| (s, t)).collect();
    let finals = tree.finalize(&set.items, &candidates, &pairs, true);

    let nodes = element_nodes(model, view_id, &finals);
    let index = node_index(&nodes);
    let get = |r: usize| &model.relations[r];
    let edges = merge(
        &get,
        &nodes,
        conns.iter().filter_map(|&(r, s, t)| Some((r, *index.get(&Subject::Element(s))?, *index.get(&Subject::Element(t))?))),
    );
    let edges = drop_redundant(model, &get, &nodes, edges);
    (nodes, edges)
}

/// An edge to a node whose descendants have edges of their own keeps only
/// the relations drawn exactly between its two ends; with none, it goes.
fn drop_redundant<'a>(model: &Model, rel: &dyn Fn(usize) -> &'a crate::model::Relation, nodes: &[Node], edges: Vec<Edge>) -> Vec<Edge> {
    let contains = |a: usize, b: usize| match (nodes[a].subject, nodes[b].subject) {
        (Subject::Element(x), Subject::Element(y)) => model.is_self_or_ancestor(x, y),
        _ => false,
    };
    let nested: Vec<bool> = edges
        .iter()
        .enumerate()
        .map(|(i, e)| edges.iter().enumerate().any(|(j, f)| i != j && contains(e.source, f.source) && contains(e.target, f.target)))
        .collect();
    edges
        .into_iter()
        .zip(nested)
        .filter_map(|(mut e, nested)| {
            if nested {
                let (Subject::Element(a), Subject::Element(b)) = (nodes[e.source].subject, nodes[e.target].subject) else {
                    return Some(e);
                };
                e.relations.retain(|r| rel(*r).source == a && rel(*r).target == b);
                if e.relations.is_empty() {
                    return None;
                }
                label(&mut e, rel);
            }
            Some(e)
        })
        .collect()
}

/// Nodes for elements, nested under their nearest visible ancestor.
fn element_nodes(model: &Model, view_id: &str, ids: &[Id]) -> Vec<Node> {
    let visible: HashMap<Id, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let mut nodes: Vec<Node> = ids
        .iter()
        .map(|&id| {
            let el = &model.elements[id];
            let mut parent = el.parent;
            while let Some(p) = parent {
                if visible.contains_key(&p) {
                    break;
                }
                parent = model.elements[p].parent;
            }
            Node {
                subject: Subject::Element(id),
                fqn: el.fqn.clone(),
                parent: parent.map(|p| visible[&p]),
                children: Vec::new(),
                title: el.title.clone(),
                description: el.description.clone(),
                technology: el.technology.clone(),
                kind: el.notation.clone().unwrap_or_else(|| el.kind.clone()),
                style: el.style.clone(),
                navigate_to: scoped_view(model, id, view_id),
            }
        })
        .collect();
    link_children(&mut nodes);
    nodes
}

fn link_children(nodes: &mut [Node]) {
    for i in 0..nodes.len() {
        if let Some(p) = nodes[i].parent {
            nodes[p].children.push(i);
        }
    }
}

/// The first element view scoped to `id`, other than `current`.
fn scoped_view(model: &Model, id: Id, current: &str) -> Option<String> {
    model
        .views
        .iter()
        .find(|v| v.id != current && v.kind == ViewKind::Element { of: Some(id) })
        .map(|v| v.id.clone())
}

fn node_index(nodes: &[Node]) -> HashMap<Subject, usize> {
    nodes.iter().enumerate().map(|(i, n)| (n.subject, i)).collect()
}

/// The visible node standing for element `x`: itself or its nearest
/// visible ancestor.
fn lift(model: &Model, index: &HashMap<Subject, usize>, x: Id) -> Option<usize> {
    let mut at = Some(x);
    while let Some(a) = at {
        if let Some(n) = index.get(&Subject::Element(a)) {
            return Some(*n);
        }
        at = model.elements[a].parent;
    }
    None
}

/// One edge per (source node, target node), in the order first seen,
/// skipping loops and edges between a node and its own nesting. `pairs`:
/// (relation, source node, target node); `rel` looks a relation up.
fn merge<'a>(rel: &dyn Fn(usize) -> &'a crate::model::Relation, nodes: &[Node], pairs: impl Iterator<Item = (usize, usize, usize)>) -> Vec<Edge> {
    let is_nested = |a: usize, b: usize| {
        let mut p = nodes[b].parent;
        while let Some(x) = p {
            if x == a {
                return true;
            }
            p = nodes[x].parent;
        }
        false
    };
    let mut edges: Vec<Edge> = Vec::new();
    let mut by_pair: HashMap<(usize, usize), usize> = HashMap::new();
    for (relation, a, b) in pairs {
        if a == b || is_nested(a, b) || is_nested(b, a) {
            continue;
        }
        match by_pair.get(&(a, b)) {
            Some(&e) => {
                if !edges[e].relations.contains(&relation) {
                    edges[e].relations.push(relation);
                }
            }
            None => {
                by_pair.insert((a, b), edges.len());
                edges.push(Edge {
                    source: a,
                    target: b,
                    label: None,
                    technology: None,
                    style: Style::default(),
                    relations: vec![relation],
                    step: None,
                });
            }
        }
    }
    for e in &mut edges {
        label(e, rel);
    }
    edges
}

/// An edge's label, technology and style from its relations.
fn label<'a>(e: &mut Edge, rel: &dyn Fn(usize) -> &'a crate::model::Relation) {
    let rels: Vec<_> = e.relations.iter().map(|r| rel(*r)).collect();
    let titles: HashSet<Option<&str>> = rels.iter().map(|r| r.title.as_deref()).collect();
    e.label = if titles.len() == 1 { rels[0].title.clone() } else { Some("[...]".into()) };
    e.technology = if rels.len() == 1 { rels[0].technology.clone() } else { None };
    e.style = rels[0].style.clone();
}

/// A deployment relation's index in an edge's `relations`: after the model
/// relations.
pub fn deploy_relation_index(model: &Model, i: usize) -> usize {
    model.relations.len() + i
}

/// A relation of an edge: a model relation, or a deployment one.
pub fn relation(model: &Model, i: usize) -> &crate::model::Relation {
    model.relations.get(i).unwrap_or_else(|| &model.deploy_relations[i - model.relations.len()])
}

fn deployment_view(model: &Model, view_id: &str, rules: &[crate::model::Rule]) -> (Vec<Node>, Vec<Edge>) {
    let parent = |x: Id| model.deployment[x].parent;
    let children = |x: Id| model.deployment[x].children.as_slice();
    let roots: Vec<Id> = model.deployment.iter().enumerate().filter(|(_, n)| n.parent.is_none()).map(|(i, _)| i).collect();
    let tree = Tree { parent: &parent, children: &children, roots: roots.clone() };
    let is_instance = |x: Id| model.deployment[x].instance_of.is_some();
    let deploy_matches = |side: &Side, x: Id| match side {
        None => true,
        Some((id, Selector::Children | Selector::Descendants)) => x != *id && tree.is_self_or_ancestor(*id, x),
        Some((id, _)) => tree.is_self_or_ancestor(*id, x),
    };

    // Named nodes and instances are explicit; infrastructure reached through
    // `.*` or `.**` is a candidate box.
    let mut explicit = Ordered::default();
    let mut candidates = Ordered::default();
    let mut excluded = Excluded::new();
    for rule in rules {
        for pred in &rule.preds {
            let (named, implied): (Vec<Id>, Vec<Id>) = match pred {
                Pred::Wildcard => (roots.clone(), Vec::new()),
                Pred::Element(id, sel @ (Selector::Itself | Selector::Expanded)) => {
                    let mut named = vec![*id];
                    if *sel == Selector::Expanded {
                        named.extend(model.deployment[*id].children.iter().copied());
                    }
                    (named, Vec::new())
                }
                Pred::Element(id, sel) => {
                    let mut all = Vec::new();
                    let mut stack: Vec<Id> = model.deployment[*id].children.iter().rev().copied().collect();
                    while let Some(c) = stack.pop() {
                        all.push(c);
                        if *sel == Selector::Descendants {
                            stack.extend(model.deployment[c].children.iter().rev().copied());
                        }
                    }
                    all.into_iter().partition(|x| is_instance(*x))
                }
                Pred::Relation { source, target, both } => {
                    if !rule.include {
                        excluded.push((*source, *target));
                        if *both {
                            excluded.push((*target, *source));
                        }
                    }
                    (Vec::new(), Vec::new())
                }
                Pred::Incoming(side) | Pred::Outgoing(side) | Pred::InOut(side) => {
                    if !rule.include {
                        if !matches!(pred, Pred::Outgoing(_)) {
                            excluded.push((None, *side));
                        }
                        if !matches!(pred, Pred::Incoming(_)) {
                            excluded.push((*side, None));
                        }
                    }
                    (Vec::new(), Vec::new())
                }
            };
            if rule.include {
                named.into_iter().for_each(|x| explicit.insert(x));
                implied.into_iter().for_each(|x| candidates.insert(x));
            } else if matches!(pred, Pred::Wildcard) {
                explicit.clear();
                candidates.clear();
            } else {
                for x in named.into_iter().chain(implied) {
                    explicit.remove(x);
                    candidates.remove(x);
                }
            }
        }
    }

    // Model relations become edges between instances that are each other's
    // closest match in the deployment tree (an agent talks to the bridge on
    // its own robot, not to every bridge); deployment relations are drawn as
    // written.
    let instances: Vec<(Id, Id)> = model.deployment.iter().enumerate().filter_map(|(i, n)| Some((i, n.instance_of?))).collect();
    let depth = |a: Id, b: Id| tree.chain(a).iter().zip(tree.chain(b)).take_while(|(x, y)| **x == *y).count();
    let mut pairs: Vec<(usize, Id, Id)> = Vec::new();
    for (ri, r) in model.relations.iter().enumerate() {
        let from: Vec<Id> = instances.iter().filter(|(_, e)| model.is_self_or_ancestor(*e, r.source)).map(|(i, _)| *i).collect();
        let to: Vec<Id> = instances.iter().filter(|(_, e)| model.is_self_or_ancestor(*e, r.target)).map(|(i, _)| *i).collect();
        let best_from = |i: Id| to.iter().filter(|j| **j != i).map(|j| depth(i, *j)).max().unwrap_or(0);
        let best_to = |j: Id| from.iter().filter(|i| **i != j).map(|i| depth(*i, j)).max().unwrap_or(0);
        for &i in &from {
            for &j in &to {
                let d = depth(i, j);
                if i != j && d >= 1 && d == best_from(i) && d == best_to(j) {
                    pairs.push((ri, i, j));
                }
            }
        }
    }
    for (di, r) in model.deploy_relations.iter().enumerate() {
        pairs.push((deploy_relation_index(model, di), r.source, r.target));
    }
    pairs.retain(|(_, a, b)| !excluded.iter().any(|(s, t)| deploy_matches(s, *a) && deploy_matches(t, *b)));

    let shown: HashSet<Id> = explicit.seen.union(&candidates.seen).copied().collect();
    let conns: Vec<(usize, Id, Id)> = pairs
        .iter()
        .filter_map(|&(r, a, b)| {
            let (s, t) = (tree.lift(&shown, a)?, tree.lift(&shown, b)?);
            tree.split(s, t).map(|_| (r, s, t))
        })
        .collect();
    let conn_pairs: Vec<(Id, Id)> = conns.iter().map(|&(_, s, t)| (s, t)).collect();
    let finals = tree.finalize(&explicit.items, &candidates.items, &conn_pairs, false);

    let visible: HashMap<Id, usize> = finals.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let up = |mut at: Option<Id>| -> Option<Id> {
        while let Some(a) = at {
            if visible.contains_key(&a) {
                return Some(a);
            }
            at = model.deployment[a].parent;
        }
        None
    };
    let mut nodes: Vec<Node> = finals
        .iter()
        .map(|&id| {
            let n = &model.deployment[id];
            let element = n.instance_of.map(|e| &model.elements[e]);
            Node {
                subject: Subject::Deploy(id),
                fqn: n.fqn.clone(),
                parent: up(n.parent).map(|p| visible[&p]),
                children: Vec::new(),
                title: n.title.clone(),
                description: n.description.clone(),
                technology: n.technology.clone(),
                kind: match element {
                    Some(e) => e.notation.clone().unwrap_or_else(|| e.kind.clone()),
                    None => n.kind.clone().unwrap_or_default(),
                },
                style: n.style.clone(),
                navigate_to: n.instance_of.and_then(|e| scoped_view(model, e, view_id)),
            }
        })
        .collect();
    link_children(&mut nodes);
    let get = |r: usize| relation(model, r);
    let edges = merge(
        &get,
        &nodes,
        conns.iter().filter_map(|&(r, s, t)| Some((r, visible[&up(Some(s))?], visible[&up(Some(t))?]))),
    );
    (nodes, edges)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tests::{SAMPLE, model};

    fn titles(v: &ComputedView) -> Vec<&str> {
        v.nodes.iter().map(|n| n.fqn.as_str()).collect()
    }

    fn edges(v: &ComputedView) -> Vec<(String, String, Option<String>)> {
        v.edges.iter().map(|e| (v.nodes[e.source].fqn.clone(), v.nodes[e.target].fqn.clone(), e.label.clone())).collect()
    }

    fn e(a: &str, b: &str, label: Option<&str>) -> (String, String, Option<String>) {
        (a.into(), b.into(), label.map(Into::into))
    }

    #[test]
    fn unscoped_wildcard_is_top_level_with_lifted_merged_edges() {
        let m = model(&[SAMPLE]);
        let v = compute(&m, "index").unwrap();
        assert_eq!(titles(&v), ["dev", "cloud", "mail"]);
        assert!(v.nodes.iter().all(|n| n.parent.is_none()));
        assert_eq!(edges(&v), [e("dev", "cloud", Some("calls")), e("cloud", "mail", Some("sends"))]);
        assert_eq!(v.nodes[1].navigate_to.as_deref(), Some("cloud"), "cloud has a view of its own");
    }

    #[test]
    fn scoped_wildcard_nests_children_and_brings_neighbours() {
        let m = model(&[SAMPLE]);
        let v = compute(&m, "cloud").unwrap();
        assert_eq!(titles(&v), ["cloud", "cloud.api", "cloud.db", "dev", "mail"]);
        assert_eq!(v.nodes[1].parent, Some(0));
        assert_eq!(v.nodes[0].children, [1, 2]);
        assert_eq!(
            edges(&v),
            [e("cloud.api", "cloud.db", Some("reads")), e("dev", "cloud.api", Some("calls")), e("cloud.api", "mail", Some("sends"))]
        );
        assert_eq!(v.nodes[0].navigate_to, None, "the view itself");
    }

    #[test]
    fn several_relations_between_one_pair_merge() {
        let m = model(&["model { a = x { b = x \n c = x } \n d = x \n a.b -> d 'one' \n a.c -> d 'two' \n a.c -> d 'two' }
            views { view v { include a, d } }"]);
        let v = compute(&m, "v").unwrap();
        assert_eq!(edges(&v), [e("a", "d", Some("[...]"))]);
        assert_eq!(v.edges[0].relations.len(), 3);
    }

    #[test]
    fn selectors_relation_predicates_and_excludes() {
        let src = "model { a = x { b = x \n c = x } \n d = x \n e = x \n a.b -> d 'bd' \n a.c -> e 'ce' \n e -> d 'ed' }
            views {
              view children { include a.* }
              view rel { include a.b -> d }
              view incoming { include -> d }
              view inout { include -> a.c -> }
              view ex { include *, a.* \n exclude a.c \n exclude e -> d }
            }";
        let m = model(&[src]);
        let v = |id| compute(&m, id).unwrap();
        assert_eq!(titles(&v("children")), ["a.b", "a.c"]);
        assert_eq!(titles(&v("rel")), ["a.b", "d"]);
        assert_eq!(edges(&v("rel")), [e("a.b", "d", Some("bd"))]);
        assert_eq!(titles(&v("incoming")), ["a", "e", "d"]);
        assert_eq!(titles(&v("inout")), ["e", "a.c"]);
        let ex = v("ex");
        assert_eq!(titles(&ex), ["a", "d", "e", "a.b"]);
        // `a` is a box with `a.b` shown inside: the relation from the hidden
        // `a.c` is not drawn on it.
        assert_eq!(edges(&ex), [e("a.b", "d", Some("bd"))]);
    }

    #[test]
    fn implicit_parents_group_named_elements() {
        // LikeC4: an ancestor two named elements meet under becomes a box.
        let m = model(&["model { sys = x { a = x { a1 = x \n a2 = x } \n b = x } \n out = x
              a.a1 -> a.a2 \n a.a1 -> b \n out -> b }
            views { view v { include out, sys.a.a1, sys.a.a2, sys.b } }"]);
        let v = compute(&m, "v").unwrap();
        assert_eq!(titles(&v), ["out", "sys.a.a1", "sys.a.a2", "sys.b", "sys.a", "sys"]);
        assert_eq!(v.nodes[1].parent, Some(4));
        assert_eq!(v.nodes[4].parent, Some(5));
    }

    #[test]
    fn scoped_wildcard_neighbours_are_not_linked_to_each_other() {
        let m = model(&["model { s = x { c = x } \n n1 = x \n n2 = x \n s.c -> n1 \n n2 -> s.c \n n1 -> n2 }
            views { view v of s { include * } }"]);
        let v = compute(&m, "v").unwrap();
        assert_eq!(titles(&v), ["s", "s.c", "n1", "n2"]);
        assert_eq!(edges(&v), [e("s.c", "n1", None), e("n2", "s.c", None)]);
    }

    #[test]
    fn dynamic_view_numbers_its_steps() {
        let m = model(&[
            SAMPLE,
            "views { dynamic view flow { dev -> cloud.api 'request' \n cloud.api -> cloud.db \n cloud.api -> dev 'reply' } }",
        ]);
        let v = compute(&m, "flow").unwrap();
        assert_eq!(titles(&v), ["dev", "cloud.api", "cloud.db"]);
        assert_eq!(
            edges(&v),
            [e("dev", "cloud.api", Some("request")), e("cloud.api", "cloud.db", Some("reads")), e("cloud.api", "dev", Some("reply"))]
        );
        assert_eq!(v.edges.iter().map(|e| e.step).collect::<Vec<_>>(), [Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn deployment_view_connects_instances_within_an_environment() {
        let m = model(&[
            SAMPLE,
            "deployment { dev = node { instanceOf cloud.api \n instanceOf cloud.db } }
             views { deployment view prod { include prod.** } }",
        ]);
        assert!(m.problems.is_empty(), "{:?}", m.problems);
        let v = compute(&m, "prod").unwrap();
        // `prod.vm` is the lone root and the view never names it: LikeC4
        // leaves it out.
        assert_eq!(titles(&v), ["prod.vm.api", "prod.vm.store"]);
        assert_eq!(edges(&v), [e("prod.vm.api", "prod.vm.store", Some("[...]"))], "reads + local socket");
        assert_eq!(v.nodes[0].navigate_to.as_deref(), None, "no view of cloud.api");
        assert_eq!(v.nodes[1].kind, "container");
    }
}
