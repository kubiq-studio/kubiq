//! `go test`. The id is `package/TestName[/sub]`, the package as its import path. The report is
//! test2json on standard output. One command runs each package and depth of the selection, because
//! `-run` takes one pattern per level.

use std::collections::BTreeMap;

use super::{chain_commands, extra_args, regex_escape, roots, suite, words};
use crate::adapter::{Adapter, PlanContext};
use crate::tree::{self, is_go_test_segment};
use crate::{
    Detection, Invocation, ProjectProbe, ReportFormat, ReportSource, Selector, TestItem, TestSuite,
};

pub struct Go;

fn scope(suite: &TestSuite) -> String {
    suite
        .params
        .get("module")
        .cloned()
        .unwrap_or_else(|| "./...".into())
}

/// An id as the package and the test path below it.
fn split_id(id: &str) -> (String, Vec<String>) {
    let segs: Vec<&str> = id.split('/').collect();
    match segs.iter().position(|s| is_go_test_segment(s)) {
        Some(t) => (
            segs[..t].join("/"),
            segs[t..].iter().map(|s| s.to_string()).collect(),
        ),
        None => (id.to_string(), Vec::new()),
    }
}

impl Adapter for Go {
    fn id(&self) -> &'static str {
        "go"
    }

    fn label(&self) -> &'static str {
        "go test"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        roots(probe)
            .into_iter()
            .filter(|r| probe.exists(&super::at(r, "go.mod")))
            .map(|r| suite("go", &r, &[], "go.mod"))
            .collect()
    }

    fn discover_command(&self, suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        let mut w = vec!["go".to_string(), "test".into()];
        w.extend(extra_args(suite));
        w.extend(["-list".into(), ".*".into(), scope(suite)]);
        Some(words(w))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let mut names: Vec<String> = Vec::new();
        let mut ids: Vec<String> = Vec::new();
        let mut failed = false;
        for line in stdout.lines() {
            let line = line.trim_end();
            if let Some(rest) = line.strip_prefix("ok ") {
                let pkg = rest.split_whitespace().next().unwrap_or("");
                ids.extend(names.drain(..).map(|n| format!("{pkg}/{n}")));
            } else if line.starts_with("? ") {
                names.clear();
            } else if line.starts_with("FAIL") || line.contains("build failed") {
                failed = true;
            } else if is_go_test_segment(line) && !line.contains(' ') {
                names.push(line.to_string());
            }
        }
        if ids.is_empty() && failed {
            return Err(stdout
                .lines()
                .find(|l| l.starts_with("FAIL"))
                .unwrap_or("")
                .to_string());
        }
        Ok(tree::from_ids(ids.iter().map(String::as_str)))
    }

    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        _report: &str,
        _ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        let head = |pkg: &str, run: Option<String>| {
            let mut w = vec![
                "go".to_string(),
                "test".into(),
                "-json".into(),
                "-count=1".into(),
            ];
            w.extend(extra_args(suite));
            if let Some(r) = run {
                w.extend(["-run".into(), r]);
            }
            w.push(pkg.to_string());
            words(w)
        };
        let commands = match selector {
            Selector::All => vec![head(&scope(suite), None)],
            Selector::Ids(ids) if ids.is_empty() => return Err("no test selected".into()),
            Selector::Ids(ids) => {
                // (package, depth) -> the names at each level
                let mut groups: BTreeMap<(String, usize), Vec<Vec<String>>> = BTreeMap::new();
                for id in ids {
                    let (pkg, path) = split_id(id);
                    groups.entry((pkg, path.len())).or_default().push(path);
                }
                groups
                    .into_iter()
                    .map(|((pkg, depth), paths)| {
                        let run = (depth > 0).then(|| {
                            (0..depth)
                                .map(|level| {
                                    let mut names: Vec<String> =
                                        paths.iter().map(|p| regex_escape(&p[level])).collect();
                                    names.sort();
                                    names.dedup();
                                    if names.len() == 1 {
                                        format!("^{}$", names[0])
                                    } else {
                                        format!("^({})$", names.join("|"))
                                    }
                                })
                                .collect::<Vec<_>>()
                                .join("/")
                        });
                        head(&pkg, run)
                    })
                    .collect()
            }
        };
        Ok(Invocation {
            command: chain_commands(&commands),
            format: ReportFormat::Test2Json,
            source: ReportSource::Stdout,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::testutil::{MapProbe, suite_of};

    #[test]
    fn detects() {
        let p = MapProbe::new(&[
            ("go.mod", "module x"),
            ("tools/go.mod", "module y"),
            ("web/a.js", ""),
        ]);
        let d = Go.detect(&p);
        assert_eq!(d.len(), 2);
        assert_eq!(d[1].suite.name, "go-tools");
    }

    #[test]
    fn commands() {
        let ctx = PlanContext::default();
        let s = suite_of("go", &[]);
        assert_eq!(
            Go.discover_command(&s, &ctx).unwrap(),
            "go test -list '.*' ./..."
        );
        let inv = Go.run_command(&s, &Selector::All, "", &ctx).unwrap();
        assert_eq!(inv.command, "go test -json -count=1 ./...");
        let s = suite_of("go", &[("module", "./cmd/..."), ("args", "-race")]);
        assert_eq!(
            Go.run_command(&s, &Selector::All, "", &ctx)
                .unwrap()
                .command,
            "go test -json -count=1 -race ./cmd/..."
        );
    }

    #[test]
    fn selection() {
        let ctx = PlanContext::default();
        let s = suite_of("go", &[]);
        let sel = Selector::Ids(vec![
            "ex.com/m/a/TestA".into(),
            "ex.com/m/a/TestB".into(),
            "ex.com/m/a/TestC/sub_1".into(),
            "ex.com/m/b".into(),
        ]);
        let inv = Go.run_command(&s, &sel, "", &ctx).unwrap();
        assert_eq!(
            inv.command,
            "go test -json -count=1 -run '^(TestA|TestB)$' ex.com/m/a; r=$?; \
go test -json -count=1 -run '^TestC$/^sub_1$' ex.com/m/a || r=$?; \
go test -json -count=1 ex.com/m/b || r=$?; exit $r"
        );
        assert_eq!(inv.source, ReportSource::Stdout);
        assert_eq!(inv.format, ReportFormat::Test2Json);
    }

    #[test]
    fn parses_listing() {
        let out = "TestA\nTestB\nok  \tex.com/m/a\t0.004s\n?   \tex.com/m/b\t[no test files]\nTestC\nok  \tex.com/m/c\t0.1s\n";
        let items = Go.parse_discovery(&suite_of("go", &[]), out).unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "ex.com/m/a",
                "ex.com/m/a/TestA",
                "ex.com/m/a/TestB",
                "ex.com/m/c",
                "ex.com/m/c/TestC"
            ]
        );
    }
}
