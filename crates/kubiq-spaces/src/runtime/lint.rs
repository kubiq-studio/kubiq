//! What oxc knows about a file of a space without a run: each syntax error, the early errors of the
//! language, and a few faults of the logic.
//!
//! The rules are few, because a false warning costs more than one that is not there. Nothing here
//! runs code.

use std::collections::{BTreeMap, HashSet};

use oxc::allocator::Allocator;
use oxc::ast::AstKind;
use oxc::ast::ast::{Statement, UnaryOperator, VariableDeclarationKind};
use oxc::diagnostics::Severity as Weight;
use oxc::parser::Parser;
use oxc::semantic::{Semantic, SemanticBuilder, SymbolFlags, SymbolId};
use oxc::span::{GetSpan, Span};
use oxc::syntax::reference::ReferenceFlags;

use super::loader::{deep_fault, too_deep};
use super::transpile::{describe, place, source_type};
use crate::work::Severity;

/// The most that one file adds to a report.
const MOST: usize = 50;

/// Each global of the runtime of a space: the ones of QuickJS and of `sdk/v0/globals.ts`. A test in
/// `tests/runtime.rs` compares the list with a space that runs.
#[rustfmt::skip]
pub const GLOBALS: &[&str] = &[
    "AggregateError", "Array", "ArrayBuffer", "AsyncDisposableStack", "Atomics", "BigInt",
    "BigInt64Array", "BigUint64Array", "Boolean", "DOMException", "DataView", "Date",
    "DisposableStack", "Error", "EvalError", "FinalizationRegistry", "Float16Array", "Float32Array",
    "Float64Array", "Function", "Infinity", "Int16Array", "Int32Array", "Int8Array",
    "InternalError", "Iterator", "JSON", "Map", "Math", "NaN", "Number", "Object", "Promise",
    "Proxy", "RangeError", "ReferenceError", "Reflect", "RegExp", "Set", "SharedArrayBuffer",
    "String", "SuppressedError", "Symbol", "SyntaxError", "TextDecoder", "TextEncoder", "TypeError",
    "URIError", "URL", "URLSearchParams", "Uint16Array", "Uint32Array", "Uint8Array",
    "Uint8ClampedArray", "WeakMap", "WeakRef", "WeakSet", "atob", "btoa", "clearInterval",
    "clearTimeout", "console", "crypto", "decodeURI", "decodeURIComponent", "encodeURI",
    "encodeURIComponent", "escape", "eval", "globalThis", "isFinite", "isNaN", "parseFloat",
    "parseInt", "performance", "queueMicrotask", "reportError", "setInterval", "setTimeout",
    "structuredClone", "undefined", "unescape",
];

/// Names that authors know from a browser or from Node. A space has none of them.
const ELSEWHERE: &[&str] = &[
    "document",
    "window",
    "navigator",
    "location",
    "localStorage",
    "sessionStorage",
    "fetch",
    "XMLHttpRequest",
    "WebSocket",
    "alert",
    "requestAnimationFrame",
    "process",
    "require",
    "module",
    "Buffer",
    "__dirname",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub level: Severity,
    /// From 1.
    pub line: u32,
    pub col: u32,
    pub text: String,
}

/// Look at one script file. `logic` has the names that the `.d.ts` files of the space declare, and
/// `None` is for a file that may run somewhere else than in the runtime of a space: it gets the
/// errors of the language alone.
///
/// The parser goes on after an error where it can. The other rules need a file that parses.
pub fn scan(name: &str, source: &str, logic: Option<&HashSet<String>>) -> Vec<Found> {
    if too_deep(source) {
        return vec![Found {
            level: Severity::Error,
            line: 0,
            col: 0,
            text: deep_fault(name),
        }];
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type(name)).parse();
    let errors = |list: &[oxc::diagnostics::OxcDiagnostic]| -> Vec<Found> {
        let errors = list.iter().filter(|d| d.severity == Weight::Error);
        let found = errors.map(|d| describe(source, d)).map(|e| Found {
            level: Severity::Error,
            line: e.line,
            col: e.col,
            text: e.message,
        });
        found.take(MOST).collect()
    };
    let broken = errors(&parsed.diagnostics);
    if !broken.is_empty() {
        return broken;
    }
    let built = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .with_build_nodes(true)
        .build(&parsed.program);
    let mut found = errors(&built.diagnostics);
    if let Some(ambient) = logic {
        let look = Look {
            source,
            semantic: &built.semantic,
            found: BTreeMap::new(),
        };
        let more = look.run(ambient);
        // One place has one error.
        let new = |f: &Found| !found.iter().any(|e| (e.line, e.col) == (f.line, f.col));
        let more: Vec<_> = more.into_iter().filter(new).collect();
        found.extend(more);
    }
    found.sort_by_key(|f| (f.level == Severity::Warning, f.line, f.col));
    found.truncate(MOST);
    found
}

