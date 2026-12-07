//! Whether a path the watcher reports is one the build's walk would keep.
//!
//! The watcher filters by the root `.gitignore` and the excludes only (see `watch::ignore`). The
//! build runs [`crate::search::walk::walks`], which also skips hidden entries, honours every
//! nested `.gitignore` and `.ignore`, and walks a nested repository under its own rules. Without
//! this check, a change to a file the build left out would put it into the index and the symbol
//! table, and a search would find it only after that file changed.
//!
//! The check follows the walk down one directory at a time, so a directory the rules leave out
//! keeps out everything under it, exactly as the walk never enters one. Best effort beside the
//! walk: the global git excludes file is not read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// The walk's rules for one project, with each directory's ignore files read once.
pub struct Admit {
    root: PathBuf,
    over: Option<ignore::overrides::Override>,
    /// Repositories nested in the project. A path inside one is judged by its rules alone.
    nested: Vec<PathBuf>,
    /// Each directory's own rules, read on first use.
    rules: HashMap<PathBuf, Option<Gitignore>>,
}

impl Admit {
    pub fn new(root: &Path, excludes: &[String]) -> Self {
        Self {
            root: root.to_path_buf(),
            over: crate::search::worker::overrides(root, &[], excludes),
            nested: crate::search::walk::nested_repos(root, excludes).unwrap_or_default(),
            rules: HashMap::new(),
        }
    }

    /// Whether the build would keep the project-relative `rel`, a directory when `is_dir`.
    pub fn admits(&mut self, rel: &str, is_dir: bool) -> bool {
        let abs = self.root.join(rel);
        // The excludes, on the path and on every directory above it.
        if let Some(over) = &self.over
            && !crate::search::worker::allowed(over, &self.root, &abs)
        {
            return false;
        }
        // The walk that visits this path: the innermost nested repository holding it, or the
        // project's own.
        let base = self
            .nested
            .iter()
            .filter(|repo| abs.starts_with(repo))
            .max_by_key(|repo| repo.as_os_str().len())
            .cloned()
            .unwrap_or_else(|| self.root.clone());
        // A `.gitignore` counts only inside a repository, as `ignore`'s `require_git` says.
        let git = base != self.root || base.ancestors().any(|dir| dir.join(".git").exists());
        let Ok(below) = abs.strip_prefix(&base) else {
            return true;
        };
        let parts: Vec<_> = below.components().collect();
        let mut dirs: Vec<PathBuf> = vec![base.clone()];
        let mut at = base;
        for (index, part) in parts.iter().enumerate() {
            let name = part.as_os_str().to_string_lossy();
            // Hidden entries are skipped, as the walk's defaults skip them.
            if name.starts_with('.') {
                return false;
            }
            let next = at.join(part);
            let dir = index + 1 < parts.len() || is_dir;
            // The nearest directory's rules decide first; a whitelist there ends the question.
            for owner in dirs.iter().rev() {
                let rules = self
                    .rules
                    .entry(owner.clone())
                    .or_insert_with(|| read_rules(owner, git));
                match rules.as_ref().map(|rules| rules.matched(&next, dir)) {
                    Some(Match::Ignore(_)) => return false,
                    Some(Match::Whitelist(_)) => break,
                    _ => {}
                }
            }
            dirs.push(next.clone());
            at = next;
        }
        true
    }
}

/// One directory's own ignore files: `.ignore` always, and `.gitignore` and a repository's
/// `.git/info/exclude` inside a repository.
fn read_rules(dir: &Path, git: bool) -> Option<Gitignore> {
    let mut builder = GitignoreBuilder::new(dir);
    let mut any = false;
    let mut add = |path: PathBuf| {
        if path.is_file() {
            any |= builder.add(path).is_none();
        }
    };
    add(dir.join(".ignore"));
    if git {
        add(dir.join(".gitignore"));
        add(dir.join(".git").join("info").join("exclude"));
    }
    if !any {
        return None;
    }
    builder.build().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_walk_s_rules_apply_level_by_level() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src/gen")).unwrap();
        std::fs::create_dir_all(root.join("vendor")).unwrap();
        std::fs::write(root.join(".gitignore"), "/vendor\n").unwrap();
        std::fs::write(root.join("src/.gitignore"), "gen/\n*.tmp\n").unwrap();
        let mut admit = Admit::new(root, &["*.log".to_string()]);
        assert!(admit.admits("src/main.rs", false));
        assert!(!admit.admits("src/gen/out.rs", false));
        assert!(!admit.admits("src/a.tmp", false));
        assert!(!admit.admits("vendor/lib.rs", false));
        assert!(!admit.admits("vendor", true));
        assert!(!admit.admits(".hidden/a.rs", false));
        assert!(!admit.admits("src/.cache.rs", false));
        assert!(!admit.admits("src/x.log", false));
    }

    #[test]
    fn a_gitignore_outside_a_repository_is_not_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "a.rs\n").unwrap();
        std::fs::write(root.join(".ignore"), "b.rs\n").unwrap();
        let mut admit = Admit::new(root, &[]);
        assert!(admit.admits("a.rs", false));
        assert!(!admit.admits("b.rs", false));
    }
}
