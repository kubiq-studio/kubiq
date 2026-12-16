//! cargo nextest. The id is `binary-id::test`, as nextest's JUnit report names it. Nextest runs
//! only when the project's `.config/nextest.toml` has a profile with a `[profile.X.junit]` table.
//! Nextest writes the JUnit file under `target/nextest/<profile>/`, so the command copies it to
//! the report path after the run and keeps the exit status. Detection cannot run
//! `cargo nextest --version`, so it trusts the config.

use serde_json::Value;

use super::cargo::cargo_roots;
use super::{at, extra_args, suite, words};
use crate::adapter::{Adapter, PlanContext};
use crate::shell::quote;
use crate::{
    Detection, Invocation, ProjectProbe, ReportFormat, ReportSource, Selector, TestItem, TestSuite,
    tree,
};

pub struct Nextest;

/// The first profile of the config in `root` that has a JUnit table, and that table's `path`.
pub(crate) fn junit_profile(probe: &dyn ProjectProbe, root: &str) -> Option<(String, String)> {
    let text = probe.read(&at(root, ".config/nextest.toml"))?;
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(profile) = line
            .strip_prefix("[profile.")
            .and_then(|l| l.strip_suffix(".junit]"))
        else {
            continue;
        };
        let mut path = "junit.xml".to_string();
        for l in lines.by_ref() {
            if l.starts_with('[') {
                break;
            }
            if let Some(v) = l
                .strip_prefix("path")
                .and_then(|v| v.trim_start().strip_prefix('='))
            {
                path = v.trim().trim_matches('"').to_string();
            }
        }
        return Some((profile.trim_matches('"').to_string(), path));
    }
    None
}

/// An id as its binary id and the test path. Nextest names a non-library binary `crate::kind/name`.
fn split_id(id: &str) -> (String, String) {
    let parts = tree::split_top(id, "::");
    let kinds = ["bin/", "test/", "example/", "bench/"];
    let n = if parts.len() > 1 && kinds.iter().any(|k| parts[1].starts_with(k)) {
        2
    } else {
        1
    };
    let n = n.min(parts.len());
    (parts[..n].join("::"), parts[n..].join("::"))
}

