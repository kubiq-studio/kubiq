//! The check of a space without a run: the manifest, each import, the syntax and a part of the logic
//! of each script, and the test files. The Checks tool of the window, `spaces-cli check`, a publish
//! and the tools of the agents use it.
//!
//! An error is what does not load, or what fails in each case where it runs. A warning never stops a
//! publish.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use crate::api::{self, Line};
use crate::bundle::Bundle;
use crate::grants;
use crate::manifest::{self, Manifest};
use crate::manifest_edit::{self, key_place};
use crate::paths;
use crate::permissions::Risk;
use crate::process::WorkerMode;
use crate::proto::Source;
use crate::runtime::loader::{self, Fault, Graph};
use crate::runtime::{compile, lint, transpile};
use crate::testing;
use crate::work::{Problem, Report, Severity};
use crate::workshop;

/// Check the space in this folder or package. `worker` is where the script engine compiles.
pub fn space(root: &Path, worker: &WorkerMode) -> Report {
    match loader::deep(|| whole(root, worker)) {
        Ok(report) => report,
        Err(e) => of_manifest(format!("The host cannot start a thread: {e}")),
    }
}

/// Check one file as if it had this text. `file` is its path in the space, there or not.
pub fn text(root: &Path, worker: &WorkerMode, file: &str, text: &str) -> anyhow::Result<Report> {
    loader::deep(|| one(root, worker, file, text))?
}

fn of_manifest(text: String) -> Report {
    Report {
        problems: vec![manifest_edit::problem(&text, None, Severity::Error)],
        ..Report::default()
    }
}

fn whole(root: &Path, worker: &WorkerMode) -> Report {
    let bundle = match Bundle::open(root) {
        Ok(bundle) => bundle,
        Err(e) => return of_manifest(format!("{e:#}")),
    };
    let text = match bundle.read_text(manifest::FILE) {
        Ok(text) => text,
        Err(e) => return of_manifest(format!("Cannot read {}: {e}", manifest::FILE)),
    };
    let mut report = Report::default();
    let manifest = match Manifest::parse(&text) {
        Ok(manifest) => manifest,
        Err(why) => {
            report.problems = manifest_edit::problems(&text, &why);
            return report;
        }
    };
    let mut say = |level, key: &str, words: &str| {
        let problem = manifest_edit::problem(words, key_place(&text, key), level);
        report.problems.push(problem);
    };
    let line = match api::pick(api::lines(), manifest.space.api.as_deref()) {
        Ok(line) => line,
        Err(why) => {
            say(Severity::Error, "space.api", &why);
            return report;
        }
    };
    if manifest.space.api.is_none() {
        say(Severity::Warning, "space", &api::missing(line));
    }
    let (graph, faults) = loader::survey(&bundle, &manifest, line);
    for (name, lib) in &manifest.libs {
        let key = format!("libs.{name}");
        let path = paths::normalize(&lib.path).unwrap_or_default();
        // A library that a module imports was read above.
        if faults.iter().any(|f| f.file == path) {
            continue;
        }
        if let Err(e) = loader::load(&bundle, &manifest, line, &path) {
            say(Severity::Error, &key, &format!("{key}: {e}"));
        } else if lib.sha256.is_none() && bundle.source() == Source::Folder {
            let words = manifest_edit::unpinned(&key);
            say(Severity::Warning, &key, &words);
        }
    }
    let mut out = Problems::default();
    out.list.append(&mut report.problems);
    out.faults(faults, Some(&text));
    out.deprecated(&graph);

    let files = workshop::paths_of(&bundle);
    let types = types_of(&bundle, &files);
    let libs = libs_of(&manifest);
    let mut to_compile = Vec::new();
    for name in graph.modules.keys().filter(|n| is_script(n)) {
        // What does not read is a fault already.
        let Ok(source) = loader::read(&bundle, &manifest, name) else {
            continue;
        };
        if !libs.contains(name) {
            out.scanned(name, &source, Some(&types), Severity::Error);
        }
        to_compile.push((name.clone(), source));
    }
    out.compiled(worker, to_compile);
    // What no module imports: a view of `ui.nsh`, a file of types, or one that is not in use yet.
    for name in &files {
        let is_types = lint::only_types(name);
        let script = name.ends_with(".ts") || name.ends_with(".tsx");
        if !name.starts_with("src/") || !script || graph.modules.contains_key(name) {
            continue;
        }
        let worst = match manifest.ui.nsh && !is_types {
            true => Severity::Error,
            false => Severity::Warning,
        };
        if let Ok(source) = loader::read(&bundle, &manifest, name) {
            out.scanned(name, &source, None, worst);
        }
    }
    for name in files.iter().filter(|n| testing::is_test(n)) {
        match bundle.read_text(name) {
            Ok(text) => out.tested(name, &text),
            Err(e) => out.add(Severity::Error, name, (0, 0), e.to_string()),
        }
    }
    report.problems = out.sorted();
    about(&mut report, &manifest, line, &graph);
    report
}

