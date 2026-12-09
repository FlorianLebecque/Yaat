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
