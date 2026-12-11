//! Design tokens from the shared Interfaces design (Stele: project/interfaces/design),
//! as Yaat applies them (project/yaat/architecture/design-follows-interfaces).
//! A theme is a design language (`Style`: shape, borders, shadows, type) and the colours
//! painted with it, in a dark and a light variant. Built in: Glass (the
//! Interfaces look) and Solid (opaque, flush, flat).

pub mod color;
pub mod derive;
pub mod file;

use gpui::{Hsla, Rgba, rgb};

pub use crate::texture::Texture;

fn alpha(hex: u32, a: f32) -> Hsla {
    let c: Rgba = rgb(hex);
    Hsla::from(Rgba { a, ..c })
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub is_dark: bool,
    pub style: Style,
    /// Window tint between glass islands, over the compositor blur.
    pub backdrop: Hsla,
    /// Glass panels: sidebar, agent panel, title bar.
    pub glass: Hsla,
    /// Popovers, menus and modals: near-opaque frost. The compositor blurs
    /// only what is behind the window, and GPUI has no backdrop blur, so a
    /// surface over the app's own content would show it sharp through thin glass.
    pub glass_raised: Hsla,
    /// Code surface: near-opaque for legibility.
    pub editor: Hsla,
    /// Card or row inside glass, and its hover.
    pub card: Hsla,
    pub card_hover: Hsla,
    /// 1 px edge on every glass surface, and the dark-mode top highlight.
    pub hairline: Hsla,
    pub highlight: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    /// The one accent: only on what is active.
    pub accent: Hsla,
    /// Accent fill behind active items (16 %, strong 24 %).
    pub accent_fill: Hsla,
    pub accent_fill_strong: Hsla,
    /// Status colours, each readable as text on the editor and the panels:
    /// warnings (a nearly full context, a failed tool), errors (problems,
    /// deletions, a failed sync), successes (additions, an open issue) and
    /// information (changed lines, info problems).
    pub warning: Hsla,
    pub error: Hsla,
    pub success: Hsla,
    pub info: Hsla,
    /// Neutral shadow; never tinted.
    pub shadow: Hsla,
    /// The texture's lines (scanlines, grid, the confetti's stripes), and
    /// the confetti's four hues: faint, it lies only in the gutters.
    pub texture: Hsla,
    pub confetti: [Hsla; 4],
    pub syntax: Syntax,
    /// The terminal's 16 ANSI colours, from the syntax hues.
    pub ansi: [Hsla; 16],
    pub origin: Origins,
}

/// The built-in styles' typefaces.
const FONT_UI: &str = "Inter";
const FONT_CODE: &str = "JetBrains Mono";

/// How a surface is lifted off what is under it, in `Theme::shadow`'s colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shadow {
    None,
    /// A blurred drop shadow.
    Soft,
    /// A solid copy of the surface offset by (x, y), no blur (neo-brutalism, Memphis).
    Hard { x: f32, y: f32 },
}

impl Shadow {
    /// Part way from `self` to `to`: hard offsets slide, anything else flips halfway.
    pub fn mix(self, to: Self, t: f32) -> Self {
        match (self, to) {
            (Shadow::Hard { x, y }, Shadow::Hard { x: x2, y: y2 }) => Shadow::Hard { x: x + (x2 - x) * t, y: y + (y2 - y) * t },
            _ if t < 0.5 => self,
            _ => to,
        }
    }
}

/// How a surface's corners are drawn at its radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corners {
    /// Rounded.
    Round,
    /// Cut straight across, a chamfer as long as the radius (CSS
    /// `corner-shape: bevel`).
    Bevel,
}

