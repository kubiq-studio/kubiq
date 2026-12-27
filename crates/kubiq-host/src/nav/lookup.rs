//! Go to definition and the symbol list: a name looked up in a symbol table, narrowed by the
//! receiver's type, and ranked by how near each candidate is to the file that asked.
//!
//! The table is the project's own at `full`. Below it, [`Lazy`] builds one as the lookup goes,
//! from only the files a whole-word search names, so both paths run the same narrowing and the
//! same ranking.

use std::collections::HashSet;

use kubiq_proto::nav::{KindHint, NavTarget, SymbolKind};

use super::files::{self, Needle};
use super::{Job, MAX_DEFINITIONS, MAX_PARSED, MAX_SYMBOLS};
use crate::index::symbols::{DefKind, Sym, Table};

/// How many supertype levels the narrowing climbs before it gives up.
const MAX_DEPTH: usize = 8;

/// Where definitions come from: a complete table, or one filled on demand.
trait Source {
    /// Every definition named `name`, with its project-relative file.
    fn named(&mut self, name: &str) -> Vec<(String, Sym)>;
    /// The supertypes any file names for the type `name`.
    fn supertypes(&mut self, name: &str) -> Vec<String>;
}

impl Source for &Table {
    fn named(&mut self, name: &str) -> Vec<(String, Sym)> {
        Table::named(self, name)
    }

    fn supertypes(&mut self, name: &str) -> Vec<String> {
        Table::supertypes(self, name)
    }
}

/// A table filled as names are asked for: each new name is searched for as a whole word, and the
/// files that contain it are parsed once.
struct Lazy<'a> {
    job: &'a Job,
    table: Table,
    searched: HashSet<String>,
    parsed: HashSet<String>,
    /// A search named more files than one lookup parses, so some were left unread.
    partial: bool,
}

impl<'a> Lazy<'a> {
    fn new(job: &'a Job) -> Self {
        Self {
            job,
            table: Table::default(),
            searched: HashSet::new(),
            parsed: HashSet::new(),
            partial: false,
        }
    }

    fn load(&mut self, name: &str) {
        if !self.searched.insert(name.to_string()) {
            return;
        }
        let (paths, truncated) = files::containing(self.job, &Needle::name(name), MAX_PARSED);
        self.partial |= truncated;
        for rel in paths {
            if self.job.cancelled() {
                return;
            }
            if !self.parsed.insert(rel.clone()) {
                continue;
            }
            let body = std::fs::read_to_string(self.job.root.join(&rel)).ok();
            self.table.put(&rel, body.as_deref());
        }
    }
}

impl Source for Lazy<'_> {
    fn named(&mut self, name: &str) -> Vec<(String, Sym)> {
        self.load(name);
        self.table.named(name)
    }

    fn supertypes(&mut self, name: &str) -> Vec<String> {
        self.load(name);
        self.table.supertypes(name)
    }
}

/// The definitions of `name` the file at `path` most likely means, best first.
///
/// Kind preference, then receiver narrowing, then ranking — and each of the first two only when
/// it leaves something, so a lookup with any definition of the name never answers empty.
///
/// The flag is `partial`: a ceiling left files of the project unread.
pub fn definitions(
    job: &Job,
    path: &str,
    name: &str,
    hint: KindHint,
    receiver: Option<&str>,
    qualifier: Option<&str>,
) -> (Vec<NavTarget>, bool) {
    let owner = qualifier.or(receiver);
    let lazy = |job| {
        let mut lazy = Lazy::new(job);
        let found = resolve(&mut lazy, name, hint, owner);
        (found, lazy.partial)
    };
    let (found, partial) = match job.table.as_ref().map(|table| table.read()) {
        Some(Ok(table)) => (resolve(&mut &*table, name, hint, owner), table.truncated()),
        _ => lazy(job),
    };
    // Through the file family's boundary: `path` is the interface's word, and only its import
    // lines are read — from the head of the file, at most what the code engine parses.
    let requester = crate::files::path::resolve(&job.root, path)
        .ok()
        .map(|abs| head(&abs))
        .unwrap_or_default();
    let ranked = rank(path, &imports(&requester), found);
    let targets = alive(job, ranked, MAX_DEFINITIONS)
        .map(|(path, sym)| target(path, sym))
        .collect();
    (targets, partial)
}

/// The first [`kubiq_code::MAX_BYTES`] of a file, as text.
fn head(abs: &std::path::Path) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok(file) = std::fs::File::open(abs) {
        let _ = file
            .take(kubiq_code::MAX_BYTES as u64)
            .read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The first `limit` candidates whose file still exists. A table answer is not re-read, but a file
/// deleted since it was parsed is never offered.
fn alive(
    job: &Job,
    found: Vec<(String, Sym)>,
    limit: usize,
) -> impl Iterator<Item = (String, Sym)> + '_ {
    found
        .into_iter()
        .filter(|(path, _)| job.root.join(path).is_file())
        .take(limit)
}

