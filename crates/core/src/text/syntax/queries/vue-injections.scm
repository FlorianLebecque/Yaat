; The whole start tag stands for the language: `syntax::injected` reads its
; `lang` attribute, else JavaScript for <script> and CSS for <style>. One
; pattern per block, so a block never gets two layers.
(script_element
  (start_tag) @injection.language
  (raw_text) @injection.content)

(style_element
  (start_tag) @injection.language
  (raw_text) @injection.content)

((interpolation
  (raw_text) @injection.content)
  (#set! injection.language "typescript"))

((directive_attribute
  (quoted_attribute_value
    (attribute_value) @injection.content))
  (#set! injection.language "typescript"))
