//! Where an import leads. A module comes from the SDK, from the bundle or from `[libs]`, and from
//! nowhere else: no URL, no absolute path, no file outside the bundle.

use std::collections::{BTreeMap, HashMap};

use crate::api::{File, Line};
use crate::bundle::Bundle;
use crate::grants::sha256_hex;
use crate::manifest::{self, Manifest};
use crate::nsh::KIT;
use crate::paths;
use crate::runtime::transpile::{self, Map};

/// The prefix of an SDK module's name. No specifier a space writes resolves to one, except the
/// public names of its line.
pub const INTERNAL: &str = "kubiq:internal/";
/// The function the loader adds to the entry module, so the console can evaluate in its scope.
pub const EVAL_HOOK: &str = "__kubiq_eval__";
pub const EXTENSIONS: [&str; 6] = ["ts", "tsx", "js", "mjs", "jsx", "json"];
pub const MODULE_CAP: usize = 8 << 20;

pub struct Compiled {
    pub code: String,
    pub map: Map,
}

/// Compile the script modules of a line.
pub fn compile(scripts: &[File]) -> HashMap<&'static str, Compiled> {
    scripts
        .iter()
        .map(|(name, source)| {
            let out = transpile::module(name, source)
                .unwrap_or_else(|e| panic!("sdk/{name}:{}:{}: {}", e.line, e.col, e.message));
            (
                *name,
                Compiled {
                    code: out.code,
                    map: out.map,
                },
            )
        })
        .collect()
}

/// Compile a line now, outside of any step. In a step the time would count against the limit of
/// the first space that opens.
pub fn warm(line: &Line) {
    line.compiled();
}

fn extension(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map(|(_, e)| e).unwrap_or("")
}

/// Find the file an import names: as written, with an extension, as `.ts` for `.js`, or as the
/// `index` of a folder.
fn probe(bundle: &Bundle, path: &str) -> Option<String> {
    if bundle.is_file(path) {
        return Some(path.to_string());
    }
    if let Some(stem) = path.strip_suffix(".js") {
        for ext in ["ts", "tsx"] {
            let p = format!("{stem}.{ext}");
            if bundle.is_file(&p) {
                return Some(p);
            }
        }
    }
    for ext in EXTENSIONS {
        let p = format!("{path}.{ext}");
        if bundle.is_file(&p) {
            return Some(p);
        }
    }
    for ext in EXTENSIONS {
        let p = if path.is_empty() {
            format!("index.{ext}")
        } else {
            format!("{path}/index.{ext}")
        };
        if bundle.is_file(&p) {
            return Some(p);
        }
    }
    None
}

