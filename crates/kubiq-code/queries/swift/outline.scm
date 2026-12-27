; What the outline lists beside the definitions of the tags query.
;
; The tags query gives a member the range of its whole class. These patterns give it its own.

; An extension names its type as a use of it, so the tags query leaves it out. Without it, the
; members of two extensions would be siblings.
(class_declaration
  name: (user_type) @name) @definition.class

(class_body
  (function_declaration
    name: (simple_identifier) @name) @definition.method)

(enum_class_body
  (function_declaration
    name: (simple_identifier) @name) @definition.method)

(protocol_function_declaration
  name: (simple_identifier) @name) @definition.method

(init_declaration
  "init" @name) @definition.constructor

(deinit_declaration
  "deinit" @name) @definition.method

(subscript_declaration
  .
  (parameter
    (simple_identifier) @name)) @definition.method

(property_declaration
  (pattern
    (simple_identifier) @name)) @definition.property

(protocol_property_declaration
  (pattern
    (simple_identifier) @name)) @definition.property

(enum_entry
  name: (simple_identifier) @name) @definition.constant
