//! Colors and metrics. Surfaces are translucent on purpose: the window is
//! transparent and the compositor blurs what is behind it.

use gpui::{Hsla, hsla};

#[derive(Clone, Copy)]
pub struct Theme {
    /// Whole-window tint over the blurred desktop.
    pub backdrop: Hsla,
    /// Chrome panels (sidebar, agent panel): more see-through.
    pub panel: Hsla,
    /// Editor surface: nearly opaque, for readability.
    pub editor: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub text_faint: Hsla,
    pub accent: Hsla,
}

impl Theme {
    pub fn dark() -> Self {
        Self {
            backdrop: hsla(230. / 360., 0.20, 0.06, 0.55),
            panel: hsla(230. / 360., 0.18, 0.10, 0.45),
            editor: hsla(230. / 360., 0.18, 0.08, 0.88),
            border: hsla(0., 0., 1., 0.08),
            hover: hsla(0., 0., 1., 0.06),
            selected: hsla(250. / 360., 0.80, 0.70, 0.18),
            text: hsla(230. / 360., 0.20, 0.92, 1.),
            text_muted: hsla(230. / 360., 0.12, 0.65, 1.),
            text_faint: hsla(230. / 360., 0.10, 0.40, 1.),
            accent: hsla(250. / 360., 0.85, 0.72, 1.),
        }
    }
}

pub const MONO_FONT: &str = "JetBrains Mono";
pub const UI_FONT: &str = "Inter";