/// The design language: how surfaces are shaped, separated and raised,
/// apart from their colours. Views read sizes from here, not from consts, so
/// a theme can change them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// The window shows the desktop through the compositor blur, or is opaque.
    pub translucent: bool,
    /// Between panels, and between panels and the window edge. Zero lays the
    /// panels flush, split by hairlines (`flush`).
    pub panel_gap: f32,
    pub panel_radius: f32,
    /// Menus, popovers and modals.
    pub raised_radius: f32,
    /// A row's inset from its panel's edge; concentric styles keep
    /// `row_radius = panel_radius - row_inset`.
    pub row_inset: f32,
    pub row_radius: f32,
    /// Small elements: badges, chips, tags, inline code.
    pub small_radius: f32,
    /// List rows and the headers above them.
    pub row_h: f32,
    /// Outline width of each panel; with `panel_gap` 0, panels share one
    /// divider this wide (0: none).
    pub panel_border: f32,
    /// Outline of raised surfaces, fields and buttons.
    pub border_width: f32,
    pub panel_shadow: Shadow,
    /// Menus, popovers and modals.
    pub raised_shadow: Shadow,
    /// Panels, raised surfaces, cards, fields and the active tab: rounded or
    /// bevelled at their radius.
    pub corners: Corners,
    /// The pattern behind the panels, in the gutters between them.
    pub texture: Texture,
    pub font_ui: &'static str,
    pub font_code: &'static str,
    /// Panel titles and headings.
    pub font_display: &'static str,
    /// Tab titles, section labels, buttons.
    pub font_label: &'static str,
    /// Labels set in capitals.
    pub label_caps: bool,
    /// Letter spacing of labels and of display text (titles, headings), in
    /// em: CSS `letter-spacing`, negative to tighten.
    pub label_tracking: f32,
    pub display_tracking: f32,
}

impl Style {
    /// Frosted islands with concentric corners (Interfaces design).
    pub fn glass() -> Self {
        Self {
            translucent: true,
            panel_gap: 6.,
            panel_radius: 14.,
            raised_radius: 14.,
            row_inset: 4.,
            row_radius: 10.,
            small_radius: 4.,
            row_h: 26.,
            panel_border: 1.,
            border_width: 1.,
            panel_shadow: Shadow::Soft,
            raised_shadow: Shadow::Soft,
            corners: Corners::Round,
            texture: Texture::None,
            font_ui: FONT_UI,
            font_code: FONT_CODE,
            font_display: FONT_UI,
            font_label: FONT_UI,
            label_caps: false,
            label_tracking: 0.,
            display_tracking: 0.,
        }
    }

    /// Opaque panels laid flush, split by hairlines; small corners, no shadows.
    pub fn solid() -> Self {
        Self {
            translucent: false,
            panel_gap: 0.,
            panel_radius: 0.,
            raised_radius: 8.,
            row_inset: 4.,
            row_radius: 4.,
            small_radius: 3.,
            row_h: 24.,
            panel_border: 1.,
            border_width: 1.,
            panel_shadow: Shadow::None,
            raised_shadow: Shadow::None,
            corners: Corners::Round,
            texture: Texture::None,
            font_ui: FONT_UI,
            font_code: FONT_CODE,
            font_display: FONT_UI,
            font_label: FONT_UI,
            label_caps: false,
            label_tracking: 0.,
            display_tracking: 0.,
        }
    }

    /// Panels touch, so a hairline splits them instead of a gap.
    pub fn flush(&self) -> bool {
        self.panel_gap < 0.5
    }

    /// The dark-mode top highlight, on soft-shadowed glass only.
    pub fn highlight(&self) -> bool {
        self.panel_shadow == Shadow::Soft
    }

