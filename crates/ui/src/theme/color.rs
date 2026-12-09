//! Colours as theme files write them: `#rgb`, `#rrggbb`, `#rrggbbaa` and
//! CSS Color 4's `oklch(L C H / A)`, read into GPUI colours and written back.

use gpui::{Hsla, Rgba};

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `oklch(L C H)` or `oklch(L C H / A)`.
pub fn parse_color(s: &str) -> Result<Hsla, String> {
    let bad = || format!("\"{s}\" is not a colour (#rgb, #rrggbb, #rrggbbaa or oklch(L C H / A))");
    let trimmed = s.trim();
    if trimmed.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("oklch(")) {
        return parse_oklch(&trimmed[6..]).ok_or_else(bad);
    }
    let hex = trimmed.strip_prefix('#').ok_or_else(bad)?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let full = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>() + "ff",
        6 => format!("{hex}ff"),
        8 => hex.to_string(),
        _ => return Err(bad()),
    };
    let n = u32::from_str_radix(&full, 16).map_err(|_| bad())?;
    let channel = |shift: u32| ((n >> shift) & 0xff) as f32 / 255.;
    Ok(Hsla::from(Rgba { r: channel(24), g: channel(16), b: channel(8), a: channel(0) }))
}

/// What follows `oklch(`: `L C H)` or `L C H / A)`, as CSS Color 4 writes
/// it. L is 0–1 or a percentage, C a number (or a percentage of 0.4), H in
/// degrees (`deg` allowed), A 0–1 or a percentage.
fn parse_oklch(rest: &str) -> Option<Hsla> {
    let inner = rest.strip_suffix(')')?;
    let (lch, alpha) = match inner.split_once('/') {
        Some((lch, a)) => (lch, Some(a.trim())),
        None => (inner, None),
    };
    let number = |s: &str| s.parse::<f64>().ok().filter(|n| n.is_finite());
    // A plain number, or a percentage of `full`.
    let amount = |s: &str, full: f64| match s.strip_suffix('%') {
        Some(p) => number(p).map(|p| p / 100. * full),
        None => number(s),
    };
    let parts: Vec<&str> = lch.split_whitespace().collect();
    let [l, c, h] = parts[..] else { return None };
    let l = amount(l, 1.)?.clamp(0., 1.);
    let c = amount(c, 0.4)?.max(0.);
    let h = number(h.strip_suffix("deg").unwrap_or(h))?;
    let a = match alpha {
        Some(a) => amount(a, 1.)?.clamp(0., 1.),
        None => 1.,
    };
    let [r, g, b] = oklch_to_srgb(l, c, h);
    Some(Hsla::from(Rgba { r: r as f32, g: g as f32, b: b as f32, a: a as f32 }))
}

/// OKLCh to gamma-encoded sRGB, 0–1 (Björn Ottosson's OKLab matrices). A
/// colour outside sRGB keeps its lightness and hue and loses chroma until
/// it fits (CSS Color 4's gamut mapping, by bisection), then rounding is clipped.
fn oklch_to_srgb(l: f64, c: f64, h: f64) -> [f64; 3] {
    let linear = |c: f64| {
        let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
        let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
        let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
        let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
        [
            4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
            -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
            -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701_0 * s_,
        ]
    };
    // A hair outside counts as inside: the clip below absorbs it.
    let fits = |rgb: [f64; 3]| rgb.iter().all(|x| (-1e-3..=1. + 1e-3).contains(x));
    let mut rgb = linear(c);
    if !fits(rgb) {
        let (mut lo, mut hi) = (0., c);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.;
            if fits(linear(mid)) { lo = mid } else { hi = mid }
        }
        rgb = linear(lo);
    }
    rgb.map(|x| {
        let x = x.clamp(0., 1.);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }
    })
}

/// `#rrggbb`, or `#rrggbbaa` when not opaque.
pub fn format_color(c: Hsla) -> String {
    let c = c.to_rgb();
    let byte = |x: f32| (x.clamp(0., 1.) * 255.).round() as u8;
    let (r, g, b, a) = (byte(c.r), byte(c.g), byte(c.b), byte(c.a));
    if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
}

#[cfg(test)]
mod tests;
