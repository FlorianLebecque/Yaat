//! Shared building blocks.

use gpui::{Div, Styled, div, prelude::*, px};

use crate::{Theme, theme::metrics};

/// A glass island: translucent fill, 1 px hairline, dark-mode top highlight,
/// neutral shadow, panel radius. Children go inside with `.child(..)`.
pub fn glass(theme: &Theme) -> Div {
    div()
        .relative()
        .rounded(px(metrics::PANEL_RADIUS))
        .bg(theme.glass)
        .border_1()
        .border_color(theme.hairline)
        .shadow_md()
        .overflow_hidden()
        .child(
            // Top highlight: a brighter 1 px line just inside the edge.
            div()
                .absolute()
                .top_0()
                .left(px(metrics::PANEL_RADIUS))
                .right(px(metrics::PANEL_RADIUS))
                .h(px(1.))
                .bg(theme.highlight),
        )
}