    /// A label's text as drawn: in capitals with `label_caps`. Anything that
    /// measures a label measures this.
    pub fn label<'a>(&self, text: &'a str) -> std::borrow::Cow<'a, str> {
        if self.label_caps { text.to_uppercase().into() } else { text.into() }
    }

    /// An icon button inside a row, inset from its edges.
    pub fn icon_button_small(&self) -> f32 {
        self.row_h - self.row_inset
    }

    /// A radius inside a row (a button, a chip, a pill): concentric with the
    /// row, never sharper than `small_radius`.
    pub fn inner_radius(&self) -> f32 {
        (self.row_radius - self.row_inset).max(self.small_radius)
    }

    /// A row inside a raised surface (a menu's, a completion list's):
    /// concentric with the surface.
    pub fn raised_row_radius(&self) -> f32 {
        (self.raised_radius - self.row_inset).max(0.)
    }

    /// A style part way from `self` to `to`: sizes slide, switches flip halfway.
    pub fn mix(&self, to: &Self, t: f32) -> Self {
        let l = |a: f32, b: f32| a + (b - a) * t;
        let pick = if t < 0.5 { self } else { to };
        Self {
            translucent: pick.translucent,
            panel_gap: l(self.panel_gap, to.panel_gap),
            panel_radius: l(self.panel_radius, to.panel_radius),
            raised_radius: l(self.raised_radius, to.raised_radius),
            row_inset: l(self.row_inset, to.row_inset),
            row_radius: l(self.row_radius, to.row_radius),
            small_radius: l(self.small_radius, to.small_radius),
            row_h: l(self.row_h, to.row_h),
            panel_border: l(self.panel_border, to.panel_border),
            border_width: l(self.border_width, to.border_width),
            panel_shadow: self.panel_shadow.mix(to.panel_shadow, t),
            raised_shadow: self.raised_shadow.mix(to.raised_shadow, t),
            corners: pick.corners,
            texture: pick.texture,
            font_ui: pick.font_ui,
            font_code: pick.font_code,
            font_display: pick.font_display,
            font_label: pick.font_label,
            label_caps: pick.label_caps,
            label_tracking: l(self.label_tracking, to.label_tracking),
            display_tracking: l(self.display_tracking, to.display_tracking),
        }
    }
}

/// Who did something: tints the brief flash that marks every change
/// (Stele: project/yaat/architecture/every-action-shows-its-origin).
#[derive(Clone, Copy)]
pub struct Origins {
    /// The user: the accent, as everything the user makes active.
    pub user: Hsla,
    /// Yaat itself (restore, disk changes, cleanup): neutral white.
    pub system: Hsla,
    /// An agent: a warm hue the accent never takes.
    pub agent: Hsla,
}

/// Code colors: soft pastels around the accent's hue so code reads calm on
/// the near-opaque editor surface. Plain identifiers keep `Theme::text`.
#[derive(Clone, Copy)]
pub struct Syntax {
    pub keyword: Hsla,
    pub function: Hsla,
    pub r#type: Hsla,
    pub string: Hsla,
    pub constant: Hsla,
    pub comment: Hsla,
    pub r#macro: Hsla,
    pub attribute: Hsla,
    pub property: Hsla,
    pub punctuation: Hsla,
    pub escape: Hsla,
    pub module: Hsla,
    /// `self`, `this`.
    pub builtin_variable: Hsla,
    pub parameter: Hsla,
}

impl Syntax {
    fn dark() -> Self {
        Self {
            keyword: alpha(0xc3a6ff, 1.),
            function: alpha(0x8fc8ff, 1.),
            r#type: alpha(0x7fd8c4, 1.),
            string: alpha(0xb9d98c, 1.),
            constant: alpha(0xf2b48c, 1.),
            comment: alpha(0x6b717c, 1.),
            r#macro: alpha(0xf29ec4, 1.),
            attribute: alpha(0xe6c07b, 1.),
            property: alpha(0xc8d0e0, 1.),
            punctuation: alpha(0x8a909b, 1.),
            escape: alpha(0xf0c674, 1.),
            module: alpha(0xd0d5de, 1.),
            builtin_variable: alpha(0xf29ec4, 1.),
            parameter: alpha(0xe3d3bd, 1.),
        }
    }

