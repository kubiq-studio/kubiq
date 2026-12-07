; Vendored from nvim-treesitter:
;   https://github.com/nvim-treesitter/nvim-treesitter/blob/cf12346a3414fa1b06af75c79faebe7f76df080a/queries/c_sharp/locals.scm
; Commit cf12346a3414fa1b06af75c79faebe7f76df080a. License Apache-2.0, see ../NOTICE.
; Changes: upstream makes only `block` a scope, so the parameters of every method in a file share
; one scope. The last pattern, marked "Kubiq", adds the declarations that hold parameters and loop
; variables. Upstream also misses the bare parameter of `qq => qq`, which the grammar writes as an
; `implicit_parameter`. A second pattern marked "Kubiq" defines it. (`tree-sitter-c-sharp` declares a `LOCALS_QUERY`, but its 0.23.5 package does not
; include the file, so the constant is not compiled in.)

; Definitions
(variable_declarator
  .
  (identifier) @local.definition.var)

(variable_declarator
  (tuple_pattern
    (identifier) @local.definition.var))

(declaration_expression
  name: (identifier) @local.definition.var)

(foreach_statement
  left: (identifier) @local.definition.var)

(foreach_statement
  left: (tuple_pattern
    (identifier) @local.definition.var))

(parameter
  (identifier) @local.definition.parameter)

; Kubiq: `qq => qq`. The parameter is one leaf node, not an identifier.
(lambda_expression
  parameters: (implicit_parameter) @local.definition.parameter)

(method_declaration
  name: (identifier) @local.definition.method)

(local_function_statement
  name: (identifier) @local.definition.method)

(property_declaration
  name: (identifier) @local.definition)

(type_parameter
  (identifier) @local.definition.type)

(class_declaration
  name: (identifier) @local.definition)

; References
(identifier) @local.reference

; Scope
(block) @local.scope

; Kubiq: the scopes that hold parameters and loop variables outside a block.
[
  (method_declaration)
  (constructor_declaration)
  (local_function_statement)
  (lambda_expression)
  (anonymous_method_expression)
  (accessor_declaration)
  (for_statement)
  (foreach_statement)
  (catch_clause)
  (using_statement)
] @local.scope
