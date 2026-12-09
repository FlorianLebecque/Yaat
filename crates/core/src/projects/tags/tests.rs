use super::*;

#[test]
fn parses_comma_separated_tags_once_each() {
    assert_eq!(parse(" Work, #personal ,work,, Side project "), ["Work", "personal", "Side project"]);
    assert!(parse(" , #").is_empty());
    assert_eq!(join(&parse("a, b")), "a, b");
}

#[test]
fn set_forgets_untagged_projects_and_all_lists_each_tag_once() {
    let mut tags = Tags::default();
    tags.set(Path::new("/r/yaat"), vec!["Work".into(), "rust".into()]);
    tags.set(Path::new("/r/site"), vec!["work".into(), "Personal".into()]);
    assert_eq!(tags.of(Path::new("/r/yaat")), ["Work", "rust"]);
    assert_eq!(tags.all(), ["Personal", "rust", "work"]);
    tags.set(Path::new("/r/site"), Vec::new());
    assert!(tags.of(Path::new("/r/site")).is_empty());
    assert_eq!(tags.all(), ["rust", "Work"]);
}

#[test]
fn saves_and_loads() {
    let dir = std::env::temp_dir().join(format!("yaat-tags-{}", std::process::id()));
    let file = dir.join("state/project-tags.json");
    let mut tags = Tags::default();
    tags.set(Path::new("/r/yaat"), vec!["Work".into()]);
    tags.save(&file).unwrap();
    assert_eq!(Tags::load(&file), tags);
    assert_eq!(Tags::load(&dir.join("missing")), Tags::default());
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn splits_tags_from_the_filter_text() {
    assert_eq!(split_query("#work yaat #Rust"), (vec!["work".into(), "Rust".into()], "yaat".into()));
    assert_eq!(split_query("# ya at"), (vec![], "ya at".into()));
}

#[test]
fn a_project_needs_every_wanted_tag_by_its_start() {
    let tags = vec!["Work".to_string(), "rust".to_string()];
    assert!(has_all(&tags, &["wo".into(), "RUST".into()]));
    assert!(!has_all(&tags, &["work".into(), "personal".into()]));
    assert!(has_all(&tags, &[]));
}

#[test]
fn toggling_a_tag_adds_it_before_the_text_or_takes_it_out() {
    assert_eq!(toggle_in_query("yaat", "work"), "#work yaat");
    assert_eq!(toggle_in_query("#rust yaat", "work"), "#rust #work yaat");
    assert_eq!(toggle_in_query("#Work yaat", "work"), "yaat");
}
