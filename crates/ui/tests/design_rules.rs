//! Sizes come from `scroll_ui::theme::metrics` and `fonts`, not numbers typed
//! where they're used: a hand-typed `px(32.)` is how two buttons that should
//! line up end up 2 px apart. Hairlines (`px(0.)`, `px(1.)`) are exempt.
//!
//! The files below predate the rule; their count may only go down. Adding a
//! hard-coded size fails this test: add a token (or use a component) instead.
//! Removing one fails it too, until its count here is lowered.

use std::{collections::BTreeMap, fs, path::Path};

const BASELINE: &[(&str, usize)] = &[
    ("app/src/agent_graph.rs", 12),
    ("app/src/agent_view.rs", 80),
    ("app/src/c4_view.rs", 27),
    ("app/src/c4_view/scene.rs", 8),
    ("app/src/editor.rs", 21),
    ("app/src/file_tree.rs", 5),
    ("app/src/main.rs", 2),
    ("app/src/markdown.rs", 10),
    ("app/src/mermaid.rs", 7),
    ("app/src/sessions_view.rs", 1),
    ("app/src/settings_view.rs", 33),
    ("app/src/terminal_view.rs", 5),
    ("app/src/workspace.rs", 30),
    ("app/src/workspace/menus.rs", 6),
    ("ui/src/components.rs", 3),
    ("ui/src/menu.rs", 8),
];

/// GPUI's fixed-scale helpers (`.p_2()`, `.gap_1()`, `.rounded_md()`) are
/// hard-coded sizes too.
const SCALED: &[&str] = &[
    "p", "px", "py", "pt", "pb", "pl", "pr", "m", "mx", "my", "mt", "mb", "ml", "mr", "gap", "gap_x", "gap_y", "w", "h",
    "size", "top", "left", "right", "bottom", "rounded", "text",
];

fn hard_coded(src: &str) -> usize {
    let literal_px = src.match_indices("px(").filter(|(i, _)| {
        let before = src[..*i].chars().next_back();
        let arg: String = src[i + 3..].chars().take_while(|c| *c != ')').collect();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
            && arg.starts_with(|c: char| c.is_ascii_digit())
            && !matches!(arg.as_str(), "0" | "0." | "1" | "1.")
    });
    let scaled = src.split('.').skip(1).filter(|s| {
        let call: String = s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        s[call.len()..].starts_with('(')
            && call.rsplit_once('_').is_some_and(|(name, step)| {
                SCALED.contains(&name)
                    && (step.starts_with(|c: char| c.is_ascii_digit()) || matches!(step, "xs" | "sm" | "md" | "lg" | "xl"))
            })
    });
    literal_px.count() + scaled.count()
}

fn walk(dir: &Path, crates: &Path, out: &mut BTreeMap<String, usize>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, crates, out);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("theme.rs") {
            let n = hard_coded(&fs::read_to_string(&path).unwrap());
            if n > 0 {
                out.insert(path.strip_prefix(crates).unwrap().to_string_lossy().into_owned(), n);
            }
        }
    }
}

#[test]
fn sizes_come_from_tokens() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut found = BTreeMap::new();
    for krate in fs::read_dir(crates).unwrap().flatten() {
        let src = krate.path().join("src");
        if src.is_dir() {
            walk(&src, crates, &mut found);
        }
    }
    let baseline: BTreeMap<_, _> = BASELINE.iter().map(|(f, n)| (f.to_string(), *n)).collect();
    let mut problems = Vec::new();
    for file in found.keys().chain(baseline.keys()).collect::<std::collections::BTreeSet<_>>() {
        let (now, allowed) = (found.get(file).copied().unwrap_or(0), baseline.get(file).copied().unwrap_or(0));
        if now > allowed {
            problems.push(format!("{file}: {now} hard-coded sizes, {allowed} allowed; use metrics/fonts tokens or a component"));
        } else if now < allowed {
            problems.push(format!("{file}: down to {now} hard-coded sizes, lower its baseline from {allowed}"));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[test]
fn counts_hard_coded_sizes() {
    assert_eq!(hard_coded("d.size(px(32.)).gap_2().rounded_md()"), 3);
    assert_eq!(hard_coded("d.h(px(1.)).w(px(metrics::GAP)).rounded_full().text_color(c)"), 0);
}
