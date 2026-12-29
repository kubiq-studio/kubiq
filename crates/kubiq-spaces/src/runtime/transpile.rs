//! The TypeScript front end: oxc turns one author file into the JavaScript QuickJS runs.
//!
//! It keeps a position map for each file, so an error names the line the author wrote.

pub use crate::paths::place;
use std::path::Path;

use oxc::allocator::Allocator;
use oxc::codegen::{Codegen, CodegenOptions};
use oxc::diagnostics::{OxcDiagnostic, Severity};
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::syntax::module_record::{ExportImportName, ImportImportName};
use oxc::transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};

/// One mapped point: a position in the output and the position in the source it came from.
/// All four numbers are zero-based.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Point {
    out_line: u32,
    out_col: u32,
    src_line: u32,
    src_col: u32,
}

/// The position map of one module. An empty map is the identity: the file ran as written.
#[derive(Clone, Debug, Default)]
pub struct Map {
    points: Vec<Point>,
}

impl Map {
    /// The points as plain numbers, four for each, for the way to another process.
    pub fn to_words(&self) -> Vec<u32> {
        self.points
            .iter()
            .flat_map(|p| [p.out_line, p.out_col, p.src_line, p.src_col])
            .collect()
    }

    /// The reverse of [`Map::to_words`]. The points are sorted again, so `lookup` holds for any input.
    pub fn from_words(words: &[u32]) -> Map {
        let mut points: Vec<Point> = words
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| Point {
                out_line: w[0],
                out_col: w[1],
                src_line: w[2],
                src_col: w[3],
            })
            .collect();
        points.sort();
        Map { points }
    }

    /// Map a one-based output position to a one-based source position.
    pub fn lookup(&self, line: u32, col: u32) -> (u32, u32) {
        if self.points.is_empty() || line == 0 {
            return (line, col);
        }
        let (l, c) = (line - 1, col.saturating_sub(1));
        let at = self
            .points
            .partition_point(|p| (p.out_line, p.out_col) <= (l, c));
        if at == 0 {
            return (line, col);
        }
        let p = self.points[at - 1];
        if p.out_line != l {
            // No token on this line before the column. The line's first token is the best answer.
            return match self.points.get(at) {
                Some(n) if n.out_line == l => (n.src_line + 1, n.src_col + 1),
                _ => (p.src_line + 1, p.src_col + 1),
            };
        }
        (p.src_line + 1, p.src_col + 1)
    }
}

#[derive(Debug)]
pub struct Output {
    pub code: String,
    pub map: Map,
    /// The specifiers of the static imports and re-exports, in source order.
    pub imports: Vec<String>,
}

/// A refusal of the parser or the transformer, with the position in the author's file.
#[derive(Debug, Clone)]
pub struct SyntaxError {
    pub message: String,
    pub line: u32,
    pub col: u32,
}

pub(super) fn describe(source: &str, error: &OxcDiagnostic) -> SyntaxError {
    let mut labels = error.labels.iter().map(|l| l.offset() as usize);
    // With two labels, the first is the declaration that is right, and the second the one after it.
    let offset = match error.message.ends_with("already been declared") {
        true => labels.max(),
        false => labels.next(),
    };
    let (line, col) = place(source, offset.unwrap_or(0));
    SyntaxError {
        message: error.message.to_string(),
        line,
        col,
    }
}

pub fn source_type(name: &str) -> SourceType {
    let ext = name.rsplit('.').next().unwrap_or("");
    let base = SourceType::default().with_module(true);
    match ext {
        "ts" | "mts" => base.with_typescript(true),
        "tsx" => base.with_typescript(true).with_jsx(true),
        "jsx" => base.with_jsx(true),
        _ => base,
    }
}

/// Compile one module. `name` is the bundle path, and its extension says what the file is.
pub fn module(name: &str, source: &str) -> Result<Output, SyntaxError> {
    compile(name, source, source_type(name))
}