/// The names that a `.d.ts` file declares for each file of the space.
pub fn ambient(name: &str, source: &str) -> Vec<String> {
    if too_deep(source) {
        return Vec::new();
    }
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type(name)).parse();
    let built = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    let scoping = built.semantic.scoping();
    let mut names = declared_global(&built.semantic);
    if !parsed.module_record.has_module_syntax {
        let root = scoping.get_bindings(scoping.root_scope_id()).values();
        names.extend(root.map(|id| scoping.symbol_name(*id).to_string()));
    }
    names
}

/// The names in the blocks `declare global`.
fn declared_global(semantic: &Semantic) -> Vec<String> {
    let scoping = semantic.scoping();
    let inside = scoping.iter_bindings().filter(|(scope, _)| {
        let node = scoping.get_node_id(*scope);
        matches!(semantic.nodes().kind(node), AstKind::TSGlobalDeclaration(_))
    });
    inside
        .flat_map(|(_, names)| names.values())
        .map(|id| scoping.symbol_name(*id).to_string())
        .collect()
}

/// Is this file only types?
pub fn only_types(name: &str) -> bool {
    [".d.ts", ".d.mts"].iter().any(|end| name.ends_with(end))
}

struct Look<'s, 'a> {
    source: &'s str,
    semantic: &'s Semantic<'a>,
    /// By the place in the file.
    found: BTreeMap<u32, (Severity, String)>,
}

impl Look<'_, '_> {
    fn run(mut self, ambient: &HashSet<String>) -> Vec<Found> {
        self.undeclared(ambient);
        self.symbols();
        self.unreachable();
        let source = self.source;
        // A place costs a walk through the file, so the rest is cut first.
        let mut all: Vec<_> = self.found.into_iter().collect();
        all.sort_by_key(|(at, (level, _))| (*level == Severity::Warning, *at));
        all.truncate(MOST);
        let all = all.into_iter();
        all.map(|(at, (level, text))| {
            let (line, col) = place(source, at as usize);
            Found {
                level,
                line,
                col,
                text,
            }
        })
        .collect()
    }

    fn say(&mut self, span: Span, level: Severity, text: String) {
        self.found.entry(span.start).or_insert((level, text));
    }

    /// A name that the file, the space and the runtime do not have. The first use of each.
    fn undeclared(&mut self, ambient: &HashSet<String>) {
        let (scoping, nodes) = (self.semantic.scoping(), self.semantic.nodes());
        let own: HashSet<String> = declared_global(self.semantic).into_iter().collect();
        let through = self.source.split("globalThis.").skip(1);
        let through: HashSet<&str> = through
            .map(|rest| {
                let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
                &rest[..end.unwrap_or(rest.len())]
            })
            .collect();
        let mut new = Vec::new();
        for (name, uses) in scoping.root_unresolved_references() {
            let name = name.as_str();
            // `arguments` is a name of each function.
            if name == "arguments"
                || GLOBALS.contains(&name)
                || ambient.contains(name)
                || own.contains(name)
                || through.contains(name)
            {
                continue;
            }
            let uses = uses.iter().map(|id| scoping.get_reference(*id));
            let uses: Vec<_> = uses
                .filter(|r| r.flags().intersects(ReferenceFlags::Value))
                .collect();
            // Code that looks for the name first knows that it can be missing.
            let asks = uses.iter().any(|r| {
                matches!(nodes.parent_kind(r.node_id()), AstKind::UnaryExpression(u) if u.operator == UnaryOperator::Typeof)
            });
            let first = uses.iter().map(|r| self.semantic.reference_span(r));
            if let Some(span) = first.min_by_key(|s| s.start).filter(|_| !asks) {
                let why = match ELSEWHERE.contains(&name) {
                    true => " A space has no DOM and no Node: use the module `kubiq`.",
                    false => "",
                };
                new.push((span, format!("`{name}` is not declared.{why}")));
            }
        }
        for (span, text) in new {
            self.say(span, Severity::Warning, text);
        }
    }

