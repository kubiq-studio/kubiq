//! The base adapters, and the helpers they share.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::adapter::Adapter;
use crate::shell::quote;
use crate::{Detection, ProjectProbe, TestSuite};

mod cargo;
mod go;
mod jest;
mod nextest;
mod pytest;
mod vitest;

/// The base set, in detection order.
pub fn base() -> Vec<Arc<dyn Adapter>> {
    vec![
        Arc::new(pytest::Pytest),
        Arc::new(vitest::Vitest),
        Arc::new(jest::Jest),
        Arc::new(go::Go),
        Arc::new(nextest::Nextest),
        Arc::new(cargo::Cargo),
    ]
}

const SKIP_DIRS: [&str; 6] = ["node_modules", "target", "vendor", "dist", "build", "venv"];

/// The project root and each folder directly under it, as paths relative to the project root.
/// The root is `""`.
pub(crate) fn roots(probe: &dyn ProjectProbe) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut subs = probe.list("");
    subs.sort();
    out.extend(
        subs.into_iter()
            .filter(|n| !n.starts_with('.') && !SKIP_DIRS.contains(&n.as_str()))
            .filter(|n| !n.contains('.')),
    );
    out
}

/// `name` inside `root`.
pub(crate) fn at(root: &str, name: &str) -> String {
    if root.is_empty() {
        name.to_string()
    } else {
        format!("{root}/{name}")
    }
}

/// The first of `names` that exists in `root`.
pub(crate) fn first_existing<'a>(
    probe: &dyn ProjectProbe,
    root: &str,
    names: &[&'a str],
) -> Option<&'a str> {
    names.iter().copied().find(|n| probe.exists(&at(root, n)))
}

/// Whether the file `name` in `root` contains `needle`.
pub(crate) fn file_has(probe: &dyn ProjectProbe, root: &str, name: &str, needle: &str) -> bool {
    probe
        .read(&at(root, name))
        .is_some_and(|t| t.contains(needle))
}

/// A suite for `adapter` in `root`. The name is unique per adapter and root.
pub(crate) fn suite(adapter: &str, root: &str, params: &[(&str, &str)], reason: &str) -> Detection {
    let name = if root.is_empty() {
        adapter.to_string()
    } else {
        format!("{adapter}-{}", root.replace('/', "-"))
    };
    let where_ = if root.is_empty() { "the root" } else { root };
    Detection {
        suite: TestSuite {
            name,
            adapter: adapter.to_string(),
            root: root.to_string(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            vars: BTreeMap::new(),
        },
        reason: format!("{reason} in {where_}"),
    }
}

/// The extra arguments of the suite, one word each.
pub(crate) fn extra_args(suite: &TestSuite) -> Vec<String> {
    suite
        .params
        .get("args")
        .map(|a| a.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

/// A command line from words, each quoted.
pub(crate) fn words<S: AsRef<str>>(parts: impl IntoIterator<Item = S>) -> String {
    parts
        .into_iter()
        .map(|p| quote(p.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Several commands as one line that runs all and exits with the first failing status.
pub(crate) fn chain_commands(cmds: &[String]) -> String {
    match cmds {
        [one] => one.clone(),
        [first, rest @ ..] => {
            let mut s = format!("{first}; r=$?");
            for c in rest {
                s.push_str(&format!("; {c} || r=$?"));
            }
            s.push_str("; exit $r");
            s
        }
        [] => String::new(),
    }
}

/// Escape a literal for a regular expression.
pub(crate) fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The Node package manager of a suite root, from its lockfile, else the project root's.
pub(crate) fn package_manager(probe: &dyn ProjectProbe, root: &str) -> &'static str {
    const LOCKS: [(&str, &str); 5] = [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("bun.lockb", "bun"),
        ("bun.lock", "bun"),
        ("package-lock.json", "npm"),
    ];
    for r in [root, ""] {
        if let Some((_, pm)) = LOCKS.iter().find(|(f, _)| probe.exists(&at(r, f))) {
            return pm;
        }
    }
    "npm"
}

/// The words that run a package binary: `npx`, `pnpm exec`, `yarn`, `bunx`.
pub(crate) fn node_exec(suite: &TestSuite) -> Vec<&'static str> {
    match suite.params.get("package_manager").map(String::as_str) {
        Some("pnpm") => vec!["pnpm", "exec"],
        Some("yarn") => vec!["yarn"],
        Some("bun") => vec!["bunx"],
        _ => vec!["npx"],
    }
}

/// Sed that turns the absolute paths a Node tool prints into paths relative to the suite root.
pub(crate) const REL_SED: &str = "sed \"s|$PWD/||g\"";

/// The selection of a Node suite: the files, and a name pattern when every id is a single test.
/// An id is `file`, or `file > describe > test`.
pub(crate) fn node_selection(ids: &[String]) -> (Vec<String>, Option<String>) {
    let mut files: Vec<String> = Vec::new();
    let mut names = Vec::new();
    let mut all_tests = true;
    for id in ids {
        let parts = crate::tree::split_top(id, " > ");
        if !files.iter().any(|f| f == parts[0]) {
            files.push(parts[0].to_string());
        }
        if parts.len() > 1 {
            names.push(format!("^{}$", regex_escape(&parts[1..].join(" "))));
        } else {
            all_tests = false;
        }
    }
    let pattern = (all_tests && !names.is_empty()).then(|| {
        if names.len() == 1 {
            names.remove(0)
        } else {
            let inner: Vec<_> = names
                .iter()
                .map(|n| n.trim_start_matches('^').trim_end_matches('$').to_string())
                .collect();
            format!("^({})$", inner.join("|"))
        }
    });
    (files, pattern)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::collections::BTreeMap;

    use crate::ProjectProbe;

    /// A probe over a map of path to content.
    pub struct MapProbe(pub BTreeMap<String, String>);

    impl MapProbe {
        pub fn new(files: &[(&str, &str)]) -> MapProbe {
            MapProbe(
                files
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            )
        }
    }

    impl ProjectProbe for MapProbe {
        fn exists(&self, rel: &str) -> bool {
            self.0.contains_key(rel) || self.0.keys().any(|k| k.starts_with(&format!("{rel}/")))
        }
        fn read(&self, rel: &str) -> Option<String> {
            self.0.get(rel).cloned()
        }
        fn list(&self, rel: &str) -> Vec<String> {
            let prefix = if rel.is_empty() {
                String::new()
            } else {
                format!("{rel}/")
            };
            let mut out: Vec<String> = self
                .0
                .keys()
                .filter_map(|k| k.strip_prefix(&prefix))
                .map(|k| k.split('/').next().unwrap().to_string())
                .collect();
            out.dedup();
            out
        }
    }

    pub fn suite_of(adapter: &str, params: &[(&str, &str)]) -> crate::TestSuite {
        crate::TestSuite {
            name: adapter.into(),
            adapter: adapter.into(),
            root: String::new(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            vars: BTreeMap::new(),
        }
    }
}
