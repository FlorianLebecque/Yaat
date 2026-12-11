//! Tokens of the LikeC4 language. The lexer never fails: a character it
//! does not know becomes a `Punct`, so the parser can skip properties it
//! does not read (URLs, icons) without understanding them.

use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    /// A name or keyword: letters, digits, `_`, `-` (not leading).
    Ident(String),
    /// A quoted string, `'…'` or `"…"`, escapes resolved, may span lines.
    Str(String),
    /// A number, kept as written (`15`, `0.5`).
    Num(String),
    /// `#name`
    Tag(String),
    /// `->`
    Arrow,
    /// `<->`
    BiArrow,
    /// `<-`
    BackArrow,
    /// `-[` (a relationship kind follows, then `]->`)
    KindOpen,
    /// `]->`
    KindClose,
    /// `.*`
    DotStar,
    /// `.**`
    DotStarStar,
    /// `._`
    DotUnderscore,
    /// Any other single character: `{ } ( ) , = . * : ; [ ] %` …
    Punct(char),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    /// 1-based line where the token starts.
    pub line: u32,
    /// Byte offsets in the source, start inclusive, end exclusive, the token
    /// as written: a `Str` with its quotes, a `Tag` with its `#`.
    pub span: Range<usize>,
}

pub fn lex(src: &str) -> Vec<Token> {
    let chars: Vec<char> = src.chars().collect();
    // Byte offset of each char index, and of the end.
    let mut offsets: Vec<usize> = src.char_indices().map(|(b, _)| b).collect();
    offsets.push(src.len());
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1u32;
    let at = |i: usize| chars.get(i).copied().unwrap_or('\0');
    while i < chars.len() {
        let c = chars[i];
        let start_line = line;
        let start_byte = offsets[i];
        // `end` is the char index after the token (an unterminated string
        // may run past the input).
        let push = |out: &mut Vec<Token>, tok, end: usize| {
            out.push(Token { tok, line: start_line, span: start_byte..offsets[end.min(chars.len())] })
        };
        match c {
            '\n' => {
                line += 1;
                i += 1;
            }
            c if c.is_whitespace() => i += 1,
            // `//` after `:` is a URL (`https://…`), not a comment.
            '/' if at(i + 1) == '/' && (i == 0 || chars[i - 1] != ':') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == '*' => {
                i += 2;
                while i < chars.len() && !(chars[i] == '*' && at(i + 1) == '/') {
                    if chars[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 2;
            }
            '\'' | '"' => {
                let quote = c;
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != quote {
                    match chars[i] {
                        '\\' if i + 1 < chars.len() => {
                            let e = chars[i + 1];
                            s.push(match e {
                                'n' => '\n',
                                't' => '\t',
                                e => e,
                            });
                            i += 2;
                            continue;
                        }
                        '\n' => line += 1,
                        _ => {}
                    }
                    s.push(chars[i]);
                    i += 1;
                }
                i += 1;
                push(&mut out, Tok::Str(s), i);
            }
            '#' if is_ident_start(at(i + 1)) => {
                let (name, next) = ident(&chars, i + 1);
                i = next;
                push(&mut out, Tok::Tag(name), i);
            }
            '-' if at(i + 1) == '>' => {
                i += 2;
                push(&mut out, Tok::Arrow, i);
            }
            '-' if at(i + 1) == '[' => {
                i += 2;
                push(&mut out, Tok::KindOpen, i);
            }
            ']' if at(i + 1) == '-' && at(i + 2) == '>' => {
                i += 3;
                push(&mut out, Tok::KindClose, i);
            }
            '<' if at(i + 1) == '-' && at(i + 2) == '>' => {
                i += 3;
                push(&mut out, Tok::BiArrow, i);
            }
            '<' if at(i + 1) == '-' => {
                i += 2;
                push(&mut out, Tok::BackArrow, i);
            }
            '.' if at(i + 1) == '*' && at(i + 2) == '*' => {
                i += 3;
                push(&mut out, Tok::DotStarStar, i);
            }
            '.' if at(i + 1) == '*' => {
                i += 2;
                push(&mut out, Tok::DotStar, i);
            }
            '.' if at(i + 1) == '_' && !is_ident_char(at(i + 2)) => {
                i += 2;
                push(&mut out, Tok::DotUnderscore, i);
            }
            c if c.is_ascii_digit() => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                    i += 1;
                }
                push(&mut out, Tok::Num(chars[start..i].iter().collect()), i);
            }
            c if is_ident_start(c) => {
                let (name, next) = ident(&chars, i);
                i = next;
                push(&mut out, Tok::Ident(name), i);
            }
            c => {
                i += 1;
                push(&mut out, Tok::Punct(c), i);
            }
        }
    }
    out
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A name from `start`. A `-` belongs to it only when a name character
/// follows and it does not start an arrow (`a-b` is one name, `a->b` is not).
fn ident(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        let dash_in_name = c == '-'
            && chars.get(i + 1).is_some_and(|n| is_ident_char(*n))
            && i > start;
        if is_ident_char(c) || dash_in_name {
            i += 1;
        } else {
            break;
        }
    }
    (chars[start..i].iter().collect(), i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> Vec<Tok> {
        lex(src).into_iter().map(|t| t.tok).collect()
    }

    fn id(s: &str) -> Tok {
        Tok::Ident(s.into())
    }

    #[test]
    fn element_declaration_with_strings_and_tags() {
        assert_eq!(
            toks("api = container 'API' {\n  #external\n  technology \"Rust\"\n}"),
            [
                id("api"),
                Tok::Punct('='),
                id("container"),
                Tok::Str("API".into()),
                Tok::Punct('{'),
                Tok::Tag("external".into()),
                id("technology"),
                Tok::Str("Rust".into()),
                Tok::Punct('}'),
            ]
        );
    }

    #[test]
    fn arrows_kinds_and_selectors() {
        assert_eq!(
            toks("a.b -> c <-> d <- e -[ros]-> f x.* y.** z._"),
            [
                id("a"),
                Tok::Punct('.'),
                id("b"),
                Tok::Arrow,
                id("c"),
                Tok::BiArrow,
                id("d"),
                Tok::BackArrow,
                id("e"),
                Tok::KindOpen,
                id("ros"),
                Tok::KindClose,
                id("f"),
                id("x"),
                Tok::DotStar,
                id("y"),
                Tok::DotStarStar,
                id("z"),
                Tok::DotUnderscore,
            ]
        );
    }

    #[test]
    fn comments_escapes_lines_and_dashed_names() {
        let t = lex("// note\n/* a\nb */ x-y 'it\\'s\nfine' 15%");
        assert_eq!(t[0], Token { tok: id("x-y"), line: 3, span: 18..21 });
        assert_eq!(t[1], Token { tok: Tok::Str("it's\nfine".into()), line: 3, span: 22..34 });
        assert_eq!(t[2], Token { tok: Tok::Num("15".into()), line: 4, span: 35..37 });
        assert_eq!(t[3].tok, Tok::Punct('%'));
    }

    #[test]
    fn unknown_text_still_lexes() {
        // A link property: the parser skips it line by line.
        let link = toks("style { link https://example.com/a?b=c 'Docs' }");
        assert_eq!(link.last(), Some(&Tok::Punct('}')));
        assert!(link.contains(&Tok::Str("Docs".into())));
        assert_eq!(toks("icon tech:docker"), [id("icon"), id("tech"), Tok::Punct(':'), id("docker")]);
    }

    #[test]
    fn spans_are_byte_offsets_of_the_token_as_written() {
        let src = "é = x 'Ünï' #tag a-b -> c <-> d\n\"q\\\"\" 1.5 .** é";
        let t = lex(src);
        let text: Vec<&str> = t.iter().map(|t| &src[t.span.clone()]).collect();
        assert_eq!(
            text,
            ["é", "=", "x", "'Ünï'", "#tag", "a-b", "->", "c", "<->", "d", "\"q\\\"\"", "1.5", ".**", "é"]
        );
        // An unterminated string ends with the input.
        let t = lex("a 'ü");
        assert_eq!(&"a 'ü"[t[1].span.clone()], "'ü");
    }
}
