use gpui::{Hsla, Rgba};
use yaat_ui::theme::{Corners, Shadow, Style, Texture, color::{format_color, parse_color}};

use super::*;

fn close(a: Hsla, b: Hsla) -> bool {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a].iter().all(|d| d.abs() < 1. / 255.)
}

#[test]
fn shadows_and_new_style_keys_parse() {
    let text = r#"{ "style": {
            "panel_shadow": "soft", "raised_shadow": { "x": 4, "y": -2 }, "panel_border": 2, "border_width": 3,
            "font_display": "Space Grotesk", "font_label": "Chakra Petch", "label_caps": true
        } }"#;
    let (theme, problems) = from_text("bold", text, true);
    assert!(problems.is_empty(), "{problems:?}");
    let s = theme.style;
    assert_eq!((s.panel_shadow, s.raised_shadow), (Shadow::Soft, Shadow::Hard { x: 4., y: -2. }));
    assert_eq!((s.panel_border, s.border_width), (2., 3.));
    assert_eq!((s.font_display, s.font_label, s.label_caps), ("Space Grotesk", "Chakra Petch", true));
    for bad in [r#""hard""#, "true", r#"{ "x": 1 }"#, r#"{ "x": 1, "y": 2, "blur": 3 }"#, r#"{ "x": "1", "y": 2 }"#] {
        let (theme, problems) = from_text("bad", &format!(r#"{{ "style": {{ "panel_shadow": {bad} }} }}"#), true);
        assert!(problems.len() == 1 && problems[0].contains("style.panel_shadow"), "{bad}: {problems:?}");
        assert_eq!(theme.style.panel_shadow, Style::solid().panel_shadow);
    }
}

#[test]
fn letter_spacing_reads_either_sign_within_an_em() {
    let (theme, problems) = from_text("tracked", r#"{ "style": { "label_tracking": 0.08, "display_tracking": -0.01 } }"#, true);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!((theme.style.label_tracking, theme.style.display_tracking), (0.08, -0.01));
    let (theme, problems) = from_text("wide", r#"{ "style": { "label_tracking": 2, "display_tracking": "wide" } }"#, true);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert_eq!(theme.style.label_tracking, 0.);
}

#[test]
fn corners_are_round_or_bevelled() {
    let (theme, problems) = from_text("cut", r#"{ "style": { "corners": "bevel" } }"#, true);
    assert!(problems.is_empty() && theme.style.corners == Corners::Bevel, "{problems:?}");
    let (theme, problems) = from_text("odd", r#"{ "style": { "corners": "scooped" } }"#, true);
    assert!(problems.len() == 1 && problems[0].contains("style.corners") && theme.style.corners == Corners::Round);
    assert_eq!(shipped("punk-runner", true).unwrap().0.style.corners, Corners::Bevel);
}

#[test]
fn depth_still_reads_as_both_shadows_and_is_deprecated() {
    for (depth, shadow) in [(true, Shadow::Soft), (false, Shadow::None)] {
        let (theme, problems) = from_text("old", &format!(r#"{{ "extends": "glass", "style": {{ "depth": {depth} }} }}"#), true);
        assert_eq!((theme.style.panel_shadow, theme.style.raised_shadow), (shadow, shadow));
        assert!(problems.len() == 1 && problems[0].contains("style.depth: deprecated"), "{problems:?}");
    }
    // The keys it stood for win, whatever the order.
    let (theme, _) = from_text("old", r#"{ "style": { "raised_shadow": { "x": 2, "y": 2 }, "depth": true } }"#, true);
    assert_eq!((theme.style.panel_shadow, theme.style.raised_shadow), (Shadow::Soft, Shadow::Hard { x: 2., y: 2. }));
    let (_, problems) = from_text("old", r#"{ "style": { "depth": 1 } }"#, true);
    assert!(problems.len() == 1 && problems[0].contains("style.depth"), "{problems:?}");
}

#[test]
fn status_colours_follow_the_ansi_colours_unless_named() {
    let text = r##"{ "dark": { "ansi": ["#000000", "#ff0000", "#00ff00", "#ffff00", "#0000ff"], "success": "#11aa11" } }"##;
    let (dark, problems) = from_text("ports", text, true);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(close(dark.error, parse_color("#ff0000").unwrap()));
    assert!(close(dark.info, parse_color("#0000ff").unwrap()));
    assert!(close(dark.success, parse_color("#11aa11").unwrap()), "a named status colour wins");
    assert!(close(dark.warning, Theme::solid(true).warning), "warning is not an ANSI colour");
    // A short ansi list leaves the colours it lacks.
    let (short, _) = from_text("short", r##"{ "dark": { "ansi": ["#000000", "#ff0000"] } }"##, true);
    assert!(close(short.error, parse_color("#ff0000").unwrap()) && close(short.info, Theme::solid(true).info));
}

#[test]
fn a_file_overrides_only_what_it_names() {
    let text = r##"{
            // A comment, and a trailing comma.
            "extends": "glass",
            "style": { "panel_radius": 6, "panel_shadow": "none", "font_ui": "IBM Plex Sans", },
            "dark": { "accent": "#7aa2f7", "syntax": { "keyword": "#bb9af7" }, "ansi": ["#15161e"] },
            "light": { "accent": "#2e7de9" },
        }"##;
    let (dark, problems) = from_text("night", text, true);
    assert!(problems.is_empty(), "{problems:?}");
    let glass = Theme::glass(true);
    assert_eq!(dark.style.panel_radius, 6.);
    assert_eq!(dark.style.panel_shadow, Shadow::None);
    assert!(dark.style.raised_shadow == Shadow::Soft && dark.style.translucent, "unnamed style keys stay glass's");
    assert_eq!(dark.style.font_ui, "IBM Plex Sans");
    assert_eq!(dark.style.font_code, glass.style.font_code);
    assert!(close(dark.accent, parse_color("#7aa2f7").unwrap()));
    assert!(close(dark.syntax.keyword, parse_color("#bb9af7").unwrap()));
    assert!(close(dark.syntax.string, glass.syntax.string));
    assert!(close(dark.ansi[0], parse_color("#15161e").unwrap()));
    assert!(close(dark.ansi[1], glass.ansi[1]));
    assert!(close(dark.editor, glass.editor));
    assert!(dark.is_dark);
    let (light, _) = from_text("night", text, false);
    assert!(close(light.accent, parse_color("#2e7de9").unwrap()) && !light.is_dark);
    assert_eq!(light.style.panel_radius, 6., "style is shared");
    // No extends: solid.
    let (plain, _) = from_text("plain", "{}", true);
    assert_eq!(plain.style, Style::solid());
}

#[test]
fn bad_values_fall_back_and_say_why() {
    let text = r##"{
            "extends": "neon",
            "style": { "row_h": "tall", "glow": 1 },
            "dark": { "accent": "#nope", "syntax": 3, "ansi": [1] },
            "light": { "text": "#zzz" },
            "colours": {}
        }"##;
    let (theme, problems) = from_text("broken", text, true);
    let all = problems.join("\n");
    for part in ["extends", "style.row_h", "style.glow", "dark.accent", "dark.syntax", "dark.ansi[0]", "light.text", "colours"] {
        assert!(all.contains(part), "{part} in {all}");
    }
    assert!(all.lines().all(|l| l.starts_with("theme \"broken\": ")), "{all}");
    let solid = Theme::solid(true);
    assert_eq!(theme.style, solid.style);
    assert!(close(theme.accent, solid.accent));
    // Not JSON at all.
    let (theme, problems) = from_text("broken", "{ \"dark\": ", true);
    assert_eq!(problems.len(), 1);
    assert_eq!(theme.style, solid.style);
}

#[test]
fn the_template_uncommented_is_its_base() {
    let text = template("mine", "glass");
    assert!(from_text("mine", &text, true).1.is_empty());
    // Every value line uncommented, the file reads back as glass.
    let open: String = text
        .lines()
        .map(|l| match l.trim_start().strip_prefix("// ") {
            Some(rest) if !l.starts_with("//") => format!("{rest}\n"),
            _ => format!("{l}\n"),
        })
        .collect();
    for dark in [true, false] {
        let (theme, problems) = from_text("mine", &open, dark);
        assert!(problems.is_empty(), "{problems:?}\n{open}");
        let glass = Theme::glass(dark);
        assert_eq!(theme.style, glass.style);
        assert!(close(theme.backdrop, glass.backdrop) && close(theme.syntax.parameter, glass.syntax.parameter));
        assert!(close(theme.ansi[15], glass.ansi[15]) && close(theme.origin.agent, glass.origin.agent));
    }
}

/// A theme of a few base colours meets the targets Yaat's own themes do,
/// and what it names beside the palette still wins.
#[test]
fn a_palette_alone_makes_a_whole_theme() {
    let text = r##"{
            "dark": { "palette": { "background": "#1d1f21", "foreground": "#c5c8c6", "accent": "#81a2be" } },
            "light": { "palette": { "background": "#fdf6e3", "foreground": "#586e75", "accent": "#d33682", "second": "#2aa198" }, "warning": "#7a5a00" },
        }"##;
    for dark in [true, false] {
        let (theme, problems) = from_text("short", text, dark);
        assert!(problems.is_empty(), "{problems:?}");
        let failures = contrast_failures(&theme, &STRICT);
        assert!(failures.is_empty(), "{dark}: {failures:?}");
    }
    let (light, _) = from_text("short", text, false);
    assert!(close(light.warning, parse_color("#7a5a00").unwrap()), "a named value overrides the palette");
    assert!(close(light.backdrop, parse_color("#fdf6e3").unwrap()));
    let (_, problems) = from_text("half", r##"{ "dark": { "palette": { "background": "#000", "accent": "#f00", "hue": 3 } } }"##, true);
    assert!(problems.iter().any(|p| p.contains("needs \"foreground\"")), "{problems:?}");
    // The template shows it, commented out.
    assert!(template("mine", "nord").contains("// \"palette\": { \"background\": "));
}

#[test]
fn names_that_are_not_files_are_refused() {
    assert!(path("../evil").is_none() && path(".hidden").is_none() && path("").is_none());
}

#[test]
fn shipped_themes_are_listed_in_order() {
    let labels: Vec<&str> = EMBEDDED.iter().map(|e| e.label).collect();
    let mut sorted = labels.clone();
    sorted.sort_by_key(|l| l.to_lowercase());
    assert_eq!(labels, sorted, "EMBEDDED is alphabetical by label");
    let names: Vec<&str> = BUILT_IN.iter().copied().chain(EMBEDDED.iter().map(|e| e.name)).collect();
    assert_eq!(names, SHIPPED, "SHIPPED is BUILT_IN then EMBEDDED");
    let user = vec!["zebra".to_string(), "nord".to_string(), "alpha".to_string(), "glass".to_string()];
    let listed = ordered(user);
    assert_eq!(&listed[..SHIPPED.len()], SHIPPED.map(String::from));
    assert_eq!(&listed[SHIPPED.len()..], ["alpha", "zebra"], "a user nord.json overrides Nord in its place");
    assert_eq!((label("rose-pine").as_str(), label("solid").as_str(), label("mine").as_str()), ("Rosé Pine", "Solid", "mine"));
}

#[test]
fn every_embedded_theme_parses_cleanly() {
    for e in EMBEDDED {
        for dark in [true, false] {
            let loaded = load_with(e.name, dark, |_| None);
            assert!(loaded.problems.is_empty(), "{} ({}): {:?}", e.name, if dark { "dark" } else { "light" }, loaded.problems);
        }
    }
}

/// WCAG relative luminance of an opaque colour.
fn luminance(c: Hsla) -> f32 {
    let c = c.to_rgb();
    let lin = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// `top` painted over opaque `under`.
fn over(top: Hsla, under: Hsla) -> Hsla {
    let (t, u) = (top.to_rgb(), under.to_rgb());
    let m = |a: f32, b: f32| a * t.a + b * (1. - t.a);
    Hsla::from(Rgba { r: m(t.r, u.r), g: m(t.g, u.g), b: m(t.b, u.b), a: 1. })
}

fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Minimum contrasts: text on editor, muted on glass, faint on editor,
/// syntax on editor, comment on editor, status colours on editor and glass.
struct Targets {
    text: f32,
    muted: f32,
    faint: f32,
    syntax: f32,
    comment: f32,
    status: f32,
}

/// Yaat's own designs (Solid, Glass, the presets).
const STRICT: Targets = Targets { text: 7., muted: 4.5, faint: 3., syntax: 3., comment: 2., status: 3. };

/// Ports of official themes keep their authors' colours, even under
/// Yaat's targets; this floor only catches a broken file.
const PORT_FLOOR: Targets = Targets { text: 4., muted: 2.5, faint: 1.8, syntax: 1.8, comment: 1.3, status: 1.8 };

/// The embedded themes that are ports of official themes.
const PORTS: &[&str] = &["catppuccin", "dracula", "github", "gruvbox", "nord", "one", "rose-pine", "solarized", "tokyo-night"];

/// The pairs of `theme` under their minimum contrast, as lines. Surfaces
/// sit on the backdrop, the backdrop on black (dark) or white (light): the
/// wallpaper a translucent theme shows is unknown, so it counts as plain.
fn contrast_failures(theme: &Theme, t: &Targets) -> Vec<String> {
    let ground = over(theme.backdrop, if theme.is_dark { gpui::black() } else { gpui::white() });
    let editor = over(theme.editor, ground);
    let glass = over(theme.glass, ground);
    let s = &theme.syntax;
    let mut pairs = vec![
        ("text", theme.text, "editor", editor, t.text),
        ("text_muted", theme.text_muted, "glass", glass, t.muted),
        ("text_faint", theme.text_faint, "editor", editor, t.faint),
        ("syntax.comment", s.comment, "editor", editor, t.comment),
    ];
    let syntax = [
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
    ];
    pairs.extend(syntax.map(|(k, c)| (k, c, "editor", editor, t.syntax)));
    let status = [("warning", theme.warning), ("error", theme.error), ("success", theme.success), ("info", theme.info)];
    for (bg_name, bg) in [("editor", editor), ("glass", glass)] {
        pairs.extend(status.map(|(k, c)| (k, c, bg_name, bg, t.status)));
    }
    pairs
        .into_iter()
        .filter_map(|(fg_name, fg, bg_name, bg, min)| {
            let fg_c = over(fg, bg);
            let ratio = contrast(fg_c, bg);
            (ratio < min).then(|| {
                format!(
                    "{fg_name} {} on {bg_name} {}: {ratio:.2}:1, needs {min}:1",
                    format_color(fg),
                    format_color(bg)
                )
            })
        })
        .collect()
}

#[test]
fn embedded_themes_have_enough_contrast() {
    let mut failures = Vec::new();
    for e in EMBEDDED {
        let (_, modes) = shipped(e.name, true).unwrap();
        let targets = if PORTS.contains(&e.name) { &PORT_FLOOR } else { &STRICT };
        for dark in [true, false].into_iter().filter(|d| modes.offers(*d)) {
            let theme = shipped(e.name, dark).unwrap().0;
            let variant = if dark { "dark" } else { "light" };
            failures.extend(contrast_failures(&theme, targets).into_iter().map(|f| format!("{}.{variant}: {f}", e.name)));
        }
    }
    assert!(failures.is_empty(), "{} pairs below their contrast:\n{}", failures.len(), failures.join("\n"));
}

/// A texture's lines stay a whisper on the backdrop they lie on: they mark
/// the gutters and never compete with anything drawn over them.
#[test]
fn textures_are_faint_and_read_from_files() {
    for e in EMBEDDED {
        for dark in [true, false] {
            let theme = shipped(e.name, dark).unwrap().0;
            if theme.style.texture == Texture::None {
                continue;
            }
            let ground = over(theme.backdrop, if theme.is_dark { gpui::black() } else { gpui::white() });
            let ratio = contrast(over(theme.texture, ground), ground);
            assert!(ratio < 1.15, "{}: texture {} on the backdrop at {ratio:.2}:1", e.name, format_color(theme.texture));
        }
    }
    assert_eq!(shipped("amber", true).unwrap().0.style.texture, Texture::Scanlines);
    assert_eq!(shipped("punk-runner", false).unwrap().0.style.texture, Texture::Grid);
    assert_eq!(shipped("retro-arcade", true).unwrap().0.style.texture, Texture::Confetti);
    let (theme, problems) = from_text(
        "dots",
        r##"{ "style": { "texture": "confetti" }, "dark": { "texture": "#ffffff08", "confetti": ["#ff000040", "#00ff0040"] } }"##,
        true,
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert!(close(theme.confetti[1], parse_color("#00ff0040").unwrap()) && theme.confetti[2].a == 0.);
    let (_, problems) = from_text("bad", r#"{ "style": { "texture": "plaid" }, "dark": { "confetti": "red" } }"#, true);
    assert_eq!(problems.len(), 2, "{problems:?}");
}

#[test]
fn the_contrast_check_catches_a_faint_pair() {
    let (theme, _) = from_text("dim", r##"{ "dark": { "text": "#202124", "syntax": { "comment": "#1a1b1e" } } }"##, true);
    let failures = contrast_failures(&theme, &PORT_FLOOR).join("\n");
    assert!(failures.contains("text #202124 on editor") && failures.contains("syntax.comment"), "{failures}");
    assert!(contrast_failures(&Theme::solid(true), &STRICT).is_empty() && contrast_failures(&Theme::solid(false), &STRICT).is_empty());
}

#[test]
fn a_user_file_overrides_a_shipped_theme() {
    let user = r##"{ "extends": "nord", "dark": { "accent": "#123456" } }"##;
    let read = |name: &str| (name == "nord").then(|| Ok(user.to_string()));
    let loaded = load_with("nord", true, read);
    assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    assert!(close(loaded.theme.accent, parse_color("#123456").unwrap()));
    assert_eq!(loaded.text.as_deref(), Some(user));
    // Without the file: the shipped one, its text telling a reload apart.
    let missing = |_: &str| Some(Err((io::Error::from(io::ErrorKind::NotFound), PathBuf::from("nord.json"))));
    let shipped_nord = load_with("nord", true, missing);
    assert!(shipped_nord.problems.is_empty(), "{:?}", shipped_nord.problems);
    assert_eq!(shipped_nord.text.as_deref(), Some(embedded("nord").unwrap().text));
    // Solid and glass are not files.
    let solid = load_with("solid", true, |_| Some(Ok("{ \"extends\": \"glass\" }".into())));
    assert_eq!(solid.theme.style, Style::solid());
    let unknown = load_with("nope", true, missing);
    assert_eq!(unknown.problems.len(), 1);
}

#[test]
fn a_single_variant_theme_shows_it_in_either_mode() {
    let text = r##"{ "modes": ["dark"], "dark": { "accent": "#123456" }, "light": { "accent": "#654321" } }"##;
    for asked in [true, false] {
        let (theme, problems) = from_text("night", text, asked);
        assert!(theme.is_dark, "dark only, asked {asked}");
        assert!(close(theme.accent, parse_color("#123456").unwrap()));
        assert!(close(theme.editor, Theme::solid(true).editor));
        assert!(problems.len() == 1 && problems[0].contains("light"), "{problems:?}");
    }
    // A file over it without modes has its base's.
    let (_, modes, _) = build("over", r#"{ "extends": "glass", "modes": ["light"] }"#, true, &mut Vec::new());
    assert_eq!(modes, Modes::Light);
    let (light, problems) = from_text("day", r#"{ "modes": ["light"] }"#, true);
    assert!(!light.is_dark && problems.is_empty());
    for bad in [r#"[]"#, r#"["dim"]"#, r#""dark""#] {
        let (_, problems) = from_text("bad", &format!("{{ \"modes\": {bad} }}"), true);
        assert!(problems.len() == 1 && problems[0].contains("modes"), "{bad}: {problems:?}");
    }
}

#[test]
fn extends_names_shipped_themes_and_refuses_loops() {
    let (theme, problems) = from_text("mine", r#"{ "extends": "dracula" }"#, false);
    assert!(problems.is_empty(), "{problems:?}");
    assert!(close(theme.editor, shipped("dracula", false).unwrap().0.editor));
    // A shipped theme naming itself, or one that leads back to it.
    let (_, _, problems) = build("nord", r#"{ "extends": "dracula" }"#, true, &mut vec!["nord", "dracula"]);
    assert!(problems.iter().any(|p| p.contains("leads back")), "{problems:?}");
    let (_, problems) = from_text("mine", r#"{ "extends": "mine" }"#, true);
    assert!(problems.iter().any(|p| p.contains("extends")), "{problems:?}");
    assert_eq!(base_of(r#"{ "extends": "nord" }"#).as_deref(), Some("nord"));
    assert_eq!(base_of(r#"{ "extends": "mine" }"#), None);
    // The template over a shipped theme reads back cleanly.
    for e in EMBEDDED {
        assert!(from_text("mine", &template("mine", e.name), true).1.is_empty(), "{}", e.name);
    }
}