/// The candidates for `name` before ranking: preferred kinds first, then the members of `owner`.
fn resolve(
    source: &mut impl Source,
    name: &str,
    hint: KindHint,
    owner: Option<&str>,
) -> Vec<(String, Sym)> {
    let mut found = source.named(name);
    let preferred: Vec<_> = found
        .iter()
        .filter(|(_, sym)| prefers(hint, sym.kind))
        .cloned()
        .collect();
    if !preferred.is_empty() {
        found = preferred;
    }
    // Nothing to narrow means nothing to climb for: a lookup below `full` would search for every
    // supertype name only to keep none of it.
    if let Some(owner) = owner
        && !found.is_empty()
    {
        let members = narrow(source, &found, owner);
        if !members.is_empty() {
            found = members;
        }
    }
    found
}

/// Whether a kind is one a gesture of this hint prefers.
fn prefers(hint: KindHint, kind: DefKind) -> bool {
    match hint {
        KindHint::Any => true,
        KindHint::Call => matches!(kind, DefKind::Function | DefKind::Method | DefKind::Macro),
        KindHint::Type => matches!(
            kind,
            DefKind::Class | DefKind::Interface | DefKind::Type | DefKind::Module
        ),
    }
}

/// The candidates that are members of `owner`, or of the nearest supertype of `owner` that has
/// any. Empty when no type up the chain has one.
///
/// A member is a definition whose container is the type. A top-level definition in a file named
/// after `owner` counts too, so `utils::parse` and `fmt.Println` find a module's own functions.
fn narrow(source: &mut impl Source, found: &[(String, Sym)], owner: &str) -> Vec<(String, Sym)> {
    let mut frontier = vec![owner.to_string()];
    let mut seen: HashSet<String> = frontier.iter().cloned().collect();
    for _ in 0..MAX_DEPTH {
        let members: Vec<_> = found
            .iter()
            .filter(|(path, sym)| match &sym.container {
                Some(container) => frontier.contains(container),
                None => module_names(path)
                    .iter()
                    .any(|module| frontier.contains(module)),
            })
            .cloned()
            .collect();
        if !members.is_empty() {
            return members;
        }
        let mut next = Vec::new();
        for ty in &frontier {
            for parent in source.supertypes(ty) {
                if seen.insert(parent.clone()) {
                    next.push(parent);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
    }
    Vec::new()
}

/// How near a candidate is to the file that asked, lower first: the same file, a file its imports
/// name, the same directory, the same language family, the rest.
fn tier(requester: &str, imports: &[String], candidate: &str) -> u8 {
    let requester = slashed(requester);
    let candidate = slashed(candidate);
    if requester == candidate {
        0
    } else if module_names(&candidate)
        .iter()
        .any(|module| imports.iter().any(|line| has_word(line, module)))
    {
        1
    } else if parent(&requester) == parent(&candidate) {
        2
    } else if family(&kubiq_code::extension(&requester))
        == family(&kubiq_code::extension(&candidate))
    {
        3
    } else {
        4
    }
}

/// The candidates sorted by [`tier`], then by path and line.
fn rank(requester: &str, imports: &[String], found: Vec<(String, Sym)>) -> Vec<(String, Sym)> {
    let mut keyed: Vec<_> = found
        .into_iter()
        .map(|(path, sym)| (tier(requester, imports, &path), path, sym))
        .collect();
    keyed.sort_by(|a, b| (a.0, &a.1, a.2.line, a.2.col).cmp(&(b.0, &b.1, b.2.line, b.2.col)));
    keyed
        .into_iter()
        .map(|(_, path, sym)| (path, sym))
        .collect()
}

/// The lines of a file that import something, best effort across the languages: `import`, `from`,
/// `use`, `using`, `mod`, `#include`, `require(…)`, the `} from '…'` end of a multi-line import, and
/// every line of a Go `import ( … )` block.
pub fn imports(text: &str) -> Vec<String> {
    const STARTS: &[&str] = &[
        "import ", "import{", "from ", "use ", "pub use ", "using ", "mod ", "pub mod ",
        "#include", "require ",
    ];
    let mut lines = Vec::new();
    let mut block = false;
    for line in text.lines() {
        let line = line.trim();
        if block {
            if line.starts_with(')') {
                block = false;
            } else {
                lines.push(line.to_string());
            }
            continue;
        }
        if line.starts_with("import (") {
            block = true;
            continue;
        }
        if STARTS.iter().any(|start| line.starts_with(start))
            || line.contains("require(")
            || line.contains(" from '")
            || line.contains(" from \"")
        {
            lines.push(line.to_string());
        }
    }
    lines
}

/// The names a file is imported by: its stem, unless it is a package's own file (`mod.rs`,
/// `index.ts`, `__init__.py`), and the directory it is in — a Go package is its directory.
fn module_names(path: &str) -> Vec<String> {
    let path = slashed(path);
    let path = std::path::Path::new(&path);
    let mut names = Vec::new();
    if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str())
        && !matches!(stem, "mod" | "index" | "__init__" | "lib" | "main")
    {
        names.push(stem.to_string());
    }
    if let Some(dir) = path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|dir| dir.to_str())
    {
        names.push(dir.to_string());
    }
    names
}

/// Whether `word` appears in `line` with no identifier character on either side.
fn has_word(line: &str, word: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(word).any(|(at, _)| {
        !line[..at].chars().next_back().is_some_and(ident)
            && !line[at + word.len()..].chars().next().is_some_and(ident)
    })
}

/// Extensions that navigate as one language.
fn family(ext: &str) -> &str {
    match ext {
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => "js",
        "py" | "pyi" => "py",
        "c" | "h" => "c",
        "php" | "phtml" => "php",
        "sh" | "bash" => "sh",
        other => other,
    }
}

fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..at])
}

