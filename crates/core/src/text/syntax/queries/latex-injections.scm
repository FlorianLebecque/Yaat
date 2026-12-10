; \begin{minted}{python} … \end{minted}: the code in the language it names.
; The always-true #match? makes the query engine finish the match before it
; yields the language: the grammar makes the rest of the pattern certain, so
; it would otherwise hand tree-sitter-highlight a match without its content,
; which drops the injection.
((minted_environment
  (begin language: (curly_group_text (text) @injection.language))
  (source_code) @injection.content)
  (#match? @injection.content "")
  (#set! injection.include-children))

((pycode_environment
  (source_code) @injection.content)
  (#set! injection.language "python")
  (#set! injection.include-children))
