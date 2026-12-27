; What the outline lists beside the definitions of the tags query.

(enum_declaration
  name: (name) @name) @definition.enum

(enum_case
  name: (name) @name) @definition.constant

(const_declaration
  (const_element
    .
    (name) @name)) @definition.constant

(property_declaration
  (property_element
    name: (variable_name
      (name) @name))) @definition.field