fn about(report: &mut Report, manifest: &Manifest, line: &Line, graph: &Graph) {
    report.api = Some(line.version.to_string());
    report.modules = graph.modules.len();
    let asks = grants::asks(manifest, &grants::Asker::default());
    let asks = asks.into_iter().map(|row| match row.risk {
        Risk::High => format!("{} (high risk)", row.text),
        _ => row.text,
    });
    report.permissions = asks.collect();
}

fn one(root: &Path, worker: &WorkerMode, file: &str, text: &str) -> anyhow::Result<Report> {
    let name = workshop::plain(file)?;
    let mut out = Problems::default();
    let mut report = Report::default();
    if name == manifest::FILE {
        out.list = manifest_edit::diagnose(text).problems;
    } else if testing::is_test(&name) {
        out.tested(&name, text);
    } else if name.ends_with(".json") {
        if let Err(e) = serde_json::from_str::<serde_json::Value>(text) {
            let at = (e.line() as u32, e.column() as u32);
            out.add(Severity::Error, &name, at, e.to_string());
        }
    } else if is_script(&name) && loader::too_deep(text) {
        out.add(Severity::Error, &name, (0, 0), loader::deep_fault(&name));
    } else if lint::only_types(&name) {
        out.scanned(&name, text, None, Severity::Error);
    } else if is_script(&name) {
        let bundle = Bundle::open(root)?;
        let manifest = bundle.manifest()?;
        let line =
            api::pick(api::lines(), manifest.space.api.as_deref()).map_err(anyhow::Error::msg)?;
        let used = loader::survey(&bundle, &manifest, line).0.modules;
        let imports = transpile::imports_of(&name, text);
        let view = imports.iter().any(|i| i.starts_with("kubiq/nsh"));
        // The view of an NSH surface and the script of a page run somewhere else.
        let program = match (used.contains_key(&name), name.rsplit_once('.')) {
            (true, _) => true,
            (_, Some((_, "ts" | "tsx"))) if !view => !manifest.ui.nsh || !bundle.is_file(&name),
            _ => false,
        };
        if program {
            let mut graph = Graph::default();
            let mut faults = Vec::new();
            let source = text.to_string();
            loader::examine(
                &bundle,
                &manifest,
                line,
                &name,
                source,
                &mut graph,
                &mut faults,
            );
            out.faults(faults, None);
            out.deprecated(&graph);
            if !libs_of(&manifest).contains(&name) {
                let types = types_of(&bundle, &workshop::paths_of(&bundle));
                out.scanned(&name, text, Some(&types), Severity::Error);
            }
            out.compiled(worker, vec![(name, text.to_string())]);
        } else {
            out.scanned(&name, text, None, Severity::Error);
        }
        report.modules = 1;
        report.api = Some(line.version.to_string());
    } else {
        anyhow::bail!(
            "`{name}` has no check. A check takes {}, a script (.ts, .tsx, .js, .mjs, .jsx) or a .json file.",
            manifest::FILE
        );
    }
    report.problems = out.sorted();
    Ok(report)
}

