//! vitest. The id is `file > describe > test`, the file relative to the suite root. The report is
//! JUnit XML. A set of ids runs as files, and with `-t` when every id is one test.

use serde_json::Value;

use super::{
    REL_SED, at, extra_args, file_has, first_existing, node_exec, node_selection, package_manager,
    roots, suite, words,
};
use crate::adapter::{Adapter, PlanContext};
use crate::{
    Detection, Invocation, ProjectProbe, ReportFormat, ReportSource, Selector, TestItem, TestSuite,
    tree,
};

pub struct Vitest;

const CONFIGS: [&str; 6] = [
    "vitest.config.ts",
    "vitest.config.js",
    "vitest.config.mjs",
    "vitest.config.mts",
    "vitest.config.cjs",
    "vitest.config.cts",
];

impl Adapter for Vitest {
    fn id(&self) -> &'static str {
        "vitest"
    }

    fn label(&self) -> &'static str {
        "vitest"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        let mut out = Vec::new();
        for root in roots(probe) {
            if !probe.exists(&at(&root, "package.json")) {
                continue;
            }
            let reason = if let Some(f) = first_existing(probe, &root, &CONFIGS) {
                f.to_string()
            } else if file_has(probe, &root, "package.json", "\"vitest\":") {
                "vitest dependency".to_string()
            } else {
                continue;
            };
            let pm = package_manager(probe, &root);
            out.push(suite("vitest", &root, &[("package_manager", pm)], &reason));
        }
        out
    }

    fn discover_command(&self, suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        let mut w: Vec<String> = node_exec(suite).into_iter().map(String::from).collect();
        w.extend(["vitest".into(), "list".into(), "--json".into()]);
        w.extend(extra_args(suite));
        Some(format!("{} | {REL_SED}", words(w)))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let start = stdout
            .find('[')
            .ok_or("no JSON list in the vitest output")?;
        let list: Vec<Value> = serde_json::from_str(&stdout[start..])
            .map_err(|e| format!("not a vitest list: {e}"))?;
        let ids: Vec<String> = list
            .iter()
            .filter_map(|v| {
                let file = v.get("file")?.as_str()?;
                let name = v.get("name").and_then(Value::as_str).unwrap_or("");
                Some(if name.is_empty() {
                    file.to_string()
                } else {
                    format!("{file} > {name}")
                })
            })
            .collect();
        Ok(tree::from_ids(ids.iter().map(String::as_str)))
    }

    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        report: &str,
        _ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        let mut w: Vec<String> = node_exec(suite).into_iter().map(String::from).collect();
        w.extend([
            "vitest".into(),
            "run".into(),
            "--reporter=junit".into(),
            format!("--outputFile={report}"),
        ]);
        w.extend(extra_args(suite));
        if let Selector::Ids(ids) = selector {
            if ids.is_empty() {
                return Err("no test selected".into());
            }
            let (files, pattern) = node_selection(ids);
            w.extend(files);
            if let Some(p) = pattern {
                w.extend(["-t".into(), p]);
            }
        }
        Ok(Invocation {
            command: words(w),
            format: ReportFormat::JunitXml,
            source: ReportSource::File,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::testutil::{MapProbe, suite_of};

    #[test]
    fn detects_with_package_manager() {
        let p = MapProbe::new(&[
            ("package.json", "{\"devDependencies\":{\"vitest\":\"^2\"}}"),
            ("pnpm-lock.yaml", ""),
            ("app/package.json", "{}"),
            ("app/vitest.config.ts", ""),
        ]);
        let d = Vitest.detect(&p);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].suite.params["package_manager"], "pnpm");
        assert_eq!(d[1].suite.name, "vitest-app");
        assert_eq!(d[1].suite.params["package_manager"], "pnpm");
        assert!(
            Vitest
                .detect(&MapProbe::new(&[("package.json", "{}")]))
                .is_empty()
        );
    }

    #[test]
    fn commands() {
        let s = suite_of("vitest", &[("package_manager", "pnpm")]);
        let ctx = PlanContext::default();
        assert_eq!(
            Vitest.discover_command(&s, &ctx).unwrap(),
            "pnpm exec vitest list --json | sed \"s|$PWD/||g\""
        );
        let inv = Vitest
            .run_command(&s, &Selector::All, "/r.xml", &ctx)
            .unwrap();
        assert_eq!(
            inv.command,
            "pnpm exec vitest run --reporter=junit --outputFile=/r.xml"
        );
        let sel = Selector::Ids(vec![
            "src/a.test.ts > sum > adds".into(),
            "src/a.test.ts > sum > neg > sub".into(),
        ]);
        let s = suite_of("vitest", &[]);
        let inv = Vitest.run_command(&s, &sel, "/r.xml", &ctx).unwrap();
        assert_eq!(
            inv.command,
            "npx vitest run --reporter=junit --outputFile=/r.xml src/a.test.ts -t '^(sum adds|sum neg sub)$'"
        );
        let sel = Selector::Ids(vec!["src/a.test.ts".into(), "src/b.test.ts > x".into()]);
        let inv = Vitest.run_command(&s, &sel, "/r.xml", &ctx).unwrap();
        assert!(!inv.command.contains("-t"));
        assert!(inv.command.ends_with("src/a.test.ts src/b.test.ts"));
    }

    #[test]
    fn parses_list() {
        let out = r#"[{"name":"sum > adds","file":"src/a.test.ts"},{"name":"top","file":"src/b.test.ts"}]"#;
        let items = Vitest
            .parse_discovery(&suite_of("vitest", &[]), out)
            .unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "src/a.test.ts",
                "src/a.test.ts > sum",
                "src/a.test.ts > sum > adds",
                "src/b.test.ts",
                "src/b.test.ts > top"
            ]
        );
        assert!(
            Vitest
                .parse_discovery(&suite_of("vitest", &[]), "oops")
                .is_err()
        );
    }
}
