//! A whole palette from a few base colours: a theme file's `"palette"`
//! (background, foreground, accent, and optionally a second hue) gives
//! every colour token in OKLCh, each text colour moved in lightness until it
//! meets Yaat's contrast targets on the surfaces it is drawn on. Values the
//! file names beside it still override what is derived.

use gpui::Hsla;

use super::{Origins, Syntax, Theme, color::{contrast, oklch, to_oklch}};

/// The base colours a palette is derived from.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The window behind the panels; panels, raised surfaces and the editor
    /// are steps of it.
    pub background: Hsla,
    /// Text; muted and faint text sit between it and the background.
    pub foreground: Hsla,
    /// The one accent: the active, the user's, and the keywords' hue.
    pub accent: Hsla,
    /// A second hue for types, strings and the like; the accent's opposite
    /// (150° on) if not given.
    pub second: Option<Hsla>,
}

/// The contrasts derived colours meet: text 7:1, muted 4.5:1, faint and
/// syntax 3:1 (syntax aims at 4.5:1), comments 2:1, status 3:1, as Yaat's
/// own themes do.
pub const TEXT: f32 = 7.;
pub const MUTED: f32 = 4.5;
pub const FAINT: f32 = 3.;
pub const SYNTAX: f32 = 4.5;
pub const COMMENT: f32 = 2.5;
pub const STATUS: f32 = 4.5;

/// Status hues: amber, red, green, blue (CSS `oklch` degrees).
const WARNING_HUE: f32 = 80.;
const ERROR_HUE: f32 = 25.;
const SUCCESS_HUE: f32 = 150.;
const INFO_HUE: f32 = 245.;
/// The agent's warm hue, which the accent never takes.
const AGENT_HUE: f32 = 50.;
const MAGENTA_HUE: f32 = 330.;
const CYAN_HUE: f32 = 200.;

/// How far a step of lightness moves when fitting a colour.
const STEP: f32 = 0.005;

/// `l c h` moved away from the backgrounds (lighter on dark, darker on
/// light) until it meets `min` on every one of `on`, or reaches the end of
/// the scale.
fn fit(l: f32, c: f32, h: f32, a: f32, on: &[Hsla], min: f32, dark: bool) -> Hsla {
    let mut l = l;
    loop {
        let color = oklch(l, c, h, a);
        let done = if dark { l >= 1. } else { l <= 0. };
        if done || on.iter().all(|bg| contrast(color, *bg) >= min) {
            return color;
        }
        l = if dark { (l + STEP).min(1.) } else { (l - STEP).max(0.) };
    }
}