    /// The dark hues, deepened to at least 4.5:1 on the light editor
    /// surface; comments stay quiet (about 3.5:1), as in dark.
    fn light() -> Self {
        Self {
            keyword: alpha(0x7a4fd0, 1.),
            function: alpha(0x2f6db3, 1.),
            r#type: alpha(0x167a6a, 1.),
            string: alpha(0x4f7a1f, 1.),
            constant: alpha(0xb05a1f, 1.),
            comment: alpha(0x80868f, 1.),
            r#macro: alpha(0xb03a78, 1.),
            attribute: alpha(0x8a6a10, 1.),
            property: alpha(0x4a5566, 1.),
            punctuation: alpha(0x6b717c, 1.),
            escape: alpha(0x9a6700, 1.),
            module: alpha(0x3a404a, 1.),
            builtin_variable: alpha(0xb03a78, 1.),
            parameter: alpha(0x7a5a3a, 1.),
        }
    }
}

const GLASS: u32 = 0x1c1d21;
const ACCENT: u32 = 0xb4c5ff;
const GLASS_LIGHT: u32 = 0xfafafb;
/// The same hue as `ACCENT` at Material tone 40 (design/accent).
const ACCENT_LIGHT: u32 = 0x4a5c92;
const SOLID_ACCENT: u32 = 0x7aa2ff;
const SOLID_ACCENT_LIGHT: u32 = 0x2f5fd0;

impl Theme {
    pub fn dark() -> Self {
        Self {
            is_dark: true,
            style: Style::glass(),
            backdrop: alpha(GLASS, 0.30),
            glass: alpha(GLASS, 0.62),
            glass_raised: alpha(GLASS, 0.93),
            editor: alpha(0x16171a, 0.92),
            card: alpha(0xffffff, 0.065),
            card_hover: alpha(0xffffff, 0.11),
            hairline: alpha(0xffffff, 0.10),
            highlight: alpha(0xffffff, 0.06),
            text: alpha(0xeceef1, 1.),
            text_muted: alpha(0xa2a8b2, 1.),
            text_faint: alpha(0x5c626d, 1.),
            accent: alpha(ACCENT, 1.),
            accent_fill: alpha(ACCENT, 0.16),
            accent_fill_strong: alpha(ACCENT, 0.24),
            warning: alpha(0xe0a84a, 1.),
            error: alpha(0xf28b82, 1.),
            success: alpha(0xb9d98c, 1.),
            info: alpha(0x8fc8ff, 1.),
            shadow: alpha(0x000000, 0.35),
            texture: alpha(0xffffff, 0.),
            confetti: [alpha(0xffffff, 0.); 4],
            syntax: Syntax::dark(),
            ansi: [0x2a2c31, 0xf28b82, 0xb9d98c, 0xe6c87a, 0x8fc8ff, 0xc3a6ff, 0x7fd8c4, 0xc8ccd3, 0x5c626d, 0xffa69e, 0xcfe8a8, 0xf2d892, 0xb0d8ff, 0xd8c4ff, 0xa0ead8, 0xeceef1].map(|c| alpha(c, 1.)),
            origin: Origins {
                user: alpha(ACCENT, 1.),
                system: alpha(0xffffff, 0.7),
                agent: alpha(0xf0a37a, 1.),
            },
        }
    }

