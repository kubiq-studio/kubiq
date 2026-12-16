//! jest. The id is `file > describe > test`, the file relative to the suite root. Jest prints
//! absolute paths, so the commands run `sed` to make them relative. The tree has the files from
//! `--listTests`. The test names fill in from the results.

use super::{
    REL_SED, at, extra_args, file_has, first_existing, node_exec, node_selection, package_manager,
    roots, suite, words,
};
use crate::adapter::{Adapter, PlanContext};
use crate::shell::quote;
use crate::{
    Detection, Invocation, ItemKind, Location, ProjectProbe, ReportFormat, ReportSource, Selector,
    TestItem, TestSuite,
};

pub struct Jest;

const CONFIGS: [&str; 5] = [
    "jest.config.js",
    "jest.config.ts",
    "jest.config.mjs",
    "jest.config.cjs",
    "jest.config.json",
];

impl Adapter for Jest {
    fn id(&self) -> &'static str {
        "jest"
    }

    fn label(&self) -> &'static str {
        "jest"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        let mut out = Vec::new();
        for root in roots(probe) {
            if !probe.exists(&at(&root, "package.json")) {
                continue;
            }
            let reason = if let Some(f) = first_existing(probe, &root, &CONFIGS) {
                f.to_string()
            } else if file_has(probe, &root, "package.json", "\"jest\":")
                && !file_has(probe, &root, "package.json", "\"vitest\":")
            {
                "jest dependency".to_string()
            } else {
                continue;
            };
            let pm = package_manager(probe, &root);
            out.push(suite("jest", &root, &[("package_manager", pm)], &reason));
        }
        out
    }

    fn discover_command(&self, suite: &TestSuite, _ctx: &PlanContext) -> Option<String> {
        let mut w: Vec<String> = node_exec(suite).into_iter().map(String::from).collect();
        w.extend(["jest".into(), "--listTests".into()]);
        w.extend(extra_args(suite));
        Some(format!("{} | {REL_SED}", words(w)))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let files: Vec<&str> = stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains(' '))
            .collect();
        if files.is_empty() && !stdout.trim().is_empty() {
            return Err(stdout.lines().next().unwrap_or("").trim().to_string());
        }
        Ok(files
            .into_iter()
            .map(|f| TestItem {
                id: f.to_string(),
                label: f.rsplit('/').next().unwrap_or(f).to_string(),
                kind: ItemKind::File,
                parent: None,
                location: Some(Location {
                    file: f.to_string(),
                    line: None,
                }),
            })
            .collect())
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
            "jest".into(),
            "--json".into(),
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
        let (r, tmp) = (quote(report), quote(&format!("{report}.rel")));
        let command = format!(
            "{}; r=$?; {REL_SED} {r} > {tmp} && mv {tmp} {r}; exit $r",
            words(w)
        );
        Ok(Invocation {
            command,
            format: ReportFormat::JestJson,
            source: ReportSource::File,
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
            ("package.json", "{\"jest\": {\"verbose\": true}}"),
            ("yarn.lock", ""),
            ("lib/package.json", "{}"),
            ("lib/jest.config.js", ""),
        ]);
        let d = Jest.detect(&p);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].suite.params["package_manager"], "yarn");
        assert_eq!(d[1].suite.root, "lib");
        let both = MapProbe::new(&[("package.json", "{\"vitest\":\"1\",\"jest\":\"1\"}")]);
        assert!(Jest.detect(&both).is_empty());
    }

    #[test]
    fn commands() {
        let s = suite_of("jest", &[("package_manager", "bun")]);
        let ctx = PlanContext::default();
        assert_eq!(
            Jest.discover_command(&s, &ctx).unwrap(),
            "bunx jest --listTests | sed \"s|$PWD/||g\""
        );
        let sel = Selector::Ids(vec!["src/a.test.ts > sum > adds".into()]);
        let inv = Jest.run_command(&s, &sel, "/r.json", &ctx).unwrap();
        assert_eq!(
            inv.command,
            "bunx jest --json --outputFile=/r.json src/a.test.ts -t '^sum adds$'; r=$?; sed \"s|$PWD/||g\" /r.json > /r.json.rel && mv /r.json.rel /r.json; exit $r"
        );
        assert_eq!(inv.format, ReportFormat::JestJson);
        assert_eq!(inv.source, ReportSource::File);
    }

    #[test]
    fn parses_listing() {
        let items = Jest
            .parse_discovery(&suite_of("jest", &[]), "src/a.test.ts\nsrc/b/c.test.ts\n")
            .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].label, "c.test.ts");
        assert_eq!(items[1].kind, ItemKind::File);
    }
}
