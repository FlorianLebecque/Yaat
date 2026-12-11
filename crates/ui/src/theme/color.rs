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

/// An OKLCh colour (L 0–1, C, H in degrees, alpha 0–1) as a GPUI colour,
/// brought into sRGB as `oklch(…)` in a theme file is.
pub fn oklch(l: f32, c: f32, h: f32, a: f32) -> Hsla {
    let [r, g, b] = oklch_to_srgb(l.clamp(0., 1.) as f64, c.max(0.) as f64, h as f64);
    Hsla::from(Rgba { r: r as f32, g: g as f32, b: b as f32, a: a.clamp(0., 1.) })
}

/// A colour's OKLCh: [L, C, H in degrees, alpha]. A grey's hue is 0.
pub fn to_oklch(c: Hsla) -> [f32; 4] {
    let c = c.to_rgb();
    let lin = |x: f32| {
        let x = x.clamp(0., 1.) as f64;
        if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(c.r), lin(c.g), lin(c.b));
    let l_ = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m_ = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s_ = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let l = 0.210_454_255_3 * l_ + 0.793_617_785_0 * m_ - 0.004_072_046_8 * s_;
    let a = 1.977_998_495_1 * l_ - 2.428_592_205_0 * m_ + 0.450_593_709_9 * s_;
    let b = 0.025_904_037_1 * l_ + 0.782_771_766_2 * m_ - 0.808_675_766_0 * s_;
    let chroma = (a * a + b * b).sqrt();
    let hue = if chroma < 1e-4 { 0. } else { b.atan2(a).to_degrees().rem_euclid(360.) };
    [l as f32, chroma as f32, hue as f32, c.a]
}

/// WCAG relative luminance of a colour, its alpha ignored.
pub fn luminance(c: Hsla) -> f32 {
    let c = c.to_rgb();
    let lin = |x: f32| if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// `top` painted over opaque `under`.
pub fn over(top: Hsla, under: Hsla) -> Hsla {
    let (t, u) = (top.to_rgb(), under.to_rgb());
    let m = |a: f32, b: f32| a * t.a + b * (1. - t.a);
    Hsla::from(Rgba { r: m(t.r, u.r), g: m(t.g, u.g), b: m(t.b, u.b), a: 1. })
}

/// WCAG contrast of `fg` painted over opaque `bg`, 1 to 21.
pub fn contrast(fg: Hsla, bg: Hsla) -> f32 {
    let (a, b) = (luminance(over(fg, bg)), luminance(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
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
