//! Syntax colors from tree-sitter (Stele: project/yaat/architecture/v1-scope).
//! A language server can later refine these with semantic tokens; tree-sitter
//! stays the base because it is local, instant and works without a server.

use std::{ops::Range, path::Path, sync::OnceLock};

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

/// What a span of code is. The theme maps each kind to a color.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Attribute,
    Comment,
    Constant,
    Constructor,
    Escape,
    Function,
    Keyword,
    Label,
    Macro,
    Module,
    Number,
    Operator,
    Property,
    Punctuation,
    String,
    Tag,
    Type,
    VariableBuiltin,
    Parameter,
}

/// Capture names we color, paired with their kind. tree-sitter-highlight maps
/// each query capture to the longest of these that prefixes it, so
/// `function.method.call` lands on `function`. Plain `variable` is left out on
/// purpose: identifiers keep the default text color.
const CAPTURES: &[(&str, Kind)] = &[
    ("attribute", Kind::Attribute),
    ("boolean", Kind::Constant),
    ("comment", Kind::Comment),
    ("constant", Kind::Constant),
    ("constant.builtin", Kind::Constant),
    ("constructor", Kind::Constructor),
    ("escape", Kind::Escape),
    ("function", Kind::Function),
    ("function.macro", Kind::Macro),
    ("keyword", Kind::Keyword),
    ("label", Kind::Label),
    ("module", Kind::Module),
    ("namespace", Kind::Module),
    ("number", Kind::Number),
    ("float", Kind::Number),
    ("operator", Kind::Operator),
    ("property", Kind::Property),
    ("punctuation", Kind::Punctuation),
    ("string", Kind::String),
    ("string.escape", Kind::Escape),
    ("string.special", Kind::Escape),
    ("tag", Kind::Tag),
    ("type", Kind::Type),
    ("type.builtin", Kind::Type),
    ("variable.builtin", Kind::VariableBuiltin),
    ("variable.parameter", Kind::Parameter),
];

/// Colored spans of one line: byte ranges into that line, without its newline.
pub type LineSpans = Vec<(Range<usize>, Kind)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Json,
    Toml,
    C,
    Cpp,
    Go,
    Bash,
    CSharp,
    Php,
    Yaml,
    Xml,
    Html,
    Css,
    Cmake,
    Sql,
}

impl Language {
    pub const ALL: [Self; 19] = [
        Self::Rust,
        Self::Python,
        Self::JavaScript,
        Self::TypeScript,
        Self::Tsx,
        Self::Json,
        Self::Toml,
        Self::C,
        Self::Cpp,
        Self::Go,
        Self::Bash,
        Self::CSharp,
        Self::Php,
        Self::Yaml,
        Self::Xml,
        Self::Html,
        Self::Css,
        Self::Cmake,
        Self::Sql,
    ];