/// The definitions whose name matches `query`, best first.
///
/// At `full` the table answers. Below it, the files that contain `query` as text, in any case, are
/// parsed — so a subsequence match is found only at `full`. The flag is `partial`, as in
/// [`definitions`].
pub fn symbols(job: &Job, query: &str) -> (Vec<NavTarget>, bool) {
    let query = query.trim();
    if query.is_empty() {
        return (Vec::new(), false);
    }
    // A few more than the list holds, so a file deleted since the table parsed it does not leave
    // the list short.
    let want = MAX_SYMBOLS * 2;
    let (found, partial) = match job.table.as_ref().and_then(|table| table.read().ok()) {
        Some(table) => (table.matching(query, want), table.truncated()),
        None => {
            let needle = Needle {
                text: query,
                word: false,
                case_sensitive: false,
            };
            let (paths, truncated) = files::containing(job, &needle, MAX_PARSED);
            let mut table = Table::default();
            for rel in paths {
                if job.cancelled() {
                    break;
                }
                let body = std::fs::read_to_string(job.root.join(&rel)).ok();
                table.put(&rel, body.as_deref());
            }
            (table.matching(query, want), truncated)
        }
    };
    let symbols = alive(job, found, MAX_SYMBOLS)
        .map(|(path, sym)| target(path, sym))
        .collect();
    (symbols, partial)
}

fn target(path: String, sym: Sym) -> NavTarget {
    NavTarget {
        path: slashed(&path),
        line: sym.line,
        col: sym.col,
        name: sym.name,
        kind: kind(sym.kind),
        container: sym.container,
    }
}

/// The code engine's kind as the contract spells it. The kinds only the outline answers never reach
/// the symbol table, and take the nearest kind the contract has.
pub fn kind(kind: DefKind) -> SymbolKind {
    match kind {
        DefKind::Function | DefKind::Entry => SymbolKind::Function,
        DefKind::Method | DefKind::Constructor => SymbolKind::Method,
        DefKind::Class | DefKind::Enum | DefKind::Record => SymbolKind::Class,
        DefKind::Interface => SymbolKind::Interface,
        DefKind::Type => SymbolKind::Type,
        DefKind::Module => SymbolKind::Module,
        DefKind::Constant | DefKind::Field | DefKind::Variable => SymbolKind::Constant,
        DefKind::Macro => SymbolKind::Macro,
        DefKind::Property => SymbolKind::Property,
        DefKind::Heading => SymbolKind::Heading,
        DefKind::Code | DefKind::Table | DefKind::Other => SymbolKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_reads_each_language_s_form() {
        let source = "\
use crate::zoo::Dog;
import { Cat } from './pets/cat';
import {
  Bird,
} from \"./birds\";
from animals import Fish
const x = require('./horse');
import (
\t\"fmt\"
\t\"example.com/zoo/pets\"
)
let other = 1;
";
        let lines = imports(source);
        assert_eq!(lines.len(), 8);
        assert!(lines.iter().any(|line| has_word(line, "cat")));
        assert!(lines.iter().any(|line| has_word(line, "birds")));
        assert!(lines.iter().any(|line| has_word(line, "pets")));
        assert!(!lines.iter().any(|line| line.contains("other")));
    }

    #[test]
    fn tiers_order_same_file_import_dir_family_rest() {
        let imports = vec!["import { Dog } from '../zoo/dog';".to_string()];
        let at = |candidate| tier("src/app/main.ts", &imports, candidate);
        assert_eq!(at("src/app/main.ts"), 0);
        assert_eq!(at("src/zoo/dog.ts"), 1);
        assert_eq!(at("src/app/other.ts"), 2);
        assert_eq!(at("lib/far.js"), 3);
        assert_eq!(at("lib/far.py"), 4);
    }

    #[test]
    fn a_word_is_not_a_part_of_one() {
        assert!(has_word("use crate::dog::Dog;", "dog"));
        assert!(!has_word("use crate::dogs::Dog;", "dog"));
    }
}