/// Compile a console snippet. It is a script, because `eval` takes no `import`.
pub fn snippet(source: &str) -> Result<String, SyntaxError> {
    let kind = SourceType::default()
        .with_module(false)
        .with_typescript(true);
    compile("eval.ts", source, kind).map(|o| o.code)
}

fn compile(name: &str, source: &str, kind: SourceType) -> Result<Output, SyntaxError> {
    let allocator = Allocator::default();
    let mut parsed = Parser::new(&allocator, source, kind).parse();
    if let Some(first) = parsed
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        return Err(describe(source, first));
    }
    let mut imports: Vec<(u32, String)> = parsed
        .module_record
        .requested_modules
        .iter()
        .filter(|(_, uses)| uses.iter().any(|u| !u.is_type))
        .map(|(k, uses)| {
            (
                uses.iter().map(|u| u.span.start).min().unwrap_or(0),
                k.to_string(),
            )
        })
        .collect();
    imports.sort();
    let mut imports: Vec<String> = imports.into_iter().map(|(_, s)| s).collect();

    // `with_enum_eval` gives the transformer the folded enum values. It panics without them.
    let scoping = SemanticBuilder::new()
        .with_enum_eval(true)
        .build(&parsed.program)
        .semantic
        .into_scoping();
    let options = TransformOptions {
        jsx: JsxOptions {
            runtime: JsxRuntime::Automatic,
            import_source: Some("kubiq".into()),
            development: false,
            ..JsxOptions::enable()
        },
        ..TransformOptions::default()
    };
    let transformed = Transformer::new(&allocator, Path::new(name), &options)
        .build_with_scoping(scoping, &mut parsed.program);
    if let Some(first) = transformed
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        return Err(describe(source, first));
    }
    if kind.is_jsx() && !imports.iter().any(|i| i == "kubiq/jsx-runtime") {
        imports.push("kubiq/jsx-runtime".into());
    }

    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(name.into()),
            ..Default::default()
        })
        .with_source_text(source)
        .build(&parsed.program);
    let mut points: Vec<Point> = out
        .map
        .map(|m| {
            m.get_tokens()
                .map(|t| Point {
                    out_line: t.get_dst_line(),
                    out_col: t.get_dst_col(),
                    src_line: t.get_src_line(),
                    src_col: t.get_src_col(),
                })
                .collect()
        })
        .unwrap_or_default();
    points.sort();
    Ok(Output {
        code: out.code,
        map: Map { points },
        imports,
    })
}

/// The imports of a file that runs as written (`.js`, `.mjs`). A parse error is the caller's to
/// find at load: this answers with what it could read.
pub fn imports_of(name: &str, source: &str) -> Vec<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type(name)).parse();
    parsed
        .module_record
        .requested_modules
        .keys()
        .map(|k| k.to_string())
        .collect()
}

/// Give each import of a compiled module the name that `lead` answers. `None` keeps it as it is. The
/// second value has the new names. A module that `import()` loads is refused.
#[cfg(feature = "nsh")]
pub fn relink(
    name: &str,
    code: &str,
    lead: impl Fn(&str) -> Result<Option<String>, String>,
) -> Result<(String, Vec<String>), String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, SourceType::mjs()).parse();
    if let Some(first) = parsed
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        let e = describe(code, first);
        return Err(format!("{name}:{}:{}: {}", e.line, e.col, e.message));
    }
    let record = &parsed.module_record;
    if !record.dynamic_imports.is_empty() {
        return Err(format!(
            "{name}: a view cannot load a module with `import()`. Write an `import` at the top of the file."
        ));
    }
    let mut places = Vec::new();
    let mut names = Vec::new();
    for (spec, uses) in &record.requested_modules {
        if let Some(found) = lead(spec)? {
            places.extend(uses.iter().map(|u| (u.span, found.clone())));
            names.push(found);
        }
    }
    places.sort_by_key(|(span, _)| std::cmp::Reverse(span.start));
    let mut out = code.to_string();
    for (span, found) in places {
        let quoted = serde_json::Value::from(found).to_string();
        out.replace_range(span.start as usize..span.end as usize, &quoted);
    }
    names.sort();
    Ok((out, names))
}

