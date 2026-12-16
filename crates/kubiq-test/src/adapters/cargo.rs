//! `cargo test`. The id is the test path as libtest prints it, `module::test`. The report is
//! libtest's text on standard output. libtest filters by substring or, with `--exact`, by whole
//! name, and a selection id may name a module. So a set of ids runs twice: once exact for the
//! tests, once as `id::` for the tests below a module.

use super::{at, chain_commands, extra_args, roots, suite, words};
use crate::adapter::{Adapter, PlanContext};
use crate::{
    Detection, Invocation, ProjectProbe, ReportFormat, ReportSource, Selector, TestItem, TestSuite,
    tree,
};

pub struct Cargo;

/// The folders with a `Cargo.toml`: the root, else the folders under it.
pub(crate) fn cargo_roots(probe: &dyn ProjectProbe) -> Vec<String> {
    let all: Vec<String> = roots(probe)
        .into_iter()
        .filter(|r| probe.exists(&at(r, "Cargo.toml")))
        .collect();
    if all.first().is_some_and(String::is_empty) {
        vec![String::new()]
    } else {
        all
    }
}

fn package_args(suite: &TestSuite) -> Vec<String> {
    match suite.params.get("module") {
        Some(m) => vec!["-p".into(), m.clone()],
        None => Vec::new(),
    }
}

impl Adapter for Cargo {
    fn id(&self) -> &'static str {
        "cargo"
    }

    fn label(&self) -> &'static str {
        "cargo test"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        cargo_roots(probe)
            .into_iter()
            .filter(|r| super::nextest::junit_profile(probe, r).is_none())
            .map(|r| suite("cargo", &r, &[], "Cargo.toml"))
            .collect()
    }

    fn discover_command(&self, suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        let mut w = vec!["cargo".to_string(), "test".into()];
        w.extend(package_args(suite));
        w.extend(extra_args(suite));
        w.extend([
            "--".into(),
            "--list".into(),
            "--format".into(),
            "terse".into(),
        ]);
        Some(words(w))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let ids: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.trim_end().strip_suffix(": test"))
            .collect();
        if ids.is_empty() && stdout.contains("error") {
            return Err(stdout
                .lines()
                .find(|l| l.contains("error"))
                .unwrap_or("")
                .to_string());
        }
        Ok(tree::from_ids(ids))
    }

    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        _report: &str,
        _ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        let head = || {
            let mut w = vec!["cargo".to_string(), "test".into()];
            w.extend(package_args(suite));
            w.extend(extra_args(suite));
            w
        };
        let commands = match selector {
            Selector::All => vec![words(head())],
            Selector::Ids(ids) if ids.is_empty() => return Err("no test selected".into()),
            Selector::Ids(ids) => {
                let mut exact = head();
                exact.extend(["--".into(), "--exact".into()]);
                exact.extend(ids.iter().cloned());
                let mut below = head();
                below.push("--".into());
                below.extend(ids.iter().map(|i| format!("{i}::")));
                vec![words(exact), words(below)]
            }
        };
        Ok(Invocation {
            command: chain_commands(&commands),
            format: ReportFormat::LibtestText,
            source: ReportSource::Stdout,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::testutil::{MapProbe, suite_of};

    #[test]
    fn detects_root_only_for_a_workspace() {
        let p = MapProbe::new(&[("Cargo.toml", "[workspace]"), ("crates/a/Cargo.toml", "")]);
        let d = Cargo.detect(&p);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].suite.root, "");
        let p = MapProbe::new(&[("svc/Cargo.toml", ""), ("README.md", "")]);
        assert_eq!(Cargo.detect(&p)[0].suite.root, "svc");
    }

    #[test]
    fn yields_to_nextest() {
        let p = MapProbe::new(&[
            ("Cargo.toml", ""),
            (
                ".config/nextest.toml",
                "[profile.ci.junit]\npath = \"junit.xml\"\n",
            ),
        ]);
        assert!(Cargo.detect(&p).is_empty());
        let p = MapProbe::new(&[
            ("Cargo.toml", ""),
            (".config/nextest.toml", "[profile.ci]\nretries = 1\n"),
        ]);
        assert_eq!(Cargo.detect(&p).len(), 1);
    }

    #[test]
    fn commands() {
        let ctx = PlanContext::default();
        let s = suite_of("cargo", &[("module", "kubiq-db")]);
        assert_eq!(
            Cargo.discover_command(&s, &ctx).unwrap(),
            "cargo test -p kubiq-db -- --list --format terse"
        );
        let inv = Cargo.run_command(&s, &Selector::All, "", &ctx).unwrap();
        assert_eq!(inv.command, "cargo test -p kubiq-db");
        let sel = Selector::Ids(vec!["a::t1".into(), "b".into()]);
        let s = suite_of("cargo", &[("args", "--lib")]);
        let inv = Cargo.run_command(&s, &sel, "", &ctx).unwrap();
        assert_eq!(
            inv.command,
            "cargo test --lib -- --exact a::t1 b; r=$?; cargo test --lib -- a::t1:: b:: || r=$?; exit $r"
        );
        assert_eq!(inv.format, ReportFormat::LibtestText);
        assert_eq!(inv.source, ReportSource::Stdout);
    }

    #[test]
    fn parses_listing() {
        let out = "util::tests::adds: test\nio::reads: test\nbench_x: benchmark\n\n2 tests, 1 benchmark\n";
        let items = Cargo.parse_discovery(&suite_of("cargo", &[]), out).unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "util",
                "util::tests",
                "util::tests::adds",
                "io",
                "io::reads"
            ]
        );
        assert!(
            Cargo
                .parse_discovery(&suite_of("cargo", &[]), "error: could not compile")
                .is_err()
        );
    }
}
