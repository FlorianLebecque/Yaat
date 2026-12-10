; Vue single-file components: the HTML around the blocks, and Vue's own
; template syntax. Written for Yaat; the grammar crate ships no query.

(tag_name) @tag
(erroneous_end_tag_name) @tag
(doctype) @constant
(attribute_name) @attribute
; Only plain attributes: a directive's value is code, colored by its injection.
(attribute (quoted_attribute_value) @string)
(comment) @comment

[
  "<"
  ">"
  "</"
  "/>"
] @punctuation.bracket

[
  "{{"
  "}}"
] @punctuation.special

; v-if, v-for, and the shorthands' targets.
(directive_name) @keyword
(directive_value) @attribute
(dynamic_directive_inner_value) @variable.parameter
(directive_modifier) @function

[
  ":"
  "."
  "@"
  "#"
  "["
  "]"
] @punctuation.delimiter

; Code inside {{ }} and directive values keeps the default color where the
; injected TypeScript leaves it.
(interpolation (raw_text) @none)
(directive_attribute (quoted_attribute_value) @none)
