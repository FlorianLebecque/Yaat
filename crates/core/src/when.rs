//! `when` conditions: small expressions over context keys that surfaces
//! publish, deciding when a command or menu item is available
//! (Stele: project/scroll/architecture/registries-commands-menus-settings).
//!
//! ```text
//! resource.ext == 'rs' && pane.tab_count > 1
//! !dock.left.visible || focus.region == 'center'
//! ```
//!
//! Grammar, loosest first: `||`, `&&`, `!`, comparisons (`== != < <= > >=`),
//! then atoms: a key, a 'string' or "string", a number, `true`, `false`, or a
//! parenthesised expression. A bare key is true when it is set and truthy
//! (true, non-zero, non-empty). A missing key is falsy and equals nothing.

use std::{collections::HashMap, fmt};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Number(f64),
    Str(String),
}

impl Value {
    fn truthy(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.,
            Value::Str(s) => !s.is_empty(),
        }
    }
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<usize> for Value {
    fn from(v: usize) -> Self {
        Value::Number(v as f64)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Number(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.to_string())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Str(v)
    }
}

/// The keys a surface publishes for conditions to read.
#[derive(Clone, Debug, Default)]
pub struct Context {
    keys: HashMap<String, Value>,
}

impl Context {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, key: impl Into<String>, value: impl Into<Value>) -> &mut Self {
        self.keys.insert(key.into(), value.into());
        self
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.keys.get(key)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Key(String),
    Lit(Value),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Cmp(Op, Box<Expr>, Box<Expr>),
}

/// A parsed condition.
#[derive(Clone, Debug, PartialEq)]
pub struct When {
    source: String,
    expr: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub at: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at {}: {}", self.at, self.message)
    }
}

impl std::error::Error for ParseError {}

impl When {
    pub fn parse(source: &str) -> Result<Self, ParseError> {
        let tokens = lex(source)?;
        let mut parser = Parser { tokens, pos: 0, end: source.len() };
        let expr = parser.or()?;
        if let Some((at, tok)) = parser.tokens.get(parser.pos) {
            return Err(ParseError { at: *at, message: format!("unexpected {tok:?}") });
        }
        Ok(Self { source: source.to_string(), expr })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn eval(&self, cx: &Context) -> bool {
        truthy(&eval(&self.expr, cx))
    }
}

fn truthy(v: &Option<Value>) -> bool {
    v.as_ref().is_some_and(Value::truthy)
}

fn eval(expr: &Expr, cx: &Context) -> Option<Value> {
    Some(match expr {
        Expr::Key(k) => return cx.get(k).cloned(),
        Expr::Lit(v) => v.clone(),
        Expr::Not(e) => Value::Bool(!truthy(&eval(e, cx))),
        Expr::And(a, b) => Value::Bool(truthy(&eval(a, cx)) && truthy(&eval(b, cx))),
        Expr::Or(a, b) => Value::Bool(truthy(&eval(a, cx)) || truthy(&eval(b, cx))),
        Expr::Cmp(op, a, b) => {
            let (a, b) = (eval(a, cx), eval(b, cx));
            Value::Bool(match (a, b) {
                // A missing key equals nothing and orders against nothing.
                (None, _) | (_, None) => *op == Op::Ne,
                (Some(a), Some(b)) => compare(*op, &a, &b),
            })
        }
    })
}

fn compare(op: Op, a: &Value, b: &Value) -> bool {
    use std::cmp::Ordering;
    let ord: Option<Ordering> = match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.partial_cmp(y),
        (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
        _ => None,
    };
    match (op, ord) {
        (Op::Eq, o) => o == Some(Ordering::Equal),
        (Op::Ne, o) => o != Some(Ordering::Equal),
        (_, None) => false,
        (Op::Lt, Some(o)) => o == Ordering::Less,
        (Op::Le, Some(o)) => o != Ordering::Greater,
        (Op::Gt, Some(o)) => o == Ordering::Greater,
        (Op::Ge, Some(o)) => o != Ordering::Less,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ident(String),
    Str(String),
    Num(f64),
    Op(Op),
    And,
    Or,
    Not,
    LParen,
    RParen,
}

fn lex(src: &str) -> Result<Vec<(usize, Tok)>, ParseError> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let err = |at: usize, m: &str| ParseError { at, message: m.to_string() };
    while i < bytes.len() {
        let c = bytes[i] as char;
        let start = i;
        let two = src.get(i..i + 2);
        match c {
            ' ' | '\t' | '\n' | '\r' => {
                i += 1;
                continue;
            }
            '(' => (out.push((start, Tok::LParen)), i += 1).1,
            ')' => (out.push((start, Tok::RParen)), i += 1).1,
            '\'' | '"' => {
                let end = src[i + 1..].find(c).ok_or_else(|| err(start, "unclosed string"))?;
                out.push((start, Tok::Str(src[i + 1..i + 1 + end].to_string())));
                i += end + 2;
            }
            _ if two == Some("&&") => (out.push((start, Tok::And)), i += 2).1,
            _ if two == Some("||") => (out.push((start, Tok::Or)), i += 2).1,
            _ if two == Some("==") => (out.push((start, Tok::Op(Op::Eq))), i += 2).1,
            _ if two == Some("!=") => (out.push((start, Tok::Op(Op::Ne))), i += 2).1,
            _ if two == Some("<=") => (out.push((start, Tok::Op(Op::Le))), i += 2).1,
            _ if two == Some(">=") => (out.push((start, Tok::Op(Op::Ge))), i += 2).1,
            '<' => (out.push((start, Tok::Op(Op::Lt))), i += 1).1,
            '>' => (out.push((start, Tok::Op(Op::Gt))), i += 1).1,
            '!' => (out.push((start, Tok::Not)), i += 1).1,
            _ if c.is_ascii_digit() || (c == '-' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)) => {
                i += 1;
                while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                    i += 1;
                }
                let n = src[start..i].parse().map_err(|_| err(start, "bad number"))?;
                out.push((start, Tok::Num(n)));
            }
            _ if c.is_ascii_alphabetic() || c == '_' => {
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || b"_.-".contains(&bytes[i])) {
                    i += 1;
                }
                out.push((start, Tok::Ident(src[start..i].to_string())));
            }
            _ => return Err(err(start, &format!("unexpected character {c:?}"))),
        }
    }
    Ok(out)
}

