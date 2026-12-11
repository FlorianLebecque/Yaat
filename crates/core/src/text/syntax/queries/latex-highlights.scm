; LaTeX, for latex-lsp's grammar (codebook-tree-sitter-latex), which ships no
; query. Written for Yaat. When several patterns capture a node, the last one
; wins (tree-sitter-highlight 0.27): the specific ones come after the
; catch-all `command:` one.

[
  (line_comment)
  (block_comment)
  (comment_environment)
] @comment

; The keyword of every command the grammar knows: \begin, \section, \cite…
(_ command: _ @keyword)

; Any other command, \textbf or \alpha.
(generic_command
  command: (command_name) @function)

; \newcommand{\name}: the command being defined.
(new_command_definition
  declaration: (curly_group_command_name (command_name) @function.macro))
(new_command_definition
  declaration: (command_name) @function.macro)
(let_command_definition) @function.macro

(begin name: (curly_group_text (text) @type))
(end name: (curly_group_text (text) @type))
(environment_definition name: (curly_group_text (text) @type))

; Headings.
[
  (part text: (curly_group (text) @text.title))
  (chapter text: (curly_group (text) @text.title))
  (section text: (curly_group (text) @text.title))
  (subsection text: (curly_group (text) @text.title))
  (subsubsection text: (curly_group (text) @text.title))
  (paragraph text: (curly_group (text) @text.title))
  (subparagraph text: (curly_group (text) @text.title))
  (title_declaration text: (curly_group (text) @text.title))
]

; Labels, references and citations.
(label_definition name: (curly_group_label (label) @label))
(label_reference names: (curly_group_label_list (label) @label))
(citation keys: (curly_group_text_list (text) @label))

; Files and links.
(curly_group_path (path) @string)
(curly_group_path_list (path) @string)
(curly_group_uri (uri) @text.uri)

(key_value_pair key: (text) @property)
(placeholder) @variable.parameter

; Math.
[
  (inline_formula)
  (displayed_equation)
] @string
(math_environment (text) @string)

[
  "$"
  "$$"
  "\\("
  "\\)"
  "\\["
  "\\]"
] @punctuation.special

[
  "{"
  "}"
  "["
  "]"
] @punctuation.bracket
