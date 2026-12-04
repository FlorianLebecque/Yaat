//! Sizes come from `scroll_ui::theme` (`space`, `metrics`, `fonts`, or the
//! theme's `Style`), a shared component, or a named `const`: never a number typed where it's used. A
//! hand-typed `px(32.)` is how two buttons that should line up end up 2 px
//! apart. Zero and 1 px hairlines are exempt.

use std::{fs, path::Path};

/// GPUI's fixed-scale helpers (`.p_2()`, `.gap_1()`, `.rounded_md()`) are
/// hard-coded sizes too; `_0` ones (`.top_0()`) are not.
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
                    && step != "0"
                    && (step.starts_with(|c: char| c.is_ascii_digit()) || matches!(step, "xs" | "sm" | "md" | "lg" | "xl"))
            })
    });
    literal_px.count() + scaled.count()
}

fn walk(dir: &Path, crates: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, crates, out);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("theme.rs") {
            let n = hard_coded(&fs::read_to_string(&path).unwrap());
            if n > 0 {
                out.push(format!("{}: {n} hard-coded sizes", path.strip_prefix(crates).unwrap().display()));
            }
        }
    }
}

#[test]
fn sizes_come_from_tokens() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut problems = Vec::new();
    for krate in fs::read_dir(crates).unwrap().flatten() {
        let src = krate.path().join("src");
        if src.is_dir() {
            walk(&src, crates, &mut problems);
        }
    }
    assert!(problems.is_empty(), "use space/metrics/fonts tokens, a component, or a named const:\n{}", problems.join("\n"));
}

#[test]
fn counts_hard_coded_sizes() {
    assert_eq!(hard_coded("d.size(px(32.)).gap_2().rounded_md()"), 3);
    assert_eq!(hard_coded("d.h(px(1.)).w(px(metrics::GAP)).top_0().rounded_full().text_color(c)"), 0);
}