    /// Light values from design/glass, design/hairline and design/accent.
    /// No top highlight in light mode; editor, shadow and origins are Yaat's.
    pub fn light() -> Self {
        Self {
            is_dark: false,
            style: Style::glass(),
            // Above dark's 0.30: over a dark wallpaper, thinner light glass
            // turns mid-grey and the title bar's dark text loses contrast.
            backdrop: alpha(GLASS_LIGHT, 0.66),
            glass: alpha(GLASS_LIGHT, 0.58),
            glass_raised: alpha(GLASS_LIGHT, 0.94),
            editor: alpha(0xfbfbfc, 0.94),
            card: alpha(0x000000, 0.045),
            card_hover: alpha(0x000000, 0.08),
            hairline: alpha(0x000000, 0.10),
            highlight: alpha(0x000000, 0.),
            // Muted and faint are darker than design/glass's #5b626d and
            // #9aa1ac: over a dark wallpaper the light glass turns grey, and
            // those read washed out. Faint stays at 4.5:1 on the editor.
            text: alpha(0x1c1f24, 1.),
            text_muted: alpha(0x434852, 1.),
            text_faint: alpha(0x6b727d, 1.),
            accent: alpha(ACCENT_LIGHT, 1.),
            accent_fill: alpha(ACCENT_LIGHT, 0.12),
            accent_fill_strong: alpha(ACCENT_LIGHT, 0.18),
            warning: alpha(0x9a6700, 1.),
            error: alpha(0xb3261e, 1.),
            success: alpha(0x4f7a1f, 1.),
            info: alpha(0x2f6db3, 1.),
            shadow: alpha(0x000000, 0.14),
            texture: alpha(0x000000, 0.),
            confetti: [alpha(0x000000, 0.); 4],
            syntax: Syntax::light(),
            // "White" stays readable on the light surface.
            ansi: [0x1c1f24, 0xb3261e, 0x4f7a1f, 0x8a6a10, 0x2f6db3, 0x7a4fd0, 0x167a6a, 0x6b717c, 0x434852, 0xd0453a, 0x5f8f2a, 0x9a6700, 0x3f82cc, 0x8f62e0, 0x1d8f7c, 0x80868f].map(|c| alpha(c, 1.)),
            origin: Origins {
                user: alpha(ACCENT_LIGHT, 1.),
                system: alpha(0x000000, 0.55),
                agent: alpha(0xc0602a, 1.),
            },
        }
    }
}

impl Theme {
    /// Glass in dark or light.
    pub fn glass(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    /// Solid in dark or light: graphite surfaces, the editor a step darker
    /// than the chrome around it, a clear blue accent.
    pub fn solid(dark: bool) -> Self {
        if dark {
            let base = Self::dark();
            Self {
                style: Style::solid(),
                backdrop: alpha(0x0f1012, 1.),
                glass: alpha(0x17181b, 1.),
                glass_raised: alpha(0x1f2024, 1.),
                editor: alpha(0x121315, 1.),
                card: alpha(0xffffff, 0.05),
                card_hover: alpha(0xffffff, 0.085),
                hairline: alpha(0xffffff, 0.085),
                highlight: alpha(0xffffff, 0.),
                text: alpha(0xe4e6ea, 1.),
                text_muted: alpha(0x9ba0a9, 1.),
                text_faint: alpha(0x60656e, 1.),
                accent: alpha(SOLID_ACCENT, 1.),
                accent_fill: alpha(SOLID_ACCENT, 0.14),
                accent_fill_strong: alpha(SOLID_ACCENT, 0.22),
                shadow: alpha(0x000000, 0.45),
                origin: Origins { user: alpha(SOLID_ACCENT, 1.), ..base.origin },
                ..base
            }
        } else {
            let base = Self::light();
            Self {
                style: Style::solid(),
                backdrop: alpha(0xe6e7ea, 1.),
                glass: alpha(0xf3f4f6, 1.),
                glass_raised: alpha(0xffffff, 1.),
                editor: alpha(0xffffff, 1.),
                card: alpha(0x000000, 0.04),
                card_hover: alpha(0x000000, 0.07),
                hairline: alpha(0x000000, 0.11),
                text: alpha(0x1b1e23, 1.),
                text_muted: alpha(0x4a505a, 1.),
                text_faint: alpha(0x6b727d, 1.),
                accent: alpha(SOLID_ACCENT_LIGHT, 1.),
                accent_fill: alpha(SOLID_ACCENT_LIGHT, 0.10),
                accent_fill_strong: alpha(SOLID_ACCENT_LIGHT, 0.16),
                shadow: alpha(0x000000, 0.12),
                origin: Origins { user: alpha(SOLID_ACCENT_LIGHT, 1.), ..base.origin },
                ..base
            }
        }
    }
}

/// `a` to `b` by `t` (0 to 1), channel by channel in RGB: no hue swings
/// through other colours on the way.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    let l = |x: f32, y: f32| x + (y - x) * t;
    Hsla::from(Rgba { r: l(a.r, b.r), g: l(a.g, b.g), b: l(a.b, b.b), a: l(a.a, b.a) })
}

