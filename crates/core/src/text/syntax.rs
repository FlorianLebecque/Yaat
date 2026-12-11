//! Syntax colors from tree-sitter (Stele: project/yaat/architecture/v1-scope).
//! A language server can later refine these with semantic tokens; tree-sitter
//! stays the base because it is local, instant and works without a server.
//!
//! A file can hold other languages: the HTML around PHP, the script and style
//! inside HTML or a Vue component. Each grammar's injection query names them,
//! and [`injected`] finds their configuration; only the injected ranges are
//! parsed again in that language.

use std::{ops::Range, path::Path, sync::OnceLock};

use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

mod associations;
pub use associations::Associations;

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
    // Markdown's.
    ("text.title", Kind::Keyword),
    ("text.literal", Kind::String),
    ("text.reference", Kind::Function),
    ("text.uri", Kind::Label),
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
    Vue,
    Markdown,
    Latex,
    Qml,
}

impl Language {
    pub const ALL: [Self; 23] = [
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
        Self::Vue,
        Self::Markdown,
        Self::Latex,
        Self::Qml,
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
            Self::Vue => "vue",
            Self::Markdown => "markdown",
            Self::Latex => "latex",
            Self::Qml => "qml",
        }
    }

    /// What starts a line comment (Ctrl /). None where only block comments exist.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Rust | Self::JavaScript | Self::TypeScript | Self::Tsx | Self::C | Self::Cpp | Self::Go | Self::CSharp | Self::Php | Self::Qml => Some("//"),
            Self::Python | Self::Bash | Self::Toml | Self::Yaml | Self::Cmake => Some("#"),
            Self::Sql => Some("--"),
            Self::Latex => Some("%"),
            Self::Json | Self::Xml | Self::Html | Self::Css | Self::Vue | Self::Markdown => None,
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
            "vue" => Self::Vue,
            "md" | "markdown" | "mdx" => Self::Markdown,
            "tex" | "latex" | "ltx" | "sty" | "cls" => Self::Latex,
            "qml" => Self::Qml,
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
            Self::Vue => tree_sitter_vue_next::LANGUAGE.into(),
            // Blocks only: each block's inline text is injected (`markdown_inline`).
            Self::Markdown => tree_sitter_md::LANGUAGE.into(),
            // latex-lsp's grammar, the one editors use; published by Codebook.
            Self::Latex => codebook_tree_sitter_latex::LANGUAGE.into(),
            Self::Qml => tree_sitter_qmljs::LANGUAGE.into(),
        }
    }

    fn build(self) -> Option<HighlightConfiguration> {
        use tree_sitter_javascript as js;
        let join = |a: &str, b: &str| format!("{a}\n{b}");
        let (highlights, injections, locals): (String, String, &str) = match self {
            Self::Rust => (tree_sitter_rust::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Python => (tree_sitter_python::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            // Tagged templates (html`…`, css`…`, sql`…`) in their language.
            Self::JavaScript => (
                join(js::HIGHLIGHT_QUERY, js::JSX_HIGHLIGHT_QUERY),
                js::INJECTIONS_QUERY.into(),
                js::LOCALS_QUERY,
            ),
            // The TypeScript queries only add to the JavaScript ones.
            Self::TypeScript => (
                join(tree_sitter_typescript::HIGHLIGHTS_QUERY, js::HIGHLIGHT_QUERY),
                js::INJECTIONS_QUERY.into(),
                tree_sitter_typescript::LOCALS_QUERY,
            ),
            Self::Tsx => (
                format!(
                    "{}\n{}\n{}",
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    js::JSX_HIGHLIGHT_QUERY,
                    js::HIGHLIGHT_QUERY
                ),
                js::INJECTIONS_QUERY.into(),
                tree_sitter_typescript::LOCALS_QUERY,
            ),
            Self::Json => (tree_sitter_json::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Toml => (tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::C => (tree_sitter_c::HIGHLIGHT_QUERY.into(), String::new(), ""),
            // The C++ query only adds to the C one.
            Self::Cpp => (join(tree_sitter_cpp::HIGHLIGHT_QUERY, tree_sitter_c::HIGHLIGHT_QUERY), String::new(), ""),
            Self::Go => (tree_sitter_go::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Bash => (tree_sitter_bash::HIGHLIGHT_QUERY.into(), String::new(), ""),
            Self::CSharp => (tree_sitter_c_sharp::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            // PHP in an HTML page: the page is injected (heredocs too, by their label).
            Self::Php => (
                tree_sitter_php::HIGHLIGHTS_QUERY.into(),
                join(tree_sitter_php::INJECTIONS_QUERY, include_str!("syntax/queries/php-injections.scm")),
                "",
            ),
            Self::Yaml => (tree_sitter_yaml::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Xml => (tree_sitter_xml::XML_HIGHLIGHT_QUERY.into(), String::new(), ""),
            // <script> as JavaScript, <style> as CSS.
            Self::Html => (tree_sitter_html::HIGHLIGHTS_QUERY.into(), tree_sitter_html::INJECTIONS_QUERY.into(), ""),
            Self::Css => (tree_sitter_css::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Cmake => (tree_sitter_cmake::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Sql => (tree_sitter_sequel::HIGHLIGHTS_QUERY.into(), String::new(), ""),
            Self::Vue => (
                include_str!("syntax/queries/vue-highlights.scm").into(),
                include_str!("syntax/queries/vue-injections.scm").into(),
                "",
            ),
            // Headings, lists, quotes and fences; their text comes from the
            // inline grammar, a fence's code from the language it names.
            Self::Markdown => (
                markdown_block_highlights(),
                include_str!("syntax/queries/markdown-injections.scm").into(),
                "",
            ),
            Self::Latex => (
                include_str!("syntax/queries/latex-highlights.scm").into(),
                include_str!("syntax/queries/latex-injections.scm").into(),
                "",
            ),
            // QML's grammar extends TypeScript's: its query only adds the QML
            // parts, and comes last, as the last pattern to capture a node wins.
            Self::Qml => (
                format!(
                    "{}\n{}\n{}",
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    js::HIGHLIGHT_QUERY,
                    tree_sitter_qmljs::HIGHLIGHTS_QUERY,
                ),
                js::INJECTIONS_QUERY.into(),
                tree_sitter_qmljs::LOCALS_QUERY,
            ),
        };
        configure(self.grammar(), self.id(), &highlights, &injections, locals)
    }
}

/// A highlight configuration naming our captures, `None` (and a message) when
/// a query does not fit its grammar.
fn configure(
    grammar: tree_sitter::Language,
    name: &str,
    highlights: &str,
    injections: &str,
    locals: &str,
) -> Option<HighlightConfiguration> {
    let mut config = HighlightConfiguration::new(grammar, name, highlights, injections, locals)
        .inspect_err(|e| eprintln!("yaat: {name} highlight query: {e}"))
        .ok()?;
    let names: Vec<&str> = CAPTURES.iter().map(|(name, _)| *name).collect();
    config.configure(&names);
    Some(config)
}

/// Markdown's block query without coloring a fence as a whole: a host's color
/// stays under the code injected into it, so a fence's code would be a string
/// wherever its own language colors nothing. (`@none` cannot clear it: when a
/// host capture and an injected one start at the same byte, the injected one
/// comes first and ends up under it.)
fn markdown_block_highlights() -> String {
    let query = tree_sitter_md::HIGHLIGHT_QUERY_BLOCK;
    let fence = "  (fenced_code_block)\n";
    debug_assert!(query.contains(fence), "tree-sitter-md's block query changed");
    query.replacen(fence, "", 1)
}

/// Markdown's inline grammar (emphasis, code spans, links), which only ever
/// comes injected into the block grammar's paragraphs and headings.
fn markdown_inline() -> Option<&'static HighlightConfiguration> {
    static CONFIG: OnceLock<Option<HighlightConfiguration>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            configure(
                tree_sitter_md::INLINE_LANGUAGE.into(),
                "markdown_inline",
                tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
                tree_sitter_md::INJECTION_QUERY_INLINE,
                "",
            )
        })
        .as_ref()
}

/// The configuration for a language another one injects, by the name its
/// injection query gives: a language name or extension (`javascript`, `css`,
/// a heredoc's `HTML`), or a whole start tag (`<script setup lang="ts">`,
/// from the Vue query), read for its `lang`.
fn injected(name: &str) -> Option<&'static HighlightConfiguration> {
    if name == "markdown_inline" {
        return markdown_inline();
    }
    let language = match name.strip_prefix('<') {
        Some(tag) => tag_language(tag),
        None => Language::for_name(name),
    };
    language?.config()
}

/// The language of a `<script>` or `<style>` block from its start tag (without
/// its `<`): its `lang` attribute, else JavaScript or CSS.
fn tag_language(tag: &str) -> Option<Language> {
    let lang = tag.split_once("lang=").map(|(_, rest)| {
        let rest = rest.trim_start_matches(['"', '\'']);
        &rest[..rest.find(['"', '\'', ' ', '>']).unwrap_or(rest.len())]
    });
    match lang {
        // Close enough for the colors: nesting aside, these read as CSS.
        Some("scss" | "less" | "postcss") => Some(Language::Css),
        Some(lang) => Language::for_name(lang),
        None if tag.starts_with("style") => Some(Language::Css),
        None => Some(Language::JavaScript),
    }
}

/// Colors `source` line by line, with the languages it injects. Returns one
/// entry per line of `source` (split on `\n`), or `None` when the language's
/// grammar fails to load or the parse fails.
pub fn highlight(language: Language, source: &str) -> Option<Vec<LineSpans>> {
    let config = language.config()?;
    let mut highlighter = Highlighter::new();
    let events = highlighter.highlight(config, source.as_bytes(), None, None, |name| injected(name)).ok()?;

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
            (Language::Vue, "<template><a href=\"x\"></a></template>"),
            (Language::Markdown, "# hi"),
            (Language::Latex, "\\section{Hi} % hi"),
            (Language::Qml, "Item { width: 10 } // hi"),
        ] {
            let lines = highlight(lang, src).unwrap();
            assert!(!lines[0].is_empty(), "{lang:?} colored nothing");
        }
    }

    /// The kinds colored on `line` of `src`, with the text each covers.
    fn colored(lang: Language, src: &str, line: usize) -> Vec<(String, Kind)> {
        let text = src.split('\n').nth(line).unwrap();
        highlight(lang, src).unwrap()[line].iter().map(|(r, k)| (text[r.clone()].to_string(), *k)).collect()
    }

    #[test]
    fn html_colors_its_script_and_style() {
        let src = "<script>let x = 1;</script>\n<style>a { color: red; }</style>";
        assert!(colored(Language::Html, src, 0).contains(&("let".into(), Kind::Keyword)));
        assert!(colored(Language::Html, src, 0).contains(&("1".into(), Kind::Number)));
        assert!(colored(Language::Html, src, 1).contains(&("color".into(), Kind::Property)));
    }

    #[test]
    fn php_colors_the_page_around_it() {
        let src = "<p class=\"a\">\n<?php echo \"x\"; ?>\n</p>\n<script>let y;</script>";
        assert!(colored(Language::Php, src, 0).contains(&("p".into(), Kind::Tag)));
        let php = colored(Language::Php, src, 1);
        assert!(php.contains(&("echo".into(), Kind::Keyword)) && php.contains(&("x".into(), Kind::String)), "{php:?}");
        assert!(colored(Language::Php, src, 2).contains(&("p".into(), Kind::Tag)));
        // Nested: the page's script, in the page around the PHP.
        assert!(colored(Language::Php, src, 3).contains(&("let".into(), Kind::Keyword)));
    }

    #[test]
    fn vue_colors_each_block_in_its_language() {
        let src = "<template>\n  <p :title=\"msg\">{{ count + 1 }}</p>\n</template>\n\
                   <script setup lang=\"ts\">\nconst n: number = 1\n</script>\n\
                   <style scoped>\na { color: red; }\n</style>";
        let template = colored(Language::Vue, src, 1);
        assert!(template.contains(&("p".into(), Kind::Tag)));
        assert!(template.contains(&("1".into(), Kind::Number)), "{template:?}");
        // Code in {{ }} keeps the default color where TypeScript sets none.
        assert!(!template.iter().any(|(t, _)| t.contains("count")), "{template:?}");
        let script = colored(Language::Vue, src, 4);
        assert!(script.contains(&("const".into(), Kind::Keyword)));
        assert!(script.contains(&("number".into(), Kind::Type)), "{script:?}");
        assert!(colored(Language::Vue, src, 7).contains(&("color".into(), Kind::Property)));
    }

    #[test]
    fn markdown_colors_blocks_inline_text_and_fences() {
        let src = "# Title\n\nSome `code` and a [link](http://x).\n\n```rust\nfn main() {}\n```\n";
        assert!(colored(Language::Markdown, src, 0).contains(&("Title".into(), Kind::Keyword)));
        let para = colored(Language::Markdown, src, 2);
        assert!(para.contains(&("code".into(), Kind::String)), "{para:?}");
        assert!(para.contains(&("link".into(), Kind::Function)), "{para:?}");
        assert!(para.contains(&("http://x".into(), Kind::Label)), "{para:?}");
        let code = colored(Language::Markdown, src, 5);
        assert!(code.contains(&("fn".into(), Kind::Keyword)), "{code:?}");
        // The fence's code is not a string where Rust colors nothing.
        assert!(!code.iter().any(|(t, k)| t.contains("main") && *k == Kind::String), "{code:?}");
    }

    #[test]
    fn markdown_folds_by_section() {
        let src = "# A\ntext\n## B\nmore\n# C\n";
        assert_eq!(shown(Language::Markdown, src), vec![(0, 1..4, 0), (2, 3..4, 0)]);
    }

    #[test]
    fn latex_colors_commands_environments_and_math() {
        let src = "\\section{Intro}\n\\begin{itemize} \\item $x^2$ \\textbf{b} \\label{l} \\end{itemize}\n\\begin{minted}{python}\ndef f(): pass\n\\end{minted}";
        let head = colored(Language::Latex, src, 0);
        assert!(head.contains(&("\\section".into(), Kind::Keyword)), "{head:?}");
        assert!(head.contains(&("Intro".into(), Kind::Keyword)), "{head:?}");
        let body = colored(Language::Latex, src, 1);
        assert!(body.contains(&("itemize".into(), Kind::Type)), "{body:?}");
        assert!(body.contains(&("\\textbf".into(), Kind::Function)), "{body:?}");
        assert!(body.contains(&("l".into(), Kind::Label)), "{body:?}");
        assert!(body.iter().any(|(t, k)| t.contains('x') && *k == Kind::String), "{body:?}");
        // minted's code in the language it names.
        let code = colored(Language::Latex, src, 3);
        assert!(code.contains(&("def".into(), Kind::Keyword)), "{code:?}");
        let def = colored(Language::Latex, "\\newcommand{\\R}{\\mathbb{R}}", 0);
        assert!(def.contains(&("\\newcommand".into(), Kind::Keyword)), "{def:?}");
        assert!(def.contains(&("\\R".into(), Kind::Macro)), "{def:?}");
        assert!(def.contains(&("\\mathbb".into(), Kind::Function)), "{def:?}");
    }

    #[test]
    fn qml_colors_objects_and_their_script() {
        let src = "import QtQuick\nRectangle {\n    width: 10\n    function f() { return \"s\" }\n}";
        assert!(colored(Language::Qml, src, 0).contains(&("import".into(), Kind::Keyword)));
        assert!(colored(Language::Qml, src, 1).contains(&("Rectangle".into(), Kind::Constructor)));
        let width = colored(Language::Qml, src, 2);
        assert!(width.contains(&("width".into(), Kind::Property)), "{width:?}");
        assert!(width.contains(&("10".into(), Kind::Number)), "{width:?}");
        let script = colored(Language::Qml, src, 3);
        assert!(script.contains(&("function".into(), Kind::Keyword)), "{script:?}");
    }

    #[test]
    fn block_languages_come_from_the_start_tag() {
        assert_eq!(tag_language("script setup lang=\"ts\">"), Some(Language::TypeScript));
        assert_eq!(tag_language("script lang='tsx'>"), Some(Language::Tsx));
        assert_eq!(tag_language("script>"), Some(Language::JavaScript));
        assert_eq!(tag_language("style scoped>"), Some(Language::Css));
        assert_eq!(tag_language("style lang=\"scss\">"), Some(Language::Css));
        assert_eq!(tag_language("template lang=\"pug\">"), None);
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
