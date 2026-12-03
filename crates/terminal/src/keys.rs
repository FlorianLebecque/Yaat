//! Keystrokes to the bytes a terminal program expects (xterm conventions).
//! Keys are named as GPUI names them (`enter`, `up`, `f5`, `a`).

/// Modes set by the program that change what keys send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modes {
    /// Arrows send `ESC O A` instead of `ESC [ A` (DECCKM).
    pub app_cursor: bool,
    /// A full-screen program (vi, less) that reads the wheel as arrow keys.
    pub alt_scroll: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    /// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl; 1 is none.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

/// The bytes for `key` pressed with `mods`. `typed` is the text the key
/// produced, if any (shifted or composed characters). `None`: the key sends
/// nothing (a lone modifier).
pub fn encode(key: &str, typed: Option<&str>, mods: Mods, modes: Modes) -> Option<Vec<u8>> {
    let m = mods.param();
    let csi = |s: &str| Some(format!("\x1b[{s}").into_bytes());
    // `ESC [ 1 ; m X` with modifiers, else `ESC [ X` (or `ESC O X` in app mode).
    let letter = |x: char, app: bool| {
        if m > 1 {
            csi(&format!("1;{m}{x}"))
        } else if app {
            Some(format!("\x1bO{x}").into_bytes())
        } else {
            csi(&x.to_string())
        }
    };
    let tilde = |n: u8| {
        if m > 1 {
            csi(&format!("{n};{m}~"))
        } else {
            csi(&format!("{n}~"))
        }
    };

    let named = match key {
        "up" => letter('A', modes.app_cursor),
        "down" => letter('B', modes.app_cursor),
        "right" => letter('C', modes.app_cursor),
        "left" => letter('D', modes.app_cursor),
        "home" => letter('H', modes.app_cursor),
        "end" => letter('F', modes.app_cursor),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => letter('P', true),
        "f2" => letter('Q', true),
        "f3" => letter('R', true),
        "f4" => letter('S', true),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "enter" => Some(b"\r".to_vec()),
        "tab" if mods.shift => csi("Z"),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(b"\x1b".to_vec()),
        "backspace" if mods.ctrl => Some(vec![0x08]),
        "backspace" => Some(vec![0x7f]),
        "space" if mods.ctrl => Some(vec![0]),
        "space" => Some(b" ".to_vec()),
        _ => None,
    };
    let bytes = match named {
        // Alt on a key with its own sequence already rides in `m`.
        Some(bytes) if bytes.first() == Some(&0x1b) && bytes.len() > 1 => return Some(bytes),
        Some(bytes) => bytes,
        None if mods.ctrl => vec![control(key)?],
        None => {
            let text = typed
                .filter(|t| !t.is_empty())
                .or_else(|| (key.chars().count() == 1).then_some(key))?;
            text.as_bytes().to_vec()
        }
    };
    if mods.alt {
        let mut out = vec![0x1b];
        out.extend(bytes);
        return Some(out);
    }
    Some(bytes)
}

/// Ctrl with a key: the C0 control code.
fn control(key: &str) -> Option<u8> {
    let mut chars = key.chars();
    let (c, None) = (chars.next()?, chars.next()) else {
        return None;
    };
    match c.to_ascii_lowercase() {
        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: &str, typed: Option<&str>, mods: Mods) -> Vec<u8> {
        encode(key, typed, mods, Modes::default()).unwrap()
    }

    const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };
    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };

    #[test]
    fn text_and_controls() {
        assert_eq!(enc("a", Some("a"), NONE), b"a");
        assert_eq!(enc("a", Some("A"), SHIFT), b"A");
        assert_eq!(enc("c", None, CTRL), [3]);
        assert_eq!(enc("[", None, CTRL), [0x1b]);
        assert_eq!(enc("b", Some("b"), ALT), b"\x1bb");
        assert_eq!(enc("enter", None, NONE), b"\r");
        assert_eq!(enc("backspace", None, NONE), [0x7f]);
        assert_eq!(enc("backspace", None, ALT), b"\x1b\x7f");
        assert_eq!(enc("tab", None, SHIFT), b"\x1b[Z");
        assert_eq!(enc("é", Some("é"), NONE), "é".as_bytes());
        assert_eq!(encode("shift", None, SHIFT, Modes::default()), None);
    }

    #[test]
    fn cursor_keys_follow_the_mode_and_modifiers() {
        assert_eq!(enc("up", None, NONE), b"\x1b[A");
        assert_eq!(
            encode(
                "up",
                None,
                NONE,
                Modes {
                    app_cursor: true,
                    ..Modes::default()
                }
            )
            .unwrap(),
            b"\x1bOA"
        );
        assert_eq!(enc("right", None, CTRL), b"\x1b[1;5C");
        assert_eq!(enc("left", None, ALT), b"\x1b[1;3D");
        assert_eq!(enc("delete", None, NONE), b"\x1b[3~");
        assert_eq!(enc("pageup", None, SHIFT), b"\x1b[5;2~");
        assert_eq!(enc("f1", None, NONE), b"\x1bOP");
        assert_eq!(enc("f5", None, NONE), b"\x1b[15~");
    }
}
