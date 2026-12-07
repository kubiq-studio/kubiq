; Headings as definitions, for the outline panel.
;
; `tree-sitter-md` ships no tags query of its own — every other grammar the outline uses carries
; one, so this is the single vendored gap-filler. It runs against the *block* grammar, where a
; heading's text is the `heading_content` field.
;
; The block grammar wraps each ATX heading and everything up to the next heading of the same or a
; higher level in a `section`, and nests the sections by level. The first pattern captures that
; section as the definition, so an `h2` nests under the `h1` before it and a heading's last line is
; its section's. The second pattern is for an ATX heading outside a section. A setext heading opens
; no section, so it is its own lines only.

(section
  .
  (atx_heading
    heading_content: (inline) @name)) @definition.heading

(atx_heading
  heading_content: (inline) @name) @definition.heading

(setext_heading
  heading_content: (paragraph) @name) @definition.heading
