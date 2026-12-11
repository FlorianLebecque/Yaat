use gpui::Hsla;

use super::*;
use crate::theme::color::{contrast, format_color, parse_color};

fn c(s: &str) -> Hsla {
    parse_color(s).unwrap()
}

/// Base palettes from easy to hard: a dim foreground, a pale accent on
/// white, a saturated background, a yellow accent, a mid-grey page.
fn palettes() -> Vec<(&'static str, Palette, bool)> {
    let p = |bg: &str, fg: &str, accent: &str, second: Option<&str>| Palette {
        background: c(bg),
        foreground: c(fg),
        accent: c(accent),
        second: second.map(c),
    };
    vec![
        ("graphite", p("#16181c", "#e4e6ea", "#7aa2ff", None), true),
        ("dim text", p("#101010", "#5a5a5a", "#ff6b6b", Some("#4ec9b0")), true),
        ("navy", p("oklch(0.25 0.08 265)", "oklch(0.9 0.03 265)", "oklch(0.75 0.16 60)", None), true),
        ("mid grey dark", p("#555555", "#dddddd", "#88aaff", None), true),
        ("paper", p("#fbfaf7", "#222222", "#2f5fd0", None), false),
        ("pale accent", p("#ffffff", "#333333", "#ffe066", Some("#a0e0ff")), false),
        ("cream", p("oklch(0.95 0.03 90)", "oklch(0.3 0.04 60)", "oklch(0.6 0.2 25)", None), false),
        ("light grey", p("#bbbbbb", "#444444", "#0055aa", None), false),
    ]
}

/// Each derived pair under its target, as lines.
fn failures(t: &Theme) -> Vec<String> {
    let (editor, glass, raised) = (t.editor, t.glass, t.glass_raised);
    let s = &t.syntax;
    let mut pairs: Vec<(&str, Hsla, Hsla, f32)> = vec![
        ("text on editor", t.text, editor, TEXT),
        ("text on glass", t.text, glass, TEXT),
        ("text on raised", t.text, raised, TEXT),
        ("muted on glass", t.text_muted, glass, MUTED),
        ("muted on raised", t.text_muted, raised, MUTED),
        ("faint on editor", t.text_faint, editor, FAINT),
        ("accent on editor", t.accent, editor, FAINT),
        ("comment on editor", s.comment, editor, COMMENT),
    ];
    for (name, color) in [("warning", t.warning), ("error", t.error), ("success", t.success), ("info", t.info)] {
        pairs.push((name, color, editor, STATUS));
        pairs.push((name, color, glass, STATUS));
    }
    for (name, color) in [
        ("keyword", s.keyword),
        ("function", s.function),
        ("type", s.r#type),
        ("string", s.string),
        ("constant", s.constant),
        ("macro", s.r#macro),
        ("attribute", s.attribute),
        ("property", s.property),
        ("punctuation", s.punctuation),
        ("escape", s.escape),
        ("module", s.module),
        ("builtin_variable", s.builtin_variable),
        ("parameter", s.parameter),
    ] {
        pairs.push((name, color, editor, SYNTAX));
    }
    pairs
        .into_iter()
        .filter_map(|(name, fg, bg, min)| {
            let ratio = contrast(fg, bg);
            (ratio < min).then(|| format!("{name}: {} on {} {ratio:.2}:1, needs {min}", format_color(fg), format_color(bg)))
        })
        .collect()
}

#[test]
fn derived_palettes_meet_the_contrast_targets() {
    let mut all = Vec::new();
    for (name, palette, dark) in palettes() {
        let mut theme = Theme::solid(dark);
        apply(&mut theme, &palette, dark);
        all.extend(failures(&theme).into_iter().map(|f| format!("{name}: {f}")));
    }
    assert!(all.is_empty(), "{}", all.join("\n"));
}

#[test]
fn a_palette_keeps_its_base_colours_where_they_already_read() {
    let (_, palette, dark) = palettes().remove(0);
    let mut theme = Theme::solid(dark);
    apply(&mut theme, &palette, dark);
    let close = |a: Hsla, b: Hsla| format_color(a) == format_color(b);
    assert!(close(theme.backdrop, palette.background));
    assert!(close(theme.text, palette.foreground), "{}", format_color(theme.text));
    assert!(close(theme.accent, palette.accent));
    assert!(close(theme.origin.user, theme.accent));
    // Surfaces are steps of the background, in its hue.
    let [bl, ..] = to_oklch(palette.background);
    assert!(to_oklch(theme.glass)[0] > bl && to_oklch(theme.editor)[0] < bl);
    // The keyword takes the accent's hue.
    let hue = |c: Hsla| to_oklch(c)[2];
    assert!((hue(theme.syntax.keyword) - hue(palette.accent)).abs() < 3.);
}

#[test]
fn a_dim_foreground_is_lifted_to_read() {
    let (_, palette, dark) = palettes().remove(1);
    let mut theme = Theme::solid(dark);
    apply(&mut theme, &palette, dark);
    assert!(to_oklch(theme.text)[0] > to_oklch(palette.foreground)[0]);
    assert!(contrast(theme.text, theme.editor) >= TEXT);
}

#[test]
fn oklch_round_trips() {
    for s in ["#7aa2ff", "#16181c", "#ffe066", "#ffffff", "#000000", "#b3261e"] {
        let [l, ch, h, a] = to_oklch(c(s));
        assert_eq!(format_color(oklch(l, ch, h, a)), s, "{s}");
    }
}
