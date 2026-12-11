; The page around the PHP: every text node, parsed as one HTML document.
((text) @injection.content
  (#set! injection.language "html")
  (#set! injection.combined))
