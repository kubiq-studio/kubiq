; Functions as definitions, for the outline and the same-file fallback of `resolve_local`.
;
; `tree-sitter-bash` ships no tags query. A shell script names one kind of thing worth listing: its
; functions, in both the `name() { }` and the `function name { }` forms.

(function_definition
  name: (word) @name) @definition.function
