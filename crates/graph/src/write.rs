//! Writing DOT for `dot`: what every diagram's DOT shares. Sizes in points
//! become inches, text is quoted, a label can hold room without text, and an
//! edge that ends on a cluster ends on an invisible anchor inside it.

/// Points (Yaat's unit, and what `dot -Tjson` gives back) as the inches DOT
/// sizes are written in.
pub fn inches(points: f32) -> f32 {
    points / 72.
}

/// `s` as a DOT string: quoted, with `\` and `"` escaped.
pub fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A label `dot` leaves `w` × `h` points for and does not draw: an empty
/// fixed-size HTML table. `dot` would measure text in its own fonts, not the
/// ones Yaat draws with, so the caller measures and draws it.
pub fn blank_label((w, h): (f32, f32)) -> String {
    format!(
        "<<TABLE BORDER=\"0\" CELLPADDING=\"0\" CELLSPACING=\"0\"><TR><TD WIDTH=\"{}\" HEIGHT=\"{}\" FIXEDSIZE=\"TRUE\"></TD></TR></TABLE>>",
        w.ceil().max(1.),
        h.ceil().max(1.)
    )
}

/// The invisible point `name` that an edge to or from a cluster ends on;
/// the edge's `lhead` or `ltail` clips it at the cluster's edge.
pub fn anchor(name: &str) -> String {
    format!("{name} [shape=point style=invis width=0.01 fixedsize=true]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_escape_and_labels_hold_room() {
        assert_eq!(quote(r#"a "b" \c"#), r#""a \"b\" \\c""#);
        assert_eq!(inches(144.), 2.);
        assert!(blank_label((10.2, 0.)).contains("WIDTH=\"11\" HEIGHT=\"1\""));
        assert_eq!(anchor("a3"), "a3 [shape=point style=invis width=0.01 fixedsize=true]");
    }
}
