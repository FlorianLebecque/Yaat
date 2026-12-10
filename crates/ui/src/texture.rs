//! A faint pattern on the window behind the panels, seen only in the gutters
//! between them (ORMI's `--surface-texture`): scanlines, a HUD grid or
//! Memphis confetti. Never under panel content, so it costs no legibility;
//! painted as a few hundred quads (and one path for the confetti's stripes),
//! with nothing kept between frames.

use gpui::{App, Bounds, Hsla, IntoElement, Pixels, Styled, Window, canvas, point, px, size};

use crate::theme::Theme;

/// The pattern a style lays behind its panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Texture {
    None,
    /// 1 px lines every `SCANLINE_PERIOD` px, across: a CRT (Amber).
    Scanlines,
    /// 1 px lines every `GRID_PERIOD` px, both ways: a HUD (Punk Runner).
    Grid,
    /// Dots and rings in four hues over a faint diagonal stripe (Retro Arcade).
    Confetti,
}

impl Texture {
    pub const NAMES: [(&'static str, Texture); 4] =
        [("none", Self::None), ("scanlines", Self::Scanlines), ("grid", Self::Grid), ("confetti", Self::Confetti)];

    pub fn name(self) -> &'static str {
        Self::NAMES.iter().find(|(_, t)| *t == self).map_or("none", |(n, _)| n)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
    }
}

/// ORMI's `repeating-linear-gradient(0deg, ink 0 1px, transparent 1px 3px)`.
pub const SCANLINE_PERIOD: f32 = 3.;
/// ORMI's 32 px HUD grid.
pub const GRID_PERIOD: f32 = 32.;
/// The confetti's stripe field: 2 px bands every 14 px, at -45°.
pub const STRIPE_PERIOD: f32 = 14.;
pub const STRIPE_WIDTH: f32 = 2.;
/// A line of the texture.
const LINE: f32 = 1.;

/// One piece of confetti: where it sits as a share of the area, its radius,
/// a ring's inner radius (0 for a dot), and which of the four hues.
pub struct Piece {
    pub at: (f32, f32),
    pub radius: f32,
    pub hole: f32,
    pub hue: usize,
}

/// ORMI Retro Arcade's confetti, as its CSS places it; hues coral, blue,
/// mint, lemon (`Theme::confetti`'s order).
pub const CONFETTI: [Piece; 13] = [
    Piece { at: (0.07, 0.22), radius: 7., hole: 0., hue: 0 },
    Piece { at: (0.23, 0.81), radius: 5., hole: 0., hue: 1 },
    Piece { at: (0.41, 0.12), radius: 10., hole: 7.5, hue: 2 },
    Piece { at: (0.58, 0.67), radius: 9., hole: 0., hue: 3 },
    Piece { at: (0.74, 0.29), radius: 4., hole: 0., hue: 0 },
    Piece { at: (0.89, 0.76), radius: 11., hole: 8.5, hue: 1 },
    Piece { at: (0.94, 0.09), radius: 6., hole: 0., hue: 2 },
    Piece { at: (0.15, 0.52), radius: 8., hole: 5.5, hue: 3 },
    Piece { at: (0.34, 0.44), radius: 4., hole: 0., hue: 2 },
    Piece { at: (0.49, 0.93), radius: 6., hole: 0., hue: 0 },
    Piece { at: (0.66, 0.05), radius: 4., hole: 0., hue: 1 },
    Piece { at: (0.82, 0.50), radius: 5., hole: 0., hue: 3 },
    Piece { at: (0.04, 0.90), radius: 9., hole: 6.5, hue: 0 },
];

/// The lines of `texture` over a `w` × `h` area, as (x, y, width, height)
/// rects from its top left; the confetti has none (its stripes are a path).
pub fn lines(texture: Texture, w: f32, h: f32, mut line: impl FnMut(f32, f32, f32, f32)) {
    let mut across = |period: f32| {
        let mut y = 0.;
        while y < h {
            line(0., y, w, LINE);
            y += period;
        }
    };
    match texture {
        Texture::Scanlines => across(SCANLINE_PERIOD),
        Texture::Grid => {
            across(GRID_PERIOD);
            let mut x = 0.;
            while x < w {
                line(x, 0., LINE, h);
                x += GRID_PERIOD;
            }
        }
        Texture::None | Texture::Confetti => {}
    }
}

/// The confetti's stripes over a `w` × `h` area, each the band
/// `c0 ≤ x + y ≤ c1` as a parallelogram from y = 0 to y = h (clipped by the
/// caller): its four corners.
pub fn stripes(w: f32, h: f32, mut band: impl FnMut([(f32, f32); 4])) {
    // Along the -45° gradient a period of 14 is 14·√2 in x + y.
    let (period, width) = (STRIPE_PERIOD * std::f32::consts::SQRT_2, STRIPE_WIDTH * std::f32::consts::SQRT_2);
    let mut c = 0.;
    while c < w + h {
        band([(c, 0.), (c + width, 0.), (c + width - h, h), (c - h, h)]);
        c += period;
    }
}

/// Paints `theme`'s texture over `bounds`, clipped to them.
pub fn paint(theme: &Theme, bounds: Bounds<Pixels>, window: &mut Window) {
    let texture = theme.style.texture;
    if texture == Texture::None {
        return;
    }
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    let o = bounds.origin;
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        let ink = theme.texture;
        lines(texture, w, h, |x, y, lw, lh| {
            window.paint_quad(gpui::fill(Bounds { origin: o + point(px(x), px(y)), size: size(px(lw), px(lh)) }, ink));
        });
        if texture != Texture::Confetti {
            return;
        }
        if ink.a > 0. {
            let mut path = gpui::PathBuilder::fill();
            stripes(w, h, |corners| {
                let points = corners.map(|(x, y)| o + point(px(x), px(y)));
                path.add_polygon(&points, true);
            });
            if let Ok(path) = path.build() {
                window.paint_path(path, ink);
            }
        }
        for p in &CONFETTI {
            let color: Hsla = theme.confetti[p.hue];
            let centre = o + point(px(p.at.0 * w), px(p.at.1 * h));
            let r = px(p.radius);
            let quad = Bounds { origin: centre - point(r, r), size: size(r * 2., r * 2.) };
            let quad = if p.hole > 0. {
                gpui::outline(quad, color, gpui::BorderStyle::Solid).border_widths(px(p.radius - p.hole))
            } else {
                gpui::fill(quad, color)
            };
            window.paint_quad(quad.corner_radii(r));
        }
    });
}

