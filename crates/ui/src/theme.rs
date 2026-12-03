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
