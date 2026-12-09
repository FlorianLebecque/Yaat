//! Files as text: which encoding a file is in (a BOM, UTF-8, else a fallback),
//! and how it is written back the same way. Line breaks stay in the text as
//! the file has them; `line_ending` says which it mostly uses.

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};

use crate::text::buffer::Change;

/// How a file's text is stored on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub encoding: &'static Encoding,
    /// Written with a byte order mark.
    pub bom: bool,
}

impl Default for Format {
    fn default() -> Self {
        Self { encoding: UTF_8, bom: false }
    }
}

impl Format {
    /// Its name for people: `UTF-8`, `UTF-8 with BOM`, `windows-1252`.
    pub fn label(&self) -> String {
        if self.bom && self.encoding == UTF_8 { "UTF-8 with BOM".into() } else { self.encoding.name().into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
        }
    }
}

/// Why bytes are not shown as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotText {
    /// NUL bytes, outside UTF-16.
    Binary,
    /// Not valid in the encoding asked for.
    Invalid(&'static Encoding),
}

impl std::fmt::Display for NotText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Binary => write!(f, "This file is binary."),
            Self::Invalid(e) => write!(f, "This file is not {} text.", e.name()),
        }
    }
}

/// The text of `bytes`: by their BOM, else as UTF-8, else as `fallback`.
pub fn decode(bytes: &[u8], fallback: &'static Encoding) -> Result<(String, Format), NotText> {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        return decode_as(&bytes[bom_len..], Format { encoding, bom: true });
    }
    // Text has no NUL; UTF-16 without a BOM is not guessed.
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return Err(NotText::Binary);
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok((text.to_string(), Format::default())),
        Err(_) => decode_as(bytes, Format { encoding: fallback, bom: false }),
    }
}

/// The text of `bytes` read as `encoding` (Reopen with Encoding): a BOM of
/// that encoding is skipped and kept.
pub fn decode_with(bytes: &[u8], encoding: &'static Encoding) -> Result<(String, Format), NotText> {
    match Encoding::for_bom(bytes) {
        Some((e, bom_len)) if e == encoding => decode_as(&bytes[bom_len..], Format { encoding, bom: true }),
        _ => decode_as(bytes, Format { encoding, bom: false }),
    }
}

/// The text of `bytes` (without their BOM) in `format`'s encoding.
pub fn decode_as(bytes: &[u8], format: Format) -> Result<(String, Format), NotText> {
    let (text, had_errors) = format.encoding.decode_without_bom_handling(bytes);
    if had_errors {
        return Err(NotText::Invalid(format.encoding));
    }
    Ok((text.into_owned(), format))
}

