//! The symbol table: the definitions every file of a project declares, and the supertypes every
//! type names. What the `full` level keeps beside the full-text index.
//!
//! Built from [`kubiq_code::symbols`] and [`kubiq_code::supertypes`], one parse per file, so the
//! table and the interface's Outline never disagree about what a definition is (`D259`). It is
//! derived data held in memory only: a project that opens builds it again, and nothing is written
//! to disk.
//!
//! The index thread owns the writes — a build, then one [`Table::put`] for each path the watcher
//! reports. The table is shared behind an [`RwLock`], so the nav worker reads it on its own thread
//! and a lookup never waits for a build: the table is published only once it is complete.
//!
//! The same [`Table`] is also what the nav worker builds on the fly for a project below `full`,
//! from only the files a whole-word search names. One shape, so the answer is the same whichever
//! level the project is at.

use std::collections::{HashMap, HashSet};

pub use kubiq_code::DefKind;

/// The most distinct names [`Table::matching`] looks at before it stops.
pub const MAX_LISTED: usize = 200;

/// One definition in the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sym {
    pub name: String,
    pub kind: DefKind,
    /// One-based.
    pub line: u32,
    /// A zero-based byte offset into the line.
    pub col: u32,
    pub container: Option<String>,
}

/// What one file contributes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileSyms {
    pub defs: Vec<Sym>,
    /// A type's name and the supertypes this file names for it.
    pub supers: Vec<(String, Vec<String>)>,
}

impl FileSyms {
    /// Parse one file. Empty for an extension with no grammar and for a file past the code
    /// engine's size limit.
    pub fn of(rel_path: &str, text: &str) -> Self {
        let ext = kubiq_code::extension(rel_path);
        let defs = kubiq_code::symbols(text, &ext)
            .into_iter()
            .filter(|symbol| symbol.kind != DefKind::Heading)
            .map(|symbol| Sym {
                name: symbol.name,
                kind: symbol.kind,
                line: symbol.line,
                col: symbol.col,
                container: symbol.container,
            })
            .collect();
        let supers = kubiq_code::supertypes(text, &ext)
            .into_iter()
            .map(|entry| (entry.name, entry.supers))
            .collect();
        Self { defs, supers }
    }

    fn is_empty(&self) -> bool {
        self.defs.is_empty() && self.supers.is_empty()
    }
}

/// One project's definitions, by file and by name.
#[derive(Debug, Default)]
pub struct Table {
    files: HashMap<String, FileSyms>,
    /// A definition's name, and the files that define it.
    by_name: HashMap<String, HashSet<String>>,
    /// A type's name, and the files that name supertypes for it.
    by_type: HashMap<String, HashSet<String>>,
    /// The build stopped at the file ceiling, so part of the project is not in the table.
    truncated: bool,
}

impl Table {
    /// Whether the build left part of the project out. A lookup answered from this table is then
    /// `partial`.
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    pub fn set_truncated(&mut self, truncated: bool) {
        self.truncated = truncated;
    }

    /// The files in the table at or under the project-relative directory `dir`.
    pub fn files_under(&self, dir: &str) -> Vec<String> {
        let dir = dir.trim_end_matches('/');
        let prefix = format!("{dir}/");
        self.files
            .keys()
            .filter(|path| dir.is_empty() || *path == dir || path.starts_with(&prefix))
            .cloned()
            .collect()
    }

    /// Replace what one file contributes. `None` — the file is gone, unreadable or not text —
    /// removes it.
    pub fn put(&mut self, rel_path: &str, text: Option<&str>) {
        let parsed = text.map(|text| FileSyms::of(rel_path, text));
        self.set(rel_path, parsed);
    }

    /// [`Self::put`], with the parse already done — the build parses on the walk's own threads.
    pub fn set(&mut self, rel_path: &str, parsed: Option<FileSyms>) {
        if let Some(old) = self.files.remove(rel_path) {
            for def in &old.defs {
                unlink(&mut self.by_name, &def.name, rel_path);
            }
            for (name, _) in &old.supers {
                unlink(&mut self.by_type, name, rel_path);
            }
        }
        let Some(parsed) = parsed.filter(|parsed| !parsed.is_empty()) else {
            return;
        };
        for def in &parsed.defs {
            link(&mut self.by_name, &def.name, rel_path);
        }
        for (name, _) in &parsed.supers {
            link(&mut self.by_type, name, rel_path);
        }
        self.files.insert(rel_path.to_string(), parsed);
    }

