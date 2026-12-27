; What the outline lists beside the definitions of the tags query.

(class_definition
  body: (block
    (expression_statement
      (assignment
        left: (identifier) @name) @definition.field)))

; Every comparison at the top level. `outline.rs` keeps only the one that tests `__name__`.
(module
  (if_statement
    condition: (comparison_operator) @name) @definition.entry)