    fn symbols(&mut self) {
        let scoping = self.semantic.scoping();
        // A direct `eval` can use each name.
        let evals = scoping
            .root_unresolved_references()
            .keys()
            .any(|n| n.as_str() == "eval");
        for id in scoping.symbol_ids() {
            let (name, flags) = (scoping.symbol_name(id), scoping.symbol_flags(id));
            if flags.is_ambient() {
                continue;
            }
            let import = flags.is_import();
            if import || flags.is_const_variable() {
                let what = match import {
                    true => "an import",
                    false => "a constant",
                };
                for write in scoping.get_resolved_references(id).filter(|r| r.is_write()) {
                    let span = self.semantic.reference_span(write);
                    let text = format!("`{name}` is {what}, and nothing can assign to it.");
                    self.say(span, Severity::Error, text);
                }
            }
            if !evals
                && !name.starts_with('_')
                && scoping.symbol_is_unused(id)
                && self.counts(id, flags)
            {
                let what = match import || flags.is_type_import() {
                    true => "The import ",
                    false => "",
                };
                let text = format!("{what}`{name}` is not used.");
                self.say(scoping.symbol_span(id), Severity::Warning, text);
            }
        }
    }

    /// Is it a symbol that has no reason to be there when nothing uses it? A parameter, a part of a
    /// pattern and the variable of a `for` can have one, and an export has its use elsewhere.
    fn counts(&self, id: SymbolId, flags: SymbolFlags) -> bool {
        let nodes = self.semantic.nodes();
        let at = self.semantic.scoping().symbol_declaration(id);
        // A type of something that is elsewhere.
        if nodes.ancestor_kinds(at).any(|kind| {
            matches!(
                kind,
                AstKind::TSGlobalDeclaration(_) | AstKind::TSExternalModuleDeclaration(_)
            )
        }) {
            return false;
        }
        let exported = |node| {
            matches!(
                nodes.parent_kind(node),
                AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
            )
        };
        match nodes.kind(at) {
            AstKind::ImportSpecifier(_)
            | AstKind::ImportDefaultSpecifier(_)
            | AstKind::ImportNamespaceSpecifier(_) => true,
            AstKind::Function(f) => f.is_declaration() && f.body.is_some() && !exported(at),
            AstKind::Class(c) => c.is_declaration() && !exported(at),
            AstKind::VariableDeclarator(one) => {
                let list = nodes.parent_id(at);
                let AstKind::VariableDeclaration(all) = nodes.kind(list) else {
                    return false;
                };
                flags.is_variable()
                    && one.id.is_binding_identifier()
                    && !matches!(
                        all.kind,
                        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
                    )
                    && !exported(list)
                    && !matches!(
                        nodes.parent_kind(list),
                        AstKind::ForInStatement(_) | AstKind::ForOfStatement(_)
                    )
            }
            _ => false,
        }
    }

    /// A statement after one that always leaves its list.
    fn unreachable(&mut self) {
        let mut new = Vec::new();
        for node in self.semantic.nodes().iter() {
            let list: &[Statement] = match node.kind() {
                AstKind::BlockStatement(b) => &b.body,
                AstKind::FunctionBody(b) => &b.statements,
                AstKind::StaticBlock(b) => &b.body,
                AstKind::SwitchCase(c) => &c.consequent,
                AstKind::Program(p) => &p.body,
                _ => continue,
            };
            let leaves = |s: &Statement| {
                matches!(
                    s,
                    Statement::ReturnStatement(_)
                        | Statement::ThrowStatement(_)
                        | Statement::BreakStatement(_)
                        | Statement::ContinueStatement(_)
                )
            };
            let after = list.iter().skip_while(|s| !leaves(s)).skip(1);
            // A declaration runs nowhere, and a `break` after a `return` is a habit.
            new.extend(after.clone().find(|s| runs(s)).map(|s| s.span()));
        }
        for span in new {
            self.say(span, Severity::Warning, "This code never runs.".into());
        }
    }
}

