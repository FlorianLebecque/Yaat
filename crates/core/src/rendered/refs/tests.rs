use super::*;

fn found(text: &str) -> Vec<String> {
    find(text, true)
        .into_iter()
        .map(|(r, t)| {
            assert_eq!(&text[r], t);
            t
        })
        .collect()
}

#[test]
fn finds_paths_and_issues() {
    assert_eq!(
        found("See crates/app/src/x.rs:12, `editor.rs:355:4` and ./a/b.md#L3 (#51)."),
        [
            "crates/app/src/x.rs:12",
            "editor.rs:355:4",
            "./a/b.md#L3",
            "#51"
        ]
    );
    assert_eq!(
        found("Open ~/notes/todo.txt or /etc/hosts.conf"),
        ["~/notes/todo.txt", "/etc/hosts.conf"]
    );
    assert_eq!(found("![shot](docs/shot.png)"), ["docs/shot.png"]);
}

#[test]
fn leaves_other_text_alone() {
    assert!(
        found("call cx.notify() and e.g. v1.2.3, see https://x.y/a/b.rs#1 &#39; a#2")
            .is_empty()
    );
    assert!(find("fixes #51", false).is_empty());
}

#[test]
fn parses_targets() {
    assert_eq!(Target::parse("#51"), Target::Issue(51));
    assert_eq!(
        Target::parse("https://x.y/a"),
        Target::Url("https://x.y/a".into())
    );
    let path = |p: &str, line, column| Target::Path {
        path: p.into(),
        line,
        column,
    };
    assert_eq!(
        Target::parse("a/b.rs:12:3"),
        path("a/b.rs", Some(12), Some(3))
    );
    assert_eq!(Target::parse("a/b.rs:12"), path("a/b.rs", Some(12), None));
    assert_eq!(
        Target::parse("file:///a/b.rs#L7"),
        path("/a/b.rs", Some(7), None)
    );
    assert_eq!(Target::parse("b.md"), path("b.md", None, None));
}

#[test]
fn resolves_by_the_end_of_a_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(
        resolve("src/rendered/refs.rs", root, root, Vec::new),
        Some(root.join("src/rendered/refs.rs"))
    );
    let files = || {
        vec![
            "crates/app/src/editor.rs".into(),
            "x/editor.rs".into(),
            "a/b.rs".into(),
        ]
    };
    assert_eq!(
        resolve("editor.rs", root, root, files),
        Some(root.join("x/editor.rs"))
    );
    assert_eq!(
        resolve("src/editor.rs", root, root, files),
        Some(root.join("crates/app/src/editor.rs"))
    );
    assert_eq!(resolve("nope.rs", root, root, files), None);
}