/// The name of the module that `spec` means when `base` imports it. An empty `base` is the host
/// itself, which asks for the entry by its bundle path.
pub fn resolve(
    bundle: &Bundle,
    manifest: &Manifest,
    line: &Line,
    base: &str,
    spec: &str,
) -> Result<String, String> {
    if base.starts_with(INTERNAL) {
        let name = spec.strip_prefix("./").unwrap_or(spec);
        let file = format!("{name}.ts");
        return match line.compiled().get_key_value(file.as_str()) {
            Some((k, _)) => Ok(format!("{INTERNAL}{k}")),
            None => Err(format!("Cannot find the SDK module `{spec}`.")),
        };
    }
    if let Some((_, file)) = line.modules.iter().find(|(name, _)| *name == spec) {
        return Ok(format!("{INTERNAL}{file}"));
    }
    if spec == KIT {
        return match (line.version.major, line.version.minor) >= (0, 8) {
            true => Ok(KIT.into()),
            false => Err(format!(
                "`{KIT}` needs API 0.8, and space.api is `{}`.",
                line.short()
            )),
        };
    }
    if spec.starts_with("kubiq:") || spec.starts_with("kubiq/") {
        return Err(format!(
            "`{spec}` is not a module of the space API. The modules are `kubiq`, `kubiq/a2ui` and `kubiq/jsx-runtime`."
        ));
    }
    if spec.contains("://") || spec.starts_with("node:") || spec.starts_with("data:") {
        return Err(format!(
            "Cannot import `{spec}`: only the files of the space and its `[libs]` can be imported."
        ));
    }
    if spec.starts_with('/') {
        return Err(format!(
            "Cannot import `{spec}`: write a path that is relative to the importing file."
        ));
    }
    let relative = spec.starts_with("./") || spec.starts_with("../") || spec == "." || spec == "..";
    let path = if base.is_empty() {
        paths::normalize(spec).ok_or_else(|| format!("`{spec}` leaves the space."))?
    } else if relative {
        paths::join(base, spec).ok_or_else(|| {
            format!("Cannot import `{spec}` from `{base}`: the path leaves the space.")
        })?
    } else {
        let Some(lib) = manifest.libs.get(spec) else {
            return Err(format!(
                "Cannot import `{spec}` from `{base}`: it is not in `[libs]` of space.toml. Add it with `node _tools/vendor-lib.mjs <space> {spec}`."
            ));
        };
        let path = paths::normalize(&lib.path)
            .ok_or_else(|| format!("libs.{spec}.path leaves the space."))?;
        if !bundle.is_file(&path) {
            return Err(format!(
                "The library `{spec}` names `{path}`, and that file is not in the space."
            ));
        }
        path
    };
    let found = probe(bundle, &path).ok_or_else(|| {
        if base.is_empty() {
            format!("Cannot find the module `{spec}`.")
        } else {
            format!("Cannot find `{spec}`, imported from `{base}`.")
        }
    })?;
    if !EXTENSIONS.contains(&extension(&found)) {
        return Err(format!(
            "Cannot import `{found}`: a module is a .ts, .tsx, .js, .mjs, .jsx or .json file."
        ));
    }
    Ok(found)
}

pub struct Loaded {
    pub code: String,
    pub map: Map,
    pub imports: Vec<String>,
}

/// The compiled SDK of one line, as a runtime holds it. A worker gets it from the host.
#[derive(Default)]
pub struct Sdk {
    /// What a space may import, and the file that answers.
    pub modules: Vec<(String, String)>,
    pub files: HashMap<String, Compiled>,
}

impl Sdk {
    /// Where an import leads when the SDK answers it. `None` is an import of a file of the space.
    pub fn resolve(&self, base: &str, spec: &str) -> Option<Result<String, String>> {
        if base.starts_with(INTERNAL) {
            let name = spec.strip_prefix("./").unwrap_or(spec);
            let file = format!("{name}.ts");
            return Some(match self.files.contains_key(&file) {
                true => Ok(format!("{INTERNAL}{file}")),
                false => Err(format!("Cannot find the SDK module `{spec}`.")),
            });
        }
        let (_, file) = self.modules.iter().find(|(name, _)| name == spec)?;
        Some(Ok(format!("{INTERNAL}{file}")))
    }
}

/// Read one module of the space by its resolved name, and check it. This half of a load runs in
/// the host. An SDK module is not a file of the space.
pub fn read(bundle: &Bundle, manifest: &Manifest, name: &str) -> Result<String, String> {
    if name.starts_with(INTERNAL) {
        return Err(format!("`{name}` is not a file of the space."));
    }
    // The compile of a view has the kit and does not read it here.
    if name == KIT {
        return Err(format!("Only an NSH view can import `{KIT}`."));
    }
    let bytes = bundle
        .read(name)
        .map_err(|e| format!("Cannot read `{name}`: {e}"))?;
    if bytes.len() > MODULE_CAP {
        return Err(format!("`{name}` is larger than {} MiB.", MODULE_CAP >> 20));
    }
    for (lib, entry) in &manifest.libs {
        if paths::normalize(&entry.path).as_deref() == Some(name)
            && let Some(want) = &entry.sha256
        {
            let got = sha256_hex(&bytes);
            if !got.eq_ignore_ascii_case(want) {
                return Err(format!(
                    "The library `{lib}` ({name}) does not match its sha256 in space.toml. The file has {got}."
                ));
            }
        }
    }
    let text = String::from_utf8(bytes).map_err(|_| format!("`{name}` is not UTF-8 text."))?;
    // The parser of JSON has a limit of its own.
    if !name.ends_with(".json") && too_deep(&text) {
        return Err(deep_fault(name));
    }
    Ok(text)
}