impl Syntax {
    fn mix(&self, to: &Self, t: f32) -> Self {
        Self {
            keyword: mix(self.keyword, to.keyword, t),
            function: mix(self.function, to.function, t),
            r#type: mix(self.r#type, to.r#type, t),
            string: mix(self.string, to.string, t),
            constant: mix(self.constant, to.constant, t),
            comment: mix(self.comment, to.comment, t),
            r#macro: mix(self.r#macro, to.r#macro, t),
            attribute: mix(self.attribute, to.attribute, t),
            property: mix(self.property, to.property, t),
            punctuation: mix(self.punctuation, to.punctuation, t),
            escape: mix(self.escape, to.escape, t),
            module: mix(self.module, to.module, t),
            builtin_variable: mix(self.builtin_variable, to.builtin_variable, t),
            parameter: mix(self.parameter, to.parameter, t),
        }
    }
}

impl Theme {
    /// A theme part way from `self` to `to`, for the switch between them.
    pub fn mix(&self, to: &Self, t: f32) -> Self {
        let m = |a: Hsla, b: Hsla| mix(a, b, t);
        Self {
            is_dark: if t < 0.5 { self.is_dark } else { to.is_dark },
            style: self.style.mix(&to.style, t),
            backdrop: m(self.backdrop, to.backdrop),
            glass: m(self.glass, to.glass),
            glass_raised: m(self.glass_raised, to.glass_raised),
            editor: m(self.editor, to.editor),
            card: m(self.card, to.card),
            card_hover: m(self.card_hover, to.card_hover),
            hairline: m(self.hairline, to.hairline),
            highlight: m(self.highlight, to.highlight),
            text: m(self.text, to.text),
            text_muted: m(self.text_muted, to.text_muted),
            text_faint: m(self.text_faint, to.text_faint),
            accent: m(self.accent, to.accent),
            accent_fill: m(self.accent_fill, to.accent_fill),
            accent_fill_strong: m(self.accent_fill_strong, to.accent_fill_strong),
            warning: m(self.warning, to.warning),
            error: m(self.error, to.error),
            success: m(self.success, to.success),
            info: m(self.info, to.info),
            shadow: m(self.shadow, to.shadow),
            texture: m(self.texture, to.texture),
            confetti: std::array::from_fn(|i| m(self.confetti[i], to.confetti[i])),
            syntax: self.syntax.mix(&to.syntax, t),
            ansi: std::array::from_fn(|i| m(self.ansi[i], to.ansi[i])),
            origin: Origins {
                user: m(self.origin.user, to.origin.user),
                system: m(self.origin.system, to.origin.system),
                agent: m(self.origin.agent, to.origin.agent),
            },
        }
    }
}

/// The theme in use, for views to read as they render.
impl gpui::Global for Theme {}

/// Sizes no theme changes. Those a theme does (panel gap, radii, row height,
/// typefaces) are in `Style`, read through `Theme::style`.
pub mod metrics {
    /// Padding inside a panel.
    pub const GAP: f32 = 10.;
    /// A square icon button: the activity bar's.
    pub const ICON_BUTTON: f32 = 32.;
    /// Icons fill this share of their button.
    pub const ICON_SCALE: f32 = 0.5625;
    /// Inline icons beside text.
    pub const ICON: f32 = 16.;
    /// Status dots.
    pub const DOT: f32 = 6.;
    /// The grab area of a resize handle between flush panels, centred on the hairline.
    pub const HANDLE: f32 = 6.;
}