struct Parser {
    tokens: Vec<(usize, Tok)>,
    pos: usize,
    end: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.pos).map(|(_, t)| t)
    }

    fn at(&self) -> usize {
        self.tokens.get(self.pos).map_or(self.end, |(a, _)| *a)
    }

    fn or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.and()?;
        while self.peek() == Some(&Tok::Or) {
            self.pos += 1;
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.unary()?;
        while self.peek() == Some(&Tok::And) {
            self.pos += 1;
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if self.peek() == Some(&Tok::Not) {
            self.pos += 1;
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        let left = self.atom()?;
        if let Some(Tok::Op(op)) = self.peek().cloned() {
            self.pos += 1;
            return Ok(Expr::Cmp(op, Box::new(left), Box::new(self.atom()?)));
        }
        Ok(left)
    }

    fn atom(&mut self) -> Result<Expr, ParseError> {
        let at = self.at();
        let tok = self.tokens.get(self.pos).map(|(_, t)| t.clone());
        self.pos += 1;
        Ok(match tok {
            Some(Tok::Ident(s)) if s == "true" => Expr::Lit(Value::Bool(true)),
            Some(Tok::Ident(s)) if s == "false" => Expr::Lit(Value::Bool(false)),
            Some(Tok::Ident(s)) => Expr::Key(s),
            Some(Tok::Str(s)) => Expr::Lit(Value::Str(s)),
            Some(Tok::Num(n)) => Expr::Lit(Value::Number(n)),
            Some(Tok::LParen) => {
                let e = self.or()?;
                if self.peek() != Some(&Tok::RParen) {
                    return Err(ParseError { at: self.at(), message: "expected )".into() });
                }
                self.pos += 1;
                e
            }
            Some(t) => return Err(ParseError { at, message: format!("unexpected {t:?}") }),
            None => return Err(ParseError { at, message: "expression ends early".into() }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx() -> Context {
        let mut cx = Context::new();
        cx.set("resource.ext", "rs").set("pane.tab_count", 3usize).set("dock.left.visible", false);
        cx
    }

    fn check(src: &str) -> bool {
        When::parse(src).unwrap_or_else(|e| panic!("{src}: {e}")).eval(&cx())
    }

    #[test]
    fn keys_and_comparisons() {
        assert!(check("resource.ext == 'rs'"));
        assert!(check("resource.ext != \"py\""));
        assert!(check("pane.tab_count > 1"));
        assert!(check("pane.tab_count >= 3 && pane.tab_count <= 3"));
        assert!(!check("pane.tab_count < 3"));
        assert!(!check("dock.left.visible"));
        assert!(check("!dock.left.visible"));
    }

    #[test]
    fn precedence_and_parens() {
        // && binds tighter than ||.
        assert!(check("true || false && false"));
        assert!(!check("(true || false) && false"));
        assert!(check("!(pane.tab_count == 0) && (resource.ext == 'rs' || resource.ext == 'toml')"));
    }

    #[test]
    fn missing_keys_are_falsy_and_equal_nothing() {
        assert!(!check("focus.region"));
        assert!(!check("focus.region == 'center'"));
        assert!(check("focus.region != 'center'"));
        assert!(!check("focus.region > 0"));
        // Mismatched types never order.
        assert!(!check("resource.ext > 1"));
    }

    #[test]
    fn errors_point_at_the_problem() {
        assert_eq!(When::parse("a ==").unwrap_err().at, 4);
        assert_eq!(When::parse("(a").unwrap_err().message, "expected )");
        assert_eq!(When::parse("a == 'x").unwrap_err().message, "unclosed string");
        assert!(When::parse("a b").is_err());
        assert!(When::parse("a # b").is_err());
    }
}