    /// The id settings use for per-language sections: `"[rust]"`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::Tsx => "tsx",
            Self::Json => "json",
            Self::Toml => "toml",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Go => "go",
            Self::Bash => "bash",
            Self::CSharp => "csharp",
            Self::Php => "php",
            Self::Yaml => "yaml",
            Self::Xml => "xml",
            Self::Html => "html",
            Self::Css => "css",
            Self::Cmake => "cmake",
            Self::Sql => "sql",
        }
    }

    /// What starts a line comment (Ctrl /). None where only block comments exist.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Rust | Self::JavaScript | Self::TypeScript | Self::Tsx | Self::C | Self::Cpp | Self::Go | Self::CSharp | Self::Php => Some("//"),
            Self::Python | Self::Bash | Self::Toml | Self::Yaml | Self::Cmake => Some("#"),
            Self::Sql => Some("--"),
            Self::Json | Self::Xml | Self::Html | Self::Css => None,
        }
    }

    pub fn for_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        Some(match ext {
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" | "jsx" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "c" | "h" => Self::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ino" => Self::Cpp,
            "go" => Self::Go,
            "sh" | "bash" | "zsh" => Self::Bash,
            "cs" | "csx" => Self::CSharp,
            "php" | "phtml" => Self::Php,
            "yaml" | "yml" => Self::Yaml,
            // ROS launch files, robot descriptions and .NET projects are XML too.
            "xml" | "svg" | "xsd" | "xsl" | "xaml" | "launch" | "xacro" | "urdf" | "sdf" | "csproj" | "props"
            | "targets" | "resx" => Self::Xml,
            "html" | "htm" => Self::Html,
            "css" => Self::Css,
            "cmake" => Self::Cmake,
            "sql" => Self::Sql,
            _ => match path.file_name()?.to_str()? {
                "Cargo.lock" => Self::Toml,
                "CMakeLists.txt" => Self::Cmake,
                _ => return None,
            },
        })
    }

    /// The language a Markdown fence names (```` ```rust ````): a language
    /// name or one of its file extensions.
    pub fn for_name(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        let ext = match name.as_str() {
            "rust" => "rs",
            "python" => "py",
            "javascript" | "node" => "js",
            "typescript" => "ts",
            "shell" | "console" | "shellscript" => "sh",
            "golang" => "go",
            "c++" => "cpp",
            "csharp" | "c#" => "cs",
            other => other,
        };
        Self::for_path(Path::new(&format!("x.{ext}")))
    }

    /// Built once per language, on first use.
    fn config(self) -> Option<&'static HighlightConfiguration> {
        static CONFIGS: [OnceLock<Option<HighlightConfiguration>>; Language::ALL.len()] =
            [const { OnceLock::new() }; Language::ALL.len()];
        CONFIGS[self as usize].get_or_init(|| self.build()).as_ref()
    }

    /// The tree-sitter grammar.
    fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Json => tree_sitter_json::LANGUAGE.into(),
            Self::Toml => tree_sitter_toml_ng::LANGUAGE.into(),
            Self::C => tree_sitter_c::LANGUAGE.into(),
            Self::Cpp => tree_sitter_cpp::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
            Self::Bash => tree_sitter_bash::LANGUAGE.into(),
            Self::CSharp => tree_sitter_c_sharp::LANGUAGE.into(),
            Self::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Self::Yaml => tree_sitter_yaml::LANGUAGE.into(),
            Self::Xml => tree_sitter_xml::LANGUAGE_XML.into(),
            Self::Html => tree_sitter_html::LANGUAGE.into(),
            Self::Css => tree_sitter_css::LANGUAGE.into(),
            Self::Cmake => tree_sitter_cmake::LANGUAGE.into(),
            Self::Sql => tree_sitter_sequel::LANGUAGE.into(),
        }
    }

    fn build(self) -> Option<HighlightConfiguration> {
        use tree_sitter_javascript as js;
        let join = |a: &str, b: &str| format!("{a}\n{b}");
        let (highlights, injections, locals): (String, &str, &str) =
            match self {
                Self::Rust => (tree_sitter_rust::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Python => (tree_sitter_python::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::JavaScript => (
                    join(js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY),
                    "",
                    js::LOCALS_QUERY,
                ),
                // The TypeScript queries only add to the JavaScript ones.
                Self::TypeScript => (
                    join(tree_sitter_typescript::HIGHLIGHTS_QUERY, js::HIGHLIGHT_QUERY),
                    "",
                    tree_sitter_typescript::LOCALS_QUERY,
                ),
                Self::Tsx => (
                    format!(
                        "{}\n{}\n{}",
                        tree_sitter_typescript::HIGHLIGHTS_QUERY,
                        js::JSX_HIGHLIGHT_QUERY,
                        js::HIGHLIGHT_QUERY
                    ),
                    "",
                    tree_sitter_typescript::LOCALS_QUERY,
                ),
                Self::Json => (tree_sitter_json::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Toml => (tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::C => (tree_sitter_c::HIGHLIGHT_QUERY.into(), "", ""),
                // The C++ query only adds to the C one.
                Self::Cpp => (
                    join(tree_sitter_cpp::HIGHLIGHT_QUERY, tree_sitter_c::HIGHLIGHT_QUERY),
                    "",
                    "",
                ),
                Self::Go => (tree_sitter_go::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Bash => (tree_sitter_bash::HIGHLIGHT_QUERY.into(), "", ""),
                Self::CSharp => (tree_sitter_c_sharp::HIGHLIGHTS_QUERY.into(), "", ""),
                // PHP in an HTML page; the HTML around it stays plain until injections come.
                Self::Php => (tree_sitter_php::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Yaml => (tree_sitter_yaml::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Xml => (tree_sitter_xml::XML_HIGHLIGHT_QUERY.into(), "", ""),
                Self::Html => (tree_sitter_html::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Css => (tree_sitter_css::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Cmake => (tree_sitter_cmake::HIGHLIGHTS_QUERY.into(), "", ""),
                Self::Sql => (tree_sitter_sequel::HIGHLIGHTS_QUERY.into(), "", ""),
            };
        let mut config =
            HighlightConfiguration::new(self.grammar(), format!("{self:?}"), &highlights, injections, locals)
                .inspect_err(|e| eprintln!("scroll: {self:?} highlight query: {e}"))
                .ok()?;
        let names: Vec<&str> = CAPTURES.iter().map(|(name, _)| *name).collect();
        config.configure(&names);
        Some(config)
    }
}

/// Colors `source` line by line. Returns one entry per line of `source`
/// (split on `\n`), or `None` when the language's grammar fails to load or
/// the parse fails.
pub fn highlight(language: Language, source: &str) -> Option<Vec<LineSpans>> {
    let config = language.config()?;
    let mut highlighter = Highlighter::new();
    let events = highlighter.highlight(config, source.as_bytes(), None, None, |_| None).ok()?;

    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let mut lines: Vec<LineSpans> = vec![Vec::new(); line_starts.len()];
    let mut stack: Vec<Kind> = Vec::new();

    for event in events {
        match event.ok()? {
            HighlightEvent::HighlightStart(h) => stack.push(CAPTURES[h.0].1),
            HighlightEvent::HighlightEnd => {
                stack.pop();
            }
            HighlightEvent::Source { start, end } => {
                let Some(&kind) = stack.last() else { continue };
                // A span can cross lines (block comments, strings): cut it per line.
                let mut line = line_starts.partition_point(|&s| s <= start) - 1;
                let mut from = start;
                while from < end {
                    let line_start = line_starts[line];
                    let line_end = line_starts.get(line + 1).map_or(source.len(), |&s| s - 1);
                    let to = end.min(line_end);
                    if to > from {
                        lines[line].push((from - line_start..to - line_start, kind));
                    }
                    line += 1;
                    if line >= line_starts.len() {
                        break;
                    }
                    from = line_starts[line].max(from);
                }
            }
        }
    }
    Some(lines)
}

/// A block of code spanning lines: a function, a body in braces, an element,
/// a multi-line comment. Folding hides `hidden`; its guide runs down those
/// lines at `indent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The line it opens on, which stays visible when folded.
    pub line: usize,
    /// The lines after it up to its end; a last line that only closes it
    /// (`}`, `</div>`, `else:` of the next branch) stays visible too.
    pub hidden: Range<usize>,
    /// Its last line: the closing one, or the last of `hidden`.
    pub last: usize,
    /// Bytes of leading whitespace on `line`.
    pub indent: usize,
}

/// The blocks of `source`, by opening line, at most one per line: the
/// smallest, so `if x {` folds its branch and leaves `} else {` showing.
/// `None` when the grammar fails to load or the parse fails.
pub fn blocks(language: Language, source: &str) -> Option<Vec<Block>> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&language.grammar()).ok()?;
    let tree = parser.parse(source, None)?;
    let lines: Vec<&str> = source.split('\n').collect();

    let mut by_line: Vec<Option<Block>> = vec![None; lines.len()];
    let mut cursor = tree.walk();
    // Depth first over every node below the root.
    let mut descended = cursor.goto_first_child();
    while descended || cursor.goto_next_sibling() || climb(&mut cursor) {
        let node = cursor.node();
        let (start, end) = (node.start_position(), node.end_position());
        // Some grammars end a node at the next line's start.
        let last = if end.column == 0 && end.row > start.row { end.row - 1 } else { end.row };
        if last > start.row {
            let hidden = start.row + 1..if closes(lines[last]) { last } else { last + 1 };
            let slot = &mut by_line[start.row];
            if !hidden.is_empty() && slot.as_ref().is_none_or(|b| hidden.end < b.hidden.end) {
                let line = lines[start.row];
                let indent = line.len() - line.trim_start().len();
                *slot = Some(Block { line: start.row, hidden, last, indent });
            }
        }
        descended = last > start.row && cursor.goto_first_child();
    }
    Some(by_line.into_iter().flatten().collect())
}

/// A line that starts by closing a block: `}`, `)`, `]`, an end tag, the end
/// of a comment, or a closing keyword (`fi`, `done`, `end`, `endif`).
fn closes(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with(['}', ')', ']']) || t.starts_with("</") || t.starts_with("*/") || t.starts_with("-->") {
        return true;
    }
    let word = t.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
    matches!(word, "fi" | "done" | "esac" | "end" | "END" | "endif" | "endforeach" | "endwhile" | "endfunction" | "endmacro")
}

/// Up to the next sibling of an ancestor; false at the root.
fn climb(cursor: &mut tree_sitter::TreeCursor) -> bool {
    while cursor.goto_parent() {
        if cursor.depth() > 0 && cursor.goto_next_sibling() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_names() {
        assert_eq!(Language::for_name("Rust"), Some(Language::Rust));
        assert_eq!(Language::for_name("py"), Some(Language::Python));
        assert_eq!(Language::for_name("shell"), Some(Language::Bash));
        assert_eq!(Language::for_name("mermaid"), None);
        assert_eq!(Language::for_name("c#"), Some(Language::CSharp));
        assert_eq!(Language::for_name("yml"), Some(Language::Yaml));
    }

    #[test]
    fn file_names() {
        assert_eq!(Language::for_path(Path::new("robot.urdf")), Some(Language::Xml));
        assert_eq!(Language::for_path(Path::new("bringup.launch")), Some(Language::Xml));
        assert_eq!(Language::for_path(Path::new("src/CMakeLists.txt")), Some(Language::Cmake));
        assert_eq!(Language::for_path(Path::new("notes.txt")), None);
    }

    #[test]
    fn every_language_loads() {
        for (i, lang) in Language::ALL.into_iter().enumerate() {
            // `config` indexes by discriminant: ALL must list them in order.
            assert_eq!(lang as usize, i);
            assert!(lang.config().is_some(), "{lang:?} failed to load");
        }
    }

    #[test]
    fn new_languages_color_something() {
        for (lang, src) in [
            (Language::CSharp, "class A { int x = 1; } // hi"),
            (Language::Php, "<?php function f($a) { return \"s\"; } // hi"),
            (Language::Yaml, "key: \"value\" # hi"),
            (Language::Xml, "<a b=\"c\"><!-- hi --></a>"),
            (Language::Html, "<a href=\"x\"><!-- hi --></a>"),
            (Language::Css, "a { color: red; } /* hi */"),
            (Language::Cmake, "add_executable(app main.cpp) # hi"),
            (Language::Sql, "SELECT a FROM t; -- hi"),
        ] {
            let lines = highlight(lang, src).unwrap();
            assert!(!lines[0].is_empty(), "{lang:?} colored nothing");
        }
    }

    fn shown(lang: Language, src: &str) -> Vec<(usize, Range<usize>, usize)> {
        blocks(lang, src).unwrap().into_iter().map(|b| (b.line, b.hidden, b.indent)).collect()
    }

    #[test]
    fn rust_blocks_keep_their_closing_line() {
        let src = "fn main() {\n    if x {\n        a();\n    } else {\n        b();\n    }\n}\n";
        // `if` folds its branch only: `} else {` and `}` stay in view.
        assert_eq!(shown(Language::Rust, src), vec![(0, 1..6, 0), (1, 2..3, 4), (3, 4..5, 4)]);
    }

    #[test]
    fn python_blocks_end_on_their_last_statement() {
        let src = "def f(a):\n    if a:\n        return 1\n    return 2\n\nx = 1\n";
        assert_eq!(shown(Language::Python, src), vec![(0, 1..4, 0), (1, 2..3, 4)]);
    }

    #[test]
    fn a_block_closed_on_its_next_line_folds_nothing() {
        assert_eq!(shown(Language::Rust, "fn f() {\n}\n"), vec![]);
    }

    #[test]
    fn end_tags_and_keywords_close() {
        assert_eq!(shown(Language::Html, "<ul>\n  <li>a</li>\n</ul>\n"), vec![(0, 1..2, 0)]);
        assert_eq!(shown(Language::Bash, "if a; then\n  b\nfi\n"), vec![(0, 1..2, 0)]);
    }

    #[test]
    fn rust_spans_per_line() {
        let src = "fn main() {\n    /* a\n b */ let x = \"hi\";\n}";
        let lines = highlight(Language::Rust, src).unwrap();
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains(&(0..2, Kind::Keyword)));
        assert!(lines[0].contains(&(3..7, Kind::Function)));
        // The block comment is cut at the newline.
        assert!(lines[1].contains(&(4..8, Kind::Comment)));
        assert!(lines[2].contains(&(0..5, Kind::Comment)));
        let line2 = src.lines().nth(2).unwrap();
        assert!(lines[2].iter().any(|(r, k)| *k == Kind::String && &line2[r.clone()] == "\"hi\""));
    }
}
