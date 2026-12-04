//! `npm`: the scripts of a `package.json`, read from the file itself. No subprocess. The command is
//! `npm run`, or `pnpm run`, `yarn run` or `bun run` when that manager's lockfile sits beside the
//! file. Scripts come in the file's order when `serde_json` keeps it (a workspace feature, not set here).

use std::path::Path;

use super::{RunnerSource, RunnerTarget, first_file};

pub struct Npm;

/// Lockfile to program, first match wins. No lockfile, or only `package-lock.json`, is `npm`.
const MANAGERS: [(&str, &str); 4] = [
    ("pnpm-lock.yaml", "pnpm"),
    ("yarn.lock", "yarn"),
    ("bun.lockb", "bun"),
    ("bun.lock", "bun"),
];

impl RunnerSource for Npm {
    fn id(&self) -> &str {
        "npm"
    }

    fn discover(&self, root: &Path) -> Vec<RunnerTarget> {
        let Some(file) = first_file(root, &["package.json"]) else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(file) else {
            return Vec::new();
        };
        targets(manager(root), parse_scripts(&text))
    }
}

/// The program that runs scripts in `root`.
fn manager(root: &Path) -> &'static str {
    MANAGERS
        .iter()
        .find(|(lock, _)| root.join(lock).is_file())
        .map_or("npm", |(_, program)| program)
}

fn targets(program: &str, names: Vec<String>) -> Vec<RunnerTarget> {
    names
        .into_iter()
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
        .map(|name| RunnerTarget {
            command: program.to_string(),
            args: format!("run {name}"),
            name,
        })
        .collect()
}

/// The keys of the `scripts` object. Empty when the text is not JSON or has no such object.
fn parse_scripts(text: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|doc| Some(doc.get("scripts")?.as_object()?.keys().cloned().collect()))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_are_the_keys_of_the_scripts_object() {
        let text = r#"{"name":"x","scripts":{"build":"tsc","test":"jest","lint:fix":"eslint --fix"},"dependencies":{"a":"1"}}"#;
        let mut names = parse_scripts(text);
        names.sort();
        assert_eq!(names, ["build", "lint:fix", "test"]);
    }

    #[test]
    fn a_file_with_no_scripts_or_bad_json_has_none() {
        assert!(parse_scripts(r#"{"name":"x"}"#).is_empty());
        assert!(parse_scripts(r#"{"scripts":["a"]}"#).is_empty());
        assert!(parse_scripts("{").is_empty());
    }

    #[test]
    fn a_target_runs_through_the_manager() {
        let found = targets("pnpm", vec!["test:unit".to_string(), "bad name".to_string()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].command, "pnpm");
        assert_eq!(found[0].args, "run test:unit");
    }

    #[test]
    fn the_lockfile_picks_the_manager() {
        let dir = std::env::temp_dir().join(format!("kubiq-npm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        assert_eq!(manager(&dir), "npm");
        assert_eq!(Npm.discover(&dir)[0].args, "run dev");
        for (lock, program) in MANAGERS {
            std::fs::write(dir.join(lock), "").unwrap();
            assert_eq!(manager(&dir), program);
            assert_eq!(Npm.discover(&dir)[0].command, program);
            std::fs::remove_file(dir.join(lock)).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