fn is_script(name: &str) -> bool {
    let end = name.rsplit_once('.').map(|(_, end)| end);
    end.is_some_and(|e| loader::EXTENSIONS.contains(&e) && e != "json")
}

/// A library is the work of somebody else, so only the engine looks at its code.
fn libs_of(manifest: &Manifest) -> BTreeSet<String> {
    let paths = manifest.libs.values();
    paths.filter_map(|l| paths::normalize(&l.path)).collect()
}

/// The names that the files of types declare for each script.
fn types_of(bundle: &Bundle, files: &[String]) -> HashSet<String> {
    let types = files.iter().filter(|n| lint::only_types(n));
    let read = types.filter_map(|n| Some((n, bundle.read_text(n).ok()?)));
    read.flat_map(|(name, text)| lint::ambient(name, &text))
        .collect()
}

#[derive(Default)]
struct Problems {
    list: Vec<Problem>,
}

impl Problems {
    fn add(&mut self, level: Severity, file: &str, (line, col): (u32, u32), text: String) {
        let file = file.to_string();
        // Two parts of the check can find one error.
        let same = |p: &Problem| {
            p.level == level && level == Severity::Error && p.file == file && p.line == line
        };
        if line > 0 && self.list.iter().any(|p| same(p) && p.col == col) {
            return;
        }
        self.list.push(Problem {
            level,
            file,
            line,
            col,
            text,
        });
    }

    fn faults(&mut self, faults: Vec<Fault>, manifest: Option<&str>) {
        for f in faults {
            // The entry is a key of the manifest.
            let entry = manifest.filter(|_| f.file == manifest::FILE && f.line == 0);
            let at = entry.and_then(|text| key_place(text, "space.entry"));
            let at = at.unwrap_or((f.line, f.col));
            self.add(Severity::Error, &f.file, at, f.text);
        }
    }

    fn deprecated(&mut self, graph: &Graph) {
        let places = graph.deprecated_at.iter();
        for ((file, line, col), text) in places.zip(&graph.deprecated) {
            self.add(Severity::Warning, file, (*line, *col), text.clone());
        }
    }

    /// No finding of the file is worse than `worst`.
    fn scanned(
        &mut self,
        name: &str,
        source: &str,
        types: Option<&HashSet<String>>,
        worst: Severity,
    ) {
        for f in lint::scan(name, source, types) {
            let level = match worst {
                Severity::Warning => worst,
                Severity::Error => f.level,
            };
            self.add(level, name, (f.line, f.col), f.text);
        }
    }

    /// Compile the files that have no error yet in the script engine.
    fn compiled(&mut self, worker: &WorkerMode, mut files: Vec<(String, String)>) {
        let broken = |name: &String| {
            let errors = self.list.iter().filter(|p| p.level == Severity::Error);
            errors.into_iter().any(|p| p.file == *name)
        };
        files.retain(|(name, _)| !broken(name));
        match compile::check(worker, &files) {
            Ok(refused) => {
                for (i, line, col, why) in refused {
                    let text = format!("The script engine does not compile this file: {why}");
                    self.add(Severity::Error, &files[i].0, (line, col), text);
                }
            }
            Err(why) => {
                let text = format!("The scripts were not compiled in the script engine. {why}");
                self.add(Severity::Warning, manifest::FILE, (0, 0), text);
            }
        }
    }

    fn tested(&mut self, name: &str, text: &str) {
        for (at, why) in testing::faults(text) {
            self.add(Severity::Error, name, at, why);
        }
    }

    fn sorted(mut self) -> Vec<Problem> {
        self.list
            .sort_by_key(|p| (p.level == Severity::Warning, p.file.clone(), p.line, p.col));
        self.list
    }
}