/// What is wrong with one file of a space, and where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub file: String,
    /// From 1. 0 when no line is to blame.
    pub line: u32,
    pub col: u32,
    pub text: String,
    /// The file does not parse, so its message is of no use without the place.
    pub syntax: bool,
}

impl Fault {
    fn of(file: &str, place: Option<(u32, u32)>, text: String) -> Fault {
        let (line, col) = place.unwrap_or_default();
        Fault {
            file: file.to_string(),
            line,
            col,
            text,
            syntax: false,
        }
    }
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        if self.syntax {
            write!(f, "{}:{}:{}: ", self.file, self.line, self.col)?;
        }
        f.write_str(&self.text)
    }
}

/// Turn the source of one module into what QuickJS runs. This half of a load needs no file.
pub fn build(name: &str, source: String) -> Result<Loaded, String> {
    compiled(name, source).map_err(|e| e.to_string())
}

fn compiled(name: &str, source: String) -> Result<Loaded, Fault> {
    let syntax = |place, text| Fault {
        syntax: true,
        ..Fault::of(name, Some(place), text)
    };
    match extension(name) {
        "json" => {
            serde_json::from_str::<serde_json::Value>(&source)
                .map_err(|e| syntax((e.line() as u32, e.column() as u32), e.to_string()))?;
            Ok(Loaded {
                code: format!("export default {source};"),
                map: Map::default(),
                imports: Vec::new(),
            })
        }
        "js" | "mjs" => {
            let imports = transpile::imports_of(name, &source);
            Ok(Loaded {
                code: source,
                map: Map::default(),
                imports,
            })
        }
        _ => {
            let out =
                transpile::module(name, &source).map_err(|e| syntax((e.line, e.col), e.message))?;
            Ok(Loaded {
                code: out.code,
                map: out.map,
                imports: out.imports,
            })
        }
    }
}

/// Read and compile one module by its resolved name.
pub fn load(
    bundle: &Bundle,
    manifest: &Manifest,
    line: &Line,
    name: &str,
) -> Result<Loaded, String> {
    if let Some(file) = name.strip_prefix(INTERNAL) {
        let c = line
            .compiled()
            .get(file)
            .ok_or_else(|| format!("No SDK module `{file}`."))?;
        return Ok(Loaded {
            code: c.code.clone(),
            map: c.map.clone(),
            imports: Vec::new(),
        });
    }
    build(name, read(bundle, manifest, name)?)
}

/// What the import graph of a space holds.
#[derive(Debug, Default)]
pub struct Graph {
    /// Every module by name, with the modules that it imports.
    pub modules: BTreeMap<String, Vec<String>>,
    /// One line for each import of a deprecated name of the API.
    pub deprecated: Vec<String>,
    /// The file, the line and the column of each of those.
    pub deprecated_at: Vec<(String, u32, u32)>,
}

/// Walk the import graph from the entry without running anything. The error is the first import
/// that leads nowhere: no such module, or no such name in the API.
pub fn graph(bundle: &Bundle, manifest: &Manifest, line: &Line) -> Result<Graph, String> {
    let (graph, faults) = survey(bundle, manifest, line);
    match faults.first() {
        Some(first) => Err(first.to_string()),
        None => Ok(graph),
    }
}

/// As [`graph`], but it goes on after an error, so an author sees them all.
pub fn survey(bundle: &Bundle, manifest: &Manifest, line: &Line) -> (Graph, Vec<Fault>) {
    let mut graph = Graph::default();
    let mut faults = Vec::new();
    let mut todo = match resolve(bundle, manifest, line, "", &manifest.space.entry) {
        Ok(entry) => vec![entry],
        Err(text) => return (graph, vec![Fault::of(manifest::FILE, None, text)]),
    };
    while let Some(name) = todo.pop() {
        if graph.modules.contains_key(&name) || name.starts_with(INTERNAL) {
            continue;
        }
        graph.modules.insert(name.clone(), Vec::new());
        let source = match read(bundle, manifest, &name) {
            Ok(source) => source,
            Err(text) => {
                faults.push(Fault::of(&name, None, text));
                continue;
            }
        };
        let deps = examine(
            bundle,
            manifest,
            line,
            &name,
            source,
            &mut graph,
            &mut faults,
        );
        todo.extend(deps.iter().cloned());
        graph.modules.insert(name, deps);
    }
    (graph, faults)
}