/// Each name that a compiled module takes from another one, as `(module, name)`. A namespace import
/// names nothing.
pub fn names_of(name: &str, code: &str) -> Vec<(String, String)> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, source_type(name)).parse();
    let imports = parsed.module_record.import_entries.iter().filter_map(|e| {
        let used = match &e.import_name {
            ImportImportName::Name(n) => n.name.to_string(),
            ImportImportName::Default(_) => "default".into(),
            ImportImportName::NamespaceObject => return None,
        };
        Some((e.module_request.name.to_string(), used))
    });
    let exports = parsed
        .module_record
        .indirect_export_entries
        .iter()
        .filter_map(|e| match (&e.module_request, &e.import_name) {
            (Some(from), ExportImportName::Name(n)) => {
                Some((from.name.to_string(), n.name.to_string()))
            }
            _ => None,
        });
    imports.chain(exports).collect()
}

/// Where a file names the module `spec`, or takes the name `used` from it. `None` when the text does
/// not say it, as for the runtime of JSX.
pub fn place_of(name: &str, source: &str, spec: &str, used: Option<&str>) -> Option<(u32, u32)> {
    let allocator = Allocator::default();
    let record = Parser::new(&allocator, source, source_type(name))
        .parse()
        .module_record;
    let imports = record.import_entries.iter().filter_map(|e| {
        let (found, span) = match &e.import_name {
            ImportImportName::Name(n) => (n.name.as_str(), n.span),
            ImportImportName::Default(span) => ("default", *span),
            ImportImportName::NamespaceObject => return None,
        };
        (e.module_request.name == spec && Some(found) == used).then_some(span)
    });
    let exports = record.indirect_export_entries.iter().filter_map(|e| {
        let (Some(from), ExportImportName::Name(n)) = (&e.module_request, &e.import_name) else {
            return None;
        };
        (from.name == spec && Some(n.name.as_str()) == used).then_some(n.span)
    });
    let modules = record.requested_modules.iter();
    let modules = modules
        .filter(|(module, _)| module.as_str() == spec)
        .flat_map(|(_, uses)| uses.iter().map(|u| u.span));
    let span = imports.chain(exports).chain(modules).next()?;
    Some(place(source, span.start as usize))
}

/// The names that a compiled module exports.
#[cfg(test)]
pub fn exports_of(name: &str, code: &str) -> Vec<String> {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, code, source_type(name)).parse();
    let names = parsed.module_record.exported_bindings.keys();
    names.map(|n| n.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_types_and_maps_lines() {
        let src = "interface A { x: number }\n\n\nconst a: A = { x: 1 };\nthrow new Error('x');\n";
        let out = module("src/a.ts", src).unwrap();
        assert!(!out.code.contains("interface"));
        let line = out.code.lines().position(|l| l.contains("throw")).unwrap() as u32 + 1;
        assert_eq!(out.map.lookup(line, 1).0, 5);
    }

    #[test]
    fn jsx_uses_the_kubiq_runtime() {
        let out = module(
            "a.tsx",
            "export const a = <Row gap={1}><Text text=\"x\"/></Row>;",
        )
        .unwrap();
        assert!(out.code.contains("kubiq/jsx-runtime"), "{}", out.code);
        assert!(out.imports.contains(&"kubiq/jsx-runtime".to_string()));
    }

    #[test]
    fn a_syntax_error_names_the_position() {
        let e = module("a.ts", "const a = 1;\nconst b = ;\n").unwrap_err();
        assert_eq!(e.line, 2);
    }

    #[test]
    fn type_only_imports_are_not_imports() {
        let out = module(
            "a.ts",
            "import type { A } from './t';\nimport { b } from './b';\nb();",
        )
        .unwrap();
        assert_eq!(out.imports, vec!["./b".to_string()]);
    }
}
