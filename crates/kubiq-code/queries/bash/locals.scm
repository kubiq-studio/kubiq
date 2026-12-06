; Vendored from nvim-treesitter:
;   https://github.com/nvim-treesitter/nvim-treesitter/blob/cf12346a3414fa1b06af75c79faebe7f76df080a/queries/bash/locals.scm
; Commit cf12346a3414fa1b06af75c79faebe7f76df080a. License Apache-2.0, see ../NOTICE.
; Changes: none.

; Scopes
(function_definition) @local.scope

; Definitions
(variable_assignment
  name: (variable_name) @local.definition.var)

(function_definition
  name: (word) @local.definition.function)

; References
(variable_name) @local.reference

(word) @local.reference