fn runs(statement: &Statement) -> bool {
    match statement {
        Statement::BreakStatement(_) | Statement::EmptyStatement(_) => false,
        Statement::VariableDeclaration(list) => list.declarations.iter().any(|d| d.init.is_some()),
        Statement::FunctionDeclaration(_) => false,
        other => !other.is_typescript_syntax(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, source: &str) -> Vec<(Severity, u32, String)> {
        let all = scan(name, source, Some(&HashSet::new()));
        all.into_iter().map(|f| (f.level, f.line, f.text)).collect()
    }

    fn clean(source: &str) {
        assert_eq!(found("src/a.tsx", source), [], "{source}");
    }

    #[test]
    fn each_error_of_a_file_is_found() {
        let all = found(
            "src/a.ts",
            "const a = 1;\nconst a = 2;\nbreak;\nlet b = 1; let b = 2;\n",
        );
        let errors: Vec<_> = all.iter().filter(|f| f.0 == Severity::Error).collect();
        assert_eq!(
            errors.iter().map(|f| f.1).collect::<Vec<_>>(),
            [2, 3, 4],
            "{all:?}"
        );
    }

    #[test]
    fn logic() {
        use Severity::{Error, Warning};
        let all = found(
            "src/a.ts",
            "import { x, y } from \"./b\";\nconst c = 1;\nc = 2;\ny = 3;\nconsle.log(1);\n\
             function f() {\n  return 1;\n  f();\n}\nlet unused = 1;\nfetch(\"x\");\n",
        );
        let of = |level, line| {
            let one = all.iter().find(|f| f.0 == level && f.1 == line);
            one.map(|f| f.2.as_str()).unwrap_or_default()
        };
        assert_eq!(of(Warning, 1), "The import `x` is not used.");
        assert_eq!(
            of(Error, 3),
            "`c` is a constant, and nothing can assign to it."
        );
        assert_eq!(
            of(Error, 4),
            "`y` is an import, and nothing can assign to it."
        );
        assert_eq!(of(Warning, 5), "`consle` is not declared.");
        assert_eq!(of(Warning, 8), "This code never runs.");
        assert_eq!(of(Warning, 10), "`unused` is not used.");
        assert!(of(Warning, 11).starts_with("`fetch` is not declared. A space"));
        assert_eq!(all.len(), 7, "{all:?}");
    }

    #[test]
    fn what_can_have_a_reason_is_no_finding() {
        clean(
            "export function a() {}\nexport const b = 1;\nexport class C {}\nexport default a;\n",
        );
        clean("export default function a() {}");
        clean("const _later = 1;\nexport const f = (event: Event, n: number) => n;\n");
        clean("const { a, ...rest } = { a: 1, b: 2 };\nconsole.log(rest);\n");
        clean("for (const _ of [1]) {}\nfor (const k in {}) console.log(1);\n");
        clean("if (typeof window !== \"undefined\") window.close();\n");
        clean(
            "declare const here: string;\ndeclare global { var there: number }\nconsole.log(here, there);\nexport {};\n",
        );
        clean("import type { T } from \"./t\";\nexport const f = (t: T) => t;\n");
        clean("import { Row } from \"./t\";\nexport const f = () => <Row />;\n");
        clean(
            "export function f(n: number) {\n  switch (n) { case 1: return 1; break; default: return g(); }\n  function g() { return 2; }\n}\n",
        );
        clean("export function f() { return arguments.length + new Map().size; }\n");
        clean(
            "enum E { A }\nexport const e = E.A;\nnamespace N { export const q = 1; }\nexport const n = N.q;\n",
        );
        clean(
            "export function f(): number;\nexport function f(a?: number): number { return a ?? 1; }\n",
        );
    }

    #[test]
    fn a_file_of_types_declares_names() {
        assert_eq!(
            ambient("src/a.d.ts", "declare const here: string;"),
            ["here"]
        );
        let own = "export {};\ndeclare global { const there: string }\ndeclare const own: string;";
        assert_eq!(ambient("src/a.d.ts", own), ["there"]);
    }
}