/// The texture as an element: put it first in the area the panels sit in,
/// so it paints under them.
pub fn backdrop(theme: &Theme) -> impl IntoElement {
    let theme = *theme;
    canvas(|_, _, _| (), move |bounds, _, window: &mut Window, _: &mut App| paint(&theme, bounds, window))
        .absolute()
        .top_0()
        .left_0()
        .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_fall_on_their_period_and_stay_few() {
        let mut ys = Vec::new();
        lines(Texture::Scanlines, 100., 10., |_, y, w, h| {
            assert!(w == 100. && h == LINE);
            ys.push(y);
        });
        assert_eq!(ys, [0., 3., 6., 9.]);
        let mut n = 0;
        lines(Texture::Grid, 3840., 2160., |_, _, _, _| n += 1);
        assert_eq!(n, 3840 / 32 + 2160 / 32 + 1);
        lines(Texture::Confetti, 100., 100., |_, _, _, _| panic!("confetti has no lines"));
        lines(Texture::None, 100., 100., |_, _, _, _| panic!("none has no lines"));
    }

    #[test]
    fn stripes_cover_the_area_diagonally() {
        let mut bands = Vec::new();
        stripes(100., 50., |b| bands.push(b));
        // A band every 14·√2 in x + y, until it has crossed the whole area.
        assert_eq!(bands.len(), ((150. / (STRIPE_PERIOD * std::f32::consts::SQRT_2)).ceil()) as usize);
        let [a, b, c, d] = bands[1];
        assert!((a.0 + a.1 - (c.0 + c.1 - STRIPE_WIDTH * std::f32::consts::SQRT_2)).abs() < 1e-4);
        assert!((b.0 - a.0 - STRIPE_WIDTH * std::f32::consts::SQRT_2).abs() < 1e-4 && d.1 == 50.);
    }

    #[test]
    fn names_round_trip() {
        for (name, t) in Texture::NAMES {
            assert_eq!(Texture::from_name(name), Some(t));
            assert_eq!(t.name(), name);
        }
        assert_eq!(Texture::from_name("plaid"), None);
    }
}