fn filter(ids: &[String]) -> String {
    ids.iter()
        .map(|id| {
            let (bin, test) = split_id(id);
            if test.is_empty() {
                format!("binary_id(={bin})")
            } else {
                format!("(binary_id(={bin}) & (test(={test}) | test(~{test}::)))")
            }
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

impl Adapter for Nextest {
    fn id(&self) -> &'static str {
        "nextest"
    }

    fn label(&self) -> &'static str {
        "cargo nextest"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        let mut out = Vec::new();
        for root in cargo_roots(probe) {
            if let Some((profile, path)) = junit_profile(probe, &root) {
                let mut params = vec![("profile", profile.as_str())];
                if path != "junit.xml" {
                    params.push(("junit_path", path.as_str()));
                }
                let reason = format!("JUnit profile {profile} in .config/nextest.toml");
                out.push(suite("nextest", &root, &params, &reason));
            }
        }
        out
    }

    fn discover_command(&self, suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        let mut w = vec!["cargo".to_string(), "nextest".into(), "list".into()];
        if let Some(m) = suite.params.get("module") {
            w.extend(["-p".into(), m.clone()]);
        }
        w.extend(["--message-format".into(), "json".into()]);
        Some(words(w))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let start = stdout.find('{').ok_or("no JSON in the nextest output")?;
        let v: Value = serde_json::from_str(&stdout[start..])
            .map_err(|e| format!("not a nextest list: {e}"))?;
        let suites = v
            .get("rust-suites")
            .and_then(Value::as_object)
            .ok_or("no rust-suites in the nextest list")?;
        let mut ids = Vec::new();
        for (key, s) in suites {
            let bin = s.get("binary-id").and_then(Value::as_str).unwrap_or(key);
            if let Some(cases) = s.get("testcases").and_then(Value::as_object) {
                ids.extend(cases.keys().map(|n| format!("{bin}::{n}")));
            }
        }
        Ok(tree::from_ids(ids.iter().map(String::as_str)))
    }

    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        report: &str,
        _ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        let profile = suite
            .params
            .get("profile")
            .ok_or("the nextest suite has no profile")?;
        let junit = suite
            .params
            .get("junit_path")
            .map_or("junit.xml", String::as_str);
        let mut w = vec![
            "cargo".to_string(),
            "nextest".into(),
            "run".into(),
            "--profile".into(),
            profile.clone(),
            "--no-fail-fast".into(),
        ];
        if let Some(m) = suite.params.get("module") {
            w.extend(["-p".into(), m.clone()]);
        }
        w.extend(extra_args(suite));
        if let Selector::Ids(ids) = selector {
            if ids.is_empty() {
                return Err("no test selected".into());
            }
            w.extend(["-E".into(), filter(ids)]);
        }
        let src = quote(&format!("target/nextest/{profile}/{junit}"));
        let command = format!("{}; r=$?; cp {src} {}; exit $r", words(w), quote(report));
        Ok(Invocation {
            command,
            format: ReportFormat::JunitXml,
            source: ReportSource::File,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::testutil::{MapProbe, suite_of};

    const CONFIG: &str = "[profile.default]\nretries = 0\n\n[profile.ci]\nfail-fast = false\n\n[profile.ci.junit]\npath = \"results/junit.xml\"\n";

    #[test]
    fn detects_junit_profile() {
        let p = MapProbe::new(&[("Cargo.toml", ""), (".config/nextest.toml", CONFIG)]);
        let d = Nextest.detect(&p);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].suite.params["profile"], "ci");
        assert_eq!(d[0].suite.params["junit_path"], "results/junit.xml");
        let p = MapProbe::new(&[
            ("Cargo.toml", ""),
            (".config/nextest.toml", "[profile.ci]\n"),
        ]);
        assert!(Nextest.detect(&p).is_empty());
        assert!(
            Nextest
                .detect(&MapProbe::new(&[("Cargo.toml", "")]))
                .is_empty()
        );
    }

    #[test]
    fn commands() {
        let ctx = PlanContext::default();
        let s = suite_of("nextest", &[("profile", "ci")]);
        assert_eq!(
            Nextest.discover_command(&s, &ctx).unwrap(),
            "cargo nextest list --message-format json"
        );
        let inv = Nextest
            .run_command(&s, &Selector::All, "/r.xml", &ctx)
            .unwrap();
        assert_eq!(
            inv.command,
            "cargo nextest run --profile ci --no-fail-fast; r=$?; cp target/nextest/ci/junit.xml /r.xml; exit $r"
        );
        let sel = Selector::Ids(vec!["my-crate::a::t".into(), "my-crate::bin/cli".into()]);
        let inv = Nextest.run_command(&s, &sel, "/r.xml", &ctx).unwrap();
        assert!(inv.command.contains(
            "-E '(binary_id(=my-crate) & (test(=a::t) | test(~a::t::))) | binary_id(=my-crate::bin/cli)'"
        ));
        assert_eq!(inv.source, ReportSource::File);
        assert!(
            Nextest
                .run_command(&suite_of("nextest", &[]), &Selector::All, "/r", &ctx)
                .is_err()
        );
    }

    #[test]
    fn parses_list() {
        let out = r#"{"rust-build-meta":{},"test-count":3,"rust-suites":{
"my-crate":{"binary-id":"my-crate","kind":"lib","testcases":{"a::t":{"ignored":false},"b":{"ignored":true}}},
"my-crate::bin/cli":{"binary-id":"my-crate::bin/cli","testcases":{"main_t":{}}}}}"#;
        let items = Nextest
            .parse_discovery(&suite_of("nextest", &[]), out)
            .unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert!(ids.contains(&"my-crate::a::t"));
        assert!(ids.contains(&"my-crate::b"));
        assert!(ids.contains(&"my-crate::bin/cli::main_t"));
        assert!(
            Nextest
                .parse_discovery(&suite_of("nextest", &[]), "{}")
                .is_err()
        );
    }
}