    /// How many files contribute anything.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether one file is in the table.
    pub fn has_file(&self, rel_path: &str) -> bool {
        self.files.contains_key(rel_path)
    }

    /// Every definition named `name`, with its file, sorted by path and line.
    pub fn named(&self, name: &str) -> Vec<(String, Sym)> {
        let mut found: Vec<(String, Sym)> = self
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .filter_map(|path| self.files.get(path).map(|file| (path, file)))
            .flat_map(|(path, file)| {
                file.defs
                    .iter()
                    .filter(|def| def.name == name)
                    .map(|def| (path.clone(), def.clone()))
            })
            .collect();
        found.sort_by(|a, b| (&a.0, a.1.line, a.1.col).cmp(&(&b.0, b.1.line, b.1.col)));
        found
    }

    /// The supertypes any file names for the type `name`, in path order, without repeats.
    pub fn supertypes(&self, name: &str) -> Vec<String> {
        let mut paths: Vec<&String> = self.by_type.get(name).into_iter().flatten().collect();
        paths.sort();
        let mut supers: Vec<String> = Vec::new();
        for path in paths {
            let Some(file) = self.files.get(path) else {
                continue;
            };
            for (_, named) in file.supers.iter().filter(|(ty, _)| ty == name) {
                for one in named {
                    if !supers.contains(one) {
                        supers.push(one.clone());
                    }
                }
            }
        }
        supers
    }

    /// The definitions whose name matches `query`, best first, at most `limit`.
    ///
    /// The order is: the exact name, then a prefix, then a substring, then a subsequence — each
    /// ignoring case after the exact match — then the shorter name, then the name itself.
    pub fn matching(&self, query: &str, limit: usize) -> Vec<(String, Sym)> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut names: Vec<(u8, &String)> = self
            .by_name
            .keys()
            .filter_map(|name| score(name, needle).map(|score| (score, name)))
            .collect();
        names.sort_by(|a, b| (a.0, a.1.len(), a.1).cmp(&(b.0, b.1.len(), b.1)));
        let mut found = Vec::new();
        for (_, name) in names.into_iter().take(MAX_LISTED) {
            for hit in self.named(name) {
                if found.len() >= limit {
                    return found;
                }
                found.push(hit);
            }
        }
        found
    }
}

/// How well `name` matches `needle`, lower is better. `None` for no match.
pub fn score(name: &str, needle: &str) -> Option<u8> {
    if name == needle {
        return Some(0);
    }
    let name_lower = name.to_lowercase();
    let needle_lower = needle.to_lowercase();
    if name_lower.starts_with(&needle_lower) {
        return Some(1);
    }
    if name_lower.contains(&needle_lower) {
        return Some(2);
    }
    let mut rest = name_lower.chars();
    needle_lower
        .chars()
        .all(|wanted| rest.any(|c| c == wanted))
        .then_some(3)
}

fn link(map: &mut HashMap<String, HashSet<String>>, key: &str, path: &str) {
    map.entry(key.to_string())
        .or_default()
        .insert(path.to_string());
}

fn unlink(map: &mut HashMap<String, HashSet<String>>, key: &str, path: &str) {
    if let Some(paths) = map.get_mut(key) {
        paths.remove(path);
        if paths.is_empty() {
            map.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_put_twice_leaves_no_stale_name() {
        let mut table = Table::default();
        table.put("a.rs", Some("fn old() {}\n"));
        table.put("a.rs", Some("fn new() {}\n"));
        assert!(table.named("old").is_empty());
        assert_eq!(table.named("new").len(), 1);
        table.put("a.rs", None);
        assert!(table.named("new").is_empty());
        assert!(table.is_empty());
    }

    #[test]
    fn supertypes_merge_across_files() {
        let mut table = Table::default();
        table.put("dog.rs", Some("struct Dog;\nimpl Pet for Dog {}\n"));
        table.put("show.rs", Some("impl Show for Dog {}\n"));
        assert_eq!(table.supertypes("Dog"), vec!["Pet", "Show"]);
    }

    #[test]
    fn matching_ranks_exact_then_prefix_then_substring_then_subsequence() {
        let mut table = Table::default();
        table.put(
            "a.rs",
            Some("fn parse() {}\nfn parse_all() {}\nfn reparse() {}\nfn p_a_r_s_e() {}\nfn other() {}\n"),
        );
        let names: Vec<String> = table
            .matching("parse", 10)
            .into_iter()
            .map(|(_, sym)| sym.name)
            .collect();
        assert_eq!(names, vec!["parse", "parse_all", "reparse", "p_a_r_s_e"]);
    }
}
