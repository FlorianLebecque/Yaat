use super::*;

fn close(a: Hsla, b: Hsla) -> bool {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    [a.r - b.r, a.g - b.g, a.b - b.b, a.a - b.a].iter().all(|d| d.abs() < 1. / 255.)
}

#[test]
fn colours_parse_in_three_forms() {
    let red = parse_color("#ff0000").unwrap();
    assert!(close(red, parse_color("#f00").unwrap()));
    assert!(close(red, parse_color("#ff0000ff").unwrap()));
    let half = parse_color("#00000080").unwrap().to_rgb();
    assert!((half.a - 128. / 255.).abs() < 1e-4);
    for bad in ["ff0000", "#ff00", "#gg0000", "#ff00000", "", "#"] {
        assert!(parse_color(bad).is_err(), "{bad}");
    }
    assert_eq!(format_color(parse_color("#7aa2f7").unwrap()), "#7aa2f7");
    assert_eq!(format_color(parse_color("#7aa2f780").unwrap()), "#7aa2f780");
}

fn hex(c: Hsla) -> String {
    format_color(c)
}

#[test]
fn oklch_colours_convert_to_srgb() {
    // CSS's red, white and black, and their OKLCh.
    assert_eq!(hex(parse_color("oklch(0.628 0.2577 29.23)").unwrap()), "#ff0000");
    assert_eq!(hex(parse_color("oklch(1 0 0)").unwrap()), "#ffffff");
    assert_eq!(hex(parse_color("oklch(0 0 0)").unwrap()), "#000000");
    assert_eq!(hex(parse_color("oklch(62.8% 0.2577 29.23deg)").unwrap()), "#ff0000");
    assert_eq!(hex(parse_color("OKLCH(0.8664 0.2948 142.5)").unwrap()), "#00ff00");
    assert_eq!(hex(parse_color("oklch(0.452 0.3132 264.05)").unwrap()), "#0000ff");
    // Mid grey: #808080 is OKLab L 0.5999.
    assert_eq!(hex(parse_color("  oklch(0.5999 0 0)  ").unwrap()), "#808080");
    // Alpha, as a number or a percentage.
    assert_eq!(hex(parse_color("oklch(1 0 0 / 0.5)").unwrap()), "#ffffff80");
    assert_eq!(hex(parse_color("oklch(1 0 0 / 50%)").unwrap()), "#ffffff80");
    assert_eq!(hex(parse_color("oklch(0 0 0/0)").unwrap()), "#00000000");
    // Out of gamut: chroma shrinks, lightness and hue stay; every channel in range.
    let vivid = parse_color("oklch(0.7 0.5 150)").unwrap().to_rgb();
    assert!(vivid.g > vivid.r && vivid.g > vivid.b && [vivid.r, vivid.g, vivid.b].iter().all(|x| (0. ..=1.).contains(x)));
    assert_eq!(hex(parse_color("oklch(1.4 0 0)").unwrap()), "#ffffff", "L clamps");
    for bad in ["oklch(", "oklch()", "oklch(1 0)", "oklch(1 0 0", "oklch(1 0 0 0)", "oklch(a b c)", "oklch(1 0 0 / )", "oklch(1 0 0 / x)", "okl(1 0 0)", "oklch(1 0 NaN)"] {
        assert!(parse_color(bad).is_err(), "{bad}");
    }
}