/// Compile the module `name` from this text, and look where each of its imports leads. The answer has
/// the modules that it imports.
pub fn examine(
    bundle: &Bundle,
    manifest: &Manifest,
    line: &Line,
    name: &str,
    source: String,
    graph: &mut Graph,
    faults: &mut Vec<Fault>,
) -> Vec<String> {
    let loaded = match compiled(name, source.clone()) {
        Ok(loaded) => loaded,
        Err(fault) => {
            faults.push(fault);
            return Vec::new();
        }
    };
    for (module, used) in transpile::names_of(name, &loaded.code) {
        let Some(exports) = line.exports().get(&module) else {
            continue;
        };
        let place = || transpile::place_of(name, &source, &module, Some(&used));
        match exports.get(&used) {
            Some(None) => {}
            Some(Some(why)) => {
                graph.deprecated.push(format!(
                    "`{name}` imports `{used}` from `{module}`, which is deprecated {why}"
                ));
                let (line, col) = place().unwrap_or_default();
                graph.deprecated_at.push((name.to_string(), line, col));
            }
            None => {
                let text = format!(
                    "`{name}` imports `{used}` from `{module}`. API {} has no such export.",
                    line.version
                );
                faults.push(Fault::of(name, place(), text));
            }
        }
    }
    let mut deps = Vec::new();
    for spec in &loaded.imports {
        match resolve(bundle, manifest, line, name, spec) {
            Ok(dep) => deps.push(dep),
            Err(text) => {
                let place = transpile::place_of(name, &source, spec, None);
                faults.push(Fault::of(name, place, text));
            }
        }
    }
    deps
}

/// More levels than a program has, and far fewer than fill [`DEEP_STACK`].
const DEPTH: usize = 10_000;

/// Is this source too deep for the parser? It counts brackets, also those in a text, and the signs that
/// stand before a value. A full stack ends the process, so this comes before each parse.
pub fn too_deep(source: &str) -> bool {
    let (mut open, mut signs) = (0usize, 0usize);
    source.bytes().any(|b| {
        match b {
            b'(' | b'[' | b'{' => open += 1,
            b')' | b']' | b'}' => open = open.saturating_sub(1),
            b'!' | b'~' | b'+' | b'-' => signs += 1,
            b if b.is_ascii_whitespace() => {}
            _ => signs = 0,
        }
        open > DEPTH || signs > DEPTH
    })
}

/// What a check says about such a file.
pub fn deep_fault(name: &str) -> String {
    format!("`{name}` has more than {DEPTH} levels of brackets.")
}

/// The stack for work on the sources of a space in the host.
const DEEP_STACK: usize = 256 << 20;