/// The spacing scale: every padding, margin and gap is one of these (or a
/// sum or difference of them). `metrics::GAP` and the built-in styles'
/// panel gap and row inset are named steps of it.
pub mod space {
    pub const S2: f32 = 2.;
    pub const S4: f32 = 4.;
    pub const S6: f32 = 6.;
    pub const S8: f32 = 8.;
    pub const S10: f32 = 10.;
    pub const S12: f32 = 12.;
    pub const S16: f32 = 16.;
    pub const S24: f32 = 24.;
}

/// Type sizes; the typefaces are the theme's (`Style::font_ui`, `font_code`).
pub mod fonts {
    /// Labels and body.
    pub const BODY: f32 = 14.;
    /// Secondary text.
    pub const SECONDARY: f32 = 13.;
    /// Captions, gauges, badges.
    pub const CAPTION: f32 = 12.;
    /// The smallest text: counters, keycaps.
    pub const MICRO: f32 = 10.;
    /// Panel titles.
    pub const TITLE: f32 = 15.;
    /// Headings in documents and empty states.
    pub const HEADING: f32 = 20.;
    pub const CODE_SIZE: f32 = 14.;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_starts_and_ends_on_the_themes() {
        let (dark, light) = (Theme::dark(), Theme::light());
        let close = |a: Hsla, b: Hsla| {
            let (a, b) = (a.to_rgb(), b.to_rgb());
            [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a].iter().all(|d| d.abs() < 1e-3)
        };
        let start = dark.mix(&light, 0.);
        let end = dark.mix(&light, 1.);
        assert!(close(start.text, dark.text) && close(start.syntax.keyword, dark.syntax.keyword));
        assert!(close(end.text, light.text) && close(end.origin.agent, light.origin.agent));
        assert!(start.is_dark && !end.is_dark);
        // Halfway is between the two, not off through another hue.
        let mid = dark.mix(&light, 0.5).editor.to_rgb();
        assert!(mid.r > dark.editor.to_rgb().r && mid.r < light.editor.to_rgb().r);
        // The style slides and flips with the colours.
        let (glass, solid) = (Theme::glass(true), Theme::solid(true));
        assert_eq!(glass.mix(&solid, 0.).style, Style::glass());
        assert_eq!(glass.mix(&solid, 1.).style.panel_gap, Style::solid().panel_gap);
        let early = glass.mix(&solid, 0.25).style;
        assert!(early.panel_gap > 0. && early.panel_gap < 6. && early.translucent);
        assert!(!glass.mix(&solid, 0.75).style.translucent);
    }

    #[test]
    fn shadows_mix() {
        let (a, b) = (Shadow::Hard { x: 0., y: 2. }, Shadow::Hard { x: 4., y: 6. });
        assert_eq!(a.mix(b, 0.5), Shadow::Hard { x: 2., y: 4. });
        assert_eq!(Shadow::Soft.mix(Shadow::None, 0.4), Shadow::Soft);
        assert_eq!(Shadow::Soft.mix(Shadow::None, 0.6), Shadow::None);
        let (glass, solid) = (Style::glass(), Style::solid());
        assert_eq!(glass.mix(&solid, 0.25).panel_shadow, Shadow::Soft);
        assert_eq!(glass.mix(&solid, 0.75).raised_shadow, Shadow::None);
        assert!(glass.highlight() && !solid.highlight());
    }

    #[test]
    fn labels_take_capitals_when_asked() {
        let caps = Style { label_caps: true, ..Style::solid() };
        assert_eq!(caps.label("Open tabs"), "OPEN TABS");
        assert_eq!(Style::glass().label("Open tabs"), "Open tabs");
    }
}