/// `text` as bytes in `format`; Err names the first character the encoding
/// has no byte for.
pub fn encode(text: &str, format: Format) -> Result<Vec<u8>, char> {
    let mut out = Vec::with_capacity(text.len() + 3);
    if format.encoding == UTF_16LE || format.encoding == UTF_16BE {
        // encoding_rs writes UTF-16 as UTF-8 (the web's rule): by hand.
        let le = format.encoding == UTF_16LE;
        if format.bom {
            out.extend_from_slice(if le { &[0xFF, 0xFE] } else { &[0xFE, 0xFF] });
        }
        for unit in text.encode_utf16() {
            out.extend_from_slice(&if le { unit.to_le_bytes() } else { unit.to_be_bytes() });
        }
        return Ok(out);
    }
    if format.bom && format.encoding == UTF_8 {
        out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    let mut encoder = format.encoding.new_encoder();
    let mut chunk = vec![0; encoder.max_buffer_length_from_utf8_without_replacement(text.len()).unwrap_or(text.len() * 4)];
    let (result, read, written) = encoder.encode_from_utf8_without_replacement(text, &mut chunk, true);
    match result {
        encoding_rs::EncoderResult::Unmappable(c) => Err(c),
        _ => {
            debug_assert_eq!(read, text.len());
            out.extend_from_slice(&chunk[..written]);
            Ok(out)
        }
    }
}

/// The line break most lines end with; LF when there is none.
pub fn line_ending(text: &str) -> LineEnding {
    let lines = text.matches('\n').count();
    let crlf = text.matches("\r\n").count();
    if crlf * 2 > lines { LineEnding::Crlf } else { LineEnding::Lf }
}

/// The changes that make every line break of `text` `ending`: a `\r` added
/// or removed before each `\n`, so carets and the rest of the text stay put.
pub fn line_ending_changes(text: &str, ending: LineEnding) -> Vec<Change> {
    text.match_indices('\n')
        .filter_map(|(at, _)| {
            let crlf = text[..at].ends_with('\r');
            match ending {
                LineEnding::Lf if crlf => Some(Change::delete(at - 1..at)),
                LineEnding::Crlf if !crlf => Some(Change::insert(at, "\r")),
                _ => None,
            }
        })
        .collect()
}

/// The encoding a label names (`utf-8`, `latin1`, `windows-1252`, `shift_jis`).
pub fn encoding_for(label: &str) -> Option<&'static Encoding> {
    Encoding::for_label(label.trim().as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::{SHIFT_JIS, WINDOWS_1252};

    #[test]
    fn utf8_without_and_with_bom() {
        assert_eq!(decode("café".as_bytes(), WINDOWS_1252), Ok(("café".into(), Format::default())));
        let (text, format) = decode(b"\xEF\xBB\xBFhi", WINDOWS_1252).unwrap();
        assert_eq!((text.as_str(), format.bom, format.label()), ("hi", true, "UTF-8 with BOM".into()));
        assert_eq!(encode("hi", format).unwrap(), b"\xEF\xBB\xBFhi");
    }

    #[test]
    fn not_utf8_falls_back_and_round_trips() {
        let bytes = b"caf\xe9 \x81\n";
        let (text, format) = decode(bytes, WINDOWS_1252).unwrap();
        assert!(text.starts_with("caf\u{e9} "));
        assert_eq!(format.encoding, WINDOWS_1252);
        assert_eq!(encode(&text, format).unwrap(), bytes);
        assert_eq!(decode(bytes, UTF_8), Err(NotText::Invalid(UTF_8)));
        assert_eq!(decode_with("café".as_bytes(), WINDOWS_1252).unwrap().0, "caf\u{c3}\u{a9}", "reopened as another");
        assert_eq!(decode_with(b"\xEF\xBB\xBFhi", UTF_8).unwrap(), ("hi".into(), Format { encoding: UTF_8, bom: true }));
    }

    #[test]
    fn utf16_by_bom_round_trips() {
        let bytes = b"\xFF\xFEh\0i\0";
        let (text, format) = decode(bytes, WINDOWS_1252).unwrap();
        assert_eq!((text.as_str(), format.encoding), ("hi", UTF_16LE));
        assert_eq!(encode(&text, format).unwrap(), bytes);
    }

    #[test]
    fn binary_and_unmappable() {
        assert_eq!(decode(b"\x7fELF\0\0", WINDOWS_1252), Err(NotText::Binary));
        assert_eq!(encode("a€b", Format { encoding: SHIFT_JIS, bom: false }), Err('€'));
        assert_eq!(encoding_for("latin1"), Some(WINDOWS_1252));
    }

    #[test]
    fn line_endings() {
        assert_eq!(line_ending("a\r\nb\r\nc\n"), LineEnding::Crlf);
        assert_eq!(line_ending("a\nb\r\nc\n"), LineEnding::Lf);
        assert_eq!(line_ending("a"), LineEnding::Lf);
        let ranges = |text: &str, e| line_ending_changes(text, e).into_iter().map(|c| (c.range, c.text)).collect::<Vec<_>>();
        assert_eq!(ranges("a\r\nb\nc", LineEnding::Crlf), vec![(4..4, "\r".to_string())]);
        assert_eq!(ranges("a\r\nb\n", LineEnding::Lf), vec![(1..2, String::new())]);
    }
}