/// Do `work` on a thread with a deep stack. The parser and what walks its tree go one call deeper for
/// each level of the source, and a full stack ends the process.
pub fn deep<T: Send>(work: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("spaces-check".into())
            .stack_size(DEEP_STACK)
            .spawn_scoped(scope, work)?;
        Ok(thread
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(files: &[(&str, &str)]) -> (tempfile::TempDir, Bundle, Manifest) {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let p = dir.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let bundle = Bundle::folder(dir.path()).unwrap();
        let manifest = bundle.manifest().unwrap();
        (dir, bundle, manifest)
    }

    const TOML: &str = "manifest = 1\n[space]\nid = \"t.x\"\nname = \"x\"\nversion = \"1\"\n";

    fn line() -> &'static Line {
        crate::api::newest(crate::api::lines())
    }

    #[test]
    fn a_name_that_the_api_does_not_have_is_an_error() {
        let check = |main: &str| {
            let (_d, b, m) = space(&[("space.toml", TOML), ("src/main.ts", main)]);
            graph(&b, &m, line())
        };
        // A type that is imported without `type` leaves no import behind.
        check("import { ui, type Tone, Surface } from 'kubiq'; let t: Tone, s: Surface; ui.toast('');")
            .unwrap();
        check("import * as k from 'kubiq'; import { Row as R } from 'kubiq/a2ui'; k.ui; R;")
            .unwrap();
        for (main, name) in [
            ("import { clipboard } from 'kubiq'; clipboard;", "clipboard"),
            ("import { Rows } from 'kubiq/a2ui'; Rows;", "Rows"),
            ("import kubiq from 'kubiq'; kubiq;", "default"),
        ] {
            let e = check(main).unwrap_err();
            assert!(e.contains(&format!("imports `{name}` from")), "{e}");
        }
    }

    #[test]
    fn a_deprecated_name_is_listed_with_the_file_that_imports_it() {
        let types = "declare module \"kubiq\" {\n  /** @deprecated since 1.3, use `join` */\n  export function batch(): void;\n  export function join(): void;\n}\n";
        let current = line();
        let old = Line::new(
            "{\"version\":\"1.3.0\"}",
            current.scripts.clone(),
            current.modules.clone(),
            ("", ""),
            vec![("kubiq.d.ts", types)],
        );
        let main = "import { batch, join } from 'kubiq'; batch(); join();";
        let (_d, b, m) = space(&[("space.toml", TOML), ("src/main.ts", main)]);
        assert_eq!(
            graph(&b, &m, &old).unwrap().deprecated,
            [
                "`src/main.ts` imports `batch` from `kubiq`, which is deprecated since 1.3, use `join`"
            ]
        );
    }

    #[test]
    fn resolution() {
        let (_d, b, m) = space(&[
            (
                "space.toml",
                &format!("{TOML}[libs]\nlib = {{ path = \"vendor/lib.mjs\" }}\n"),
            ),
            (
                "src/main.ts",
                "import './a'; import './dir'; import d from './d.json'; import 'lib'; import {x} from './b.js';",
            ),
            ("src/a.tsx", ""),
            ("src/b.ts", "export const x = 1"),
            ("src/dir/index.ts", ""),
            ("src/d.json", "{}"),
            ("vendor/lib.mjs", "export default 1"),
        ]);
        let r = |base: &str, spec: &str| resolve(&b, &m, line(), base, spec);
        assert_eq!(r("", "src/main.ts").unwrap(), "src/main.ts");
        assert_eq!(r("src/main.ts", "./a").unwrap(), "src/a.tsx");
        assert_eq!(r("src/main.ts", "./b.js").unwrap(), "src/b.ts");
        assert_eq!(r("src/main.ts", "./dir").unwrap(), "src/dir/index.ts");
        assert_eq!(r("src/main.ts", "lib").unwrap(), "vendor/lib.mjs");
        assert_eq!(
            r("src/main.ts", "kubiq").unwrap(),
            "kubiq:internal/latest.ts"
        );
        assert!(
            r("src/main.ts", "../../etc/passwd")
                .unwrap_err()
                .contains("leaves the space")
        );
        assert!(r("src/main.ts", "/etc/passwd").is_err());
        assert!(r("src/main.ts", "https://x.y/z.js").is_err());
        assert!(r("src/main.ts", "kubiq:internal/host.ts").is_err());
        assert!(r("src/main.ts", "./host").is_err());
        assert!(r("src/main.ts", "left-pad").unwrap_err().contains("[libs]"));
        assert!(r("src/main.ts", "../space.toml").is_err());
        assert_eq!(graph(&b, &m, line()).unwrap().modules.len(), 6);
    }

    #[test]
    fn a_library_with_another_hash_is_refused() {
        let sha = "0".repeat(64);
        let (_d, b, m) = space(&[
            (
                "space.toml",
                &format!(
                    "{TOML}[libs]\nlib = {{ path = \"vendor/lib.mjs\", sha256 = \"{sha}\" }}\n"
                ),
            ),
            ("vendor/lib.mjs", "export default 1"),
        ]);
        assert!(
            load(&b, &m, line(), "vendor/lib.mjs")
                .err()
                .unwrap()
                .contains("sha256")
        );
    }
}
