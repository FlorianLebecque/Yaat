//! Design tokens from the shared Interfaces design (Stele: project/interfaces/design),
//! as Scroll applies them (project/scroll/architecture/design-follows-interfaces).
//! Dark mode only for now; the accent is fixed until Scroll reads the wallpaper palette.

use gpui::{Hsla, Rgba, rgb};

fn alpha(hex: u32, a: f32) -> Hsla {
    let c: Rgba = rgb(hex);
    Hsla::from(Rgba { a, ..c })
}

#[derive(Clone, Copy)]
pub struct Theme {
    /// Window tint between glass islands, over the compositor blur.
    pub backdrop: Hsla,
    /// Glass panels: sidebar, agent panel, title bar.
    pub glass: Hsla,
    /// Popovers and toasts: glass + 0.10.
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
    /// Neutral shadow; never tinted.
    pub shadow: Hsla,
    pub syntax: Syntax,
    pub origin: Origins,
}

/// Who did something: tints the brief flash that marks every change
/// (Stele: project/scroll/architecture/every-action-shows-its-origin).
#[derive(Clone, Copy)]
pub struct Origins {
    /// The user: the accent, as everything the user makes active.
    pub user: Hsla,
    /// Scroll itself (restore, disk changes, cleanup): neutral white.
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
}

const GLASS: u32 = 0x1c1d21;
const ACCENT: u32 = 0xb4c5ff;

impl Theme {
    pub fn dark() -> Self {
        Self {
            backdrop: alpha(GLASS, 0.30),
            glass: alpha(GLASS, 0.62),
            glass_raised: alpha(GLASS, 0.72),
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
            shadow: alpha(0x000000, 0.35),
            syntax: Syntax::dark(),
            origin: Origins {
                user: alpha(ACCENT, 1.),
                system: alpha(0xffffff, 0.7),
                agent: alpha(0xf0a37a, 1.),
            },
        }
    }
}

/// Spacing grid and concentric radii: outer radius = inner radius + inset.
pub mod metrics {
    pub const GAP: f32 = 10.;
    pub const PANEL_RADIUS: f32 = 14.;
    pub const ROW_INSET: f32 = 4.;
    pub const ROW_RADIUS: f32 = PANEL_RADIUS - ROW_INSET;
}

pub mod fonts {
    pub const UI: &str = "Inter";
    pub const CODE: &str = "JetBrains Mono";
    /// Labels and body.
    pub const BODY: f32 = 14.;
    /// Secondary text.
    pub const SECONDARY: f32 = 13.;
    /// Panel titles.
    pub const TITLE: f32 = 15.;
    pub const CODE_SIZE: f32 = 14.;
}
