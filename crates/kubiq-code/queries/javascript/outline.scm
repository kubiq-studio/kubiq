; What the outline lists beside the definitions of the tags query. The tags query leaves the
; constructor and the private methods out.

(method_definition
  name: [
    (property_identifier)
    (private_property_identifier)
  ] @name) @definition.method

(field_definition
  property: [
    (property_identifier)
    (private_property_identifier)
  ] @name) @definition.field