/// `palette` onto `theme` as its `dark` or light variant: every colour token
/// but the style's, which stays the theme's.
pub fn apply(theme: &mut Theme, p: &Palette, dark: bool) {
    let [bl, bc, bh, _] = to_oklch(p.background);
    let [fl, fc, fh, _] = to_oklch(p.foreground);
    // A background too near the middle for text to reach its contrast on
    // every surface moves toward its end (darker in dark, lighter in light).
    let (lo, hi) = if dark { (-0.015, 0.05) } else { (-0.015, 0.02) };
    let best_text = oklch(if dark { 1. } else { 0. }, fc, fh, 1.);
    let mut bl = bl;
    while (if dark { bl > 0. } else { bl < 1. })
        && [lo, hi].iter().any(|d| contrast(best_text, oklch(bl + d, bc, bh, 1.)) < TEXT)
    {
        bl += if dark { -STEP } else { STEP };
    }
    let [al, ac, ah, _] = to_oklch(p.accent);
    let second = p.second.map_or((ah + 150.).rem_euclid(360.), |s| to_oklch(s)[2]);
    let surface = |dl: f32| oklch(bl + dl, bc, bh, 1.);
    // Panels a step off the window, raised surfaces another, the editor a
    // step deeper in dark and brighter in light (Solid's arrangement).
    let (glass, raised, editor) =
        if dark { (surface(0.02), surface(0.05), surface(-0.015)) } else { (surface(-0.015), surface(0.02), surface(0.02)) };
    let surfaces = [editor, glass, raised];
    let on_panels = [editor, glass];
    let fg = |a: f32| Hsla { a, ..p.foreground };
    theme.backdrop = oklch(bl, bc, bh, 1.);
    theme.glass = glass;
    theme.glass_raised = raised;
    theme.editor = editor;
    theme.card = fg(if dark { 0.05 } else { 0.045 });
    theme.card_hover = fg(if dark { 0.09 } else { 0.075 });
    theme.hairline = fg(if dark { 0.1 } else { 0.12 });
    theme.highlight = fg(0.);
    let between = |t: f32| bl + (fl - bl) * t;
    theme.text = fit(fl, fc, fh, 1., &surfaces, TEXT, dark);
    theme.text_muted = fit(between(0.7), fc, fh, 1., &surfaces, MUTED, dark);
    theme.text_faint = fit(between(0.45), fc * 0.8, fh, 1., &on_panels, FAINT, dark);
    theme.accent = fit(al, ac, ah, 1., &on_panels, FAINT, dark);
    let accent = theme.accent;
    theme.accent_fill = Hsla { a: if dark { 0.14 } else { 0.12 }, ..accent };
    theme.accent_fill_strong = Hsla { a: if dark { 0.22 } else { 0.18 }, ..accent };
    // Hues at a lightness and chroma that read on the panels.
    let (hue_l, hue_c) = if dark { (0.78, 0.13) } else { (0.52, 0.14) };
    let hue = |h: f32, min: f32| fit(hue_l, hue_c, h.rem_euclid(360.), 1., &on_panels, min, dark);
    theme.warning = hue(WARNING_HUE, STATUS);
    theme.error = hue(ERROR_HUE, STATUS);
    theme.success = hue(SUCCESS_HUE, STATUS);
    theme.info = hue(INFO_HUE, STATUS);
    theme.shadow = oklch(0., 0., 0., if dark { 0.35 } else { 0.12 });
    theme.texture = fg(if dark { 0.03 } else { 0.04 });
    theme.confetti = [ERROR_HUE, INFO_HUE, SUCCESS_HUE, WARNING_HUE].map(|h| oklch(hue_l, hue_c, h, 0.2));
    theme.origin = Origins { user: accent, system: fg(if dark { 0.7 } else { 0.55 }), agent: hue(AGENT_HUE, FAINT) };
    let quiet = |h: f32, c: f32, t: f32| fit(between(t), c, h, 1., &[editor], SYNTAX, dark);
    let code = |h: f32| hue(h, SYNTAX);
    theme.syntax = Syntax {
        keyword: code(ah),
        function: code(ah - 45.),
        r#type: code(second),
        string: code(second - 50.),
        constant: code(ah + 60.),
        comment: fit(between(0.4), bc.max(0.02), bh, 1., &[editor], COMMENT, dark),
        r#macro: code(ah + 30.),
        attribute: code(WARNING_HUE),
        property: quiet(ah - 45., 0.04, 0.85),
        punctuation: quiet(fh, fc, 0.6),
        escape: code(WARNING_HUE + 10.),
        module: quiet(ah, 0.03, 0.9),
        builtin_variable: code(ah + 30.),
        parameter: quiet(AGENT_HUE + 20., 0.05, 0.9),
    };
    // Terminal colours: the status hues, magenta and cyan, each a bright
    // twin; black and white from the surfaces and the text.
    let bright = |c: Hsla| {
        let [l, ch, h, a] = to_oklch(c);
        oklch(if dark { l + 0.07 } else { l + 0.06 }, ch, h, a)
    };
    let (red, green, yellow, blue) = (theme.error, theme.success, theme.warning, theme.info);
    let (magenta, cyan) = (code(MAGENTA_HUE), code(CYAN_HUE));
    let (black, white, grey, bright_white) = if dark {
        (surface(0.08), theme.text_muted, theme.text_faint, theme.text)
    } else {
        (theme.text, theme.text_faint, theme.text_muted, theme.text_faint)
    };
    theme.ansi = [
        black,
        red,
        green,
        yellow,
        blue,
        magenta,
        cyan,
        white,
        grey,
        bright(red),
        bright(green),
        bright(yellow),
        bright(blue),
        bright(magenta),
        bright(cyan),
        bright_white,
    ];
}

#[cfg(test)]
mod tests;
