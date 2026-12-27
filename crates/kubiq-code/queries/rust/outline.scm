; What the outline lists beside the definitions of the tags query.

(const_item
  name: (identifier) @name) @definition.constant

(static_item
  name: (identifier) @name) @definition.constant

(enum_variant
  name: (identifier) @name) @definition.constant

(struct_item
  body: (field_declaration_list
    (field_declaration
      name: (field_identifier) @name) @definition.field))

(union_item
  body: (field_declaration_list
    (field_declaration
      name: (field_identifier) @name) @definition.field))

; A method a trait declares without a body.
(function_signature_item
  name: (identifier) @name) @definition.method
