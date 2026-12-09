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
