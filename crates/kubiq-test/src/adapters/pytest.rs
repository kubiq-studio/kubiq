//! pytest. The id is the node id `path::Class::test[param]`. The report is JUnit XML in the
//! `xunit1` family, which carries the `file` and `line` of each testcase.

use super::{extra_args, file_has, first_existing, roots, suite, words};
use crate::adapter::{Adapter, PlanContext};
use crate::{
    Detection, Invocation, ProjectProbe, ReportFormat, ReportSource, Selector, TestItem, TestSuite,
    tree,
};

pub struct Pytest;

impl Pytest {
    fn base(suite: &TestSuite, ctx: &PlanContext) -> Vec<String> {
        let mut w = match &ctx.python {
            Some(py) => vec![py.clone(), "-m".into(), "pytest".into()],
            None => vec!["pytest".into()],
        };
        w.extend(suite.params.get("module").cloned());
        w
    }
}

impl Adapter for Pytest {
    fn id(&self) -> &'static str {
        "pytest"
    }

    fn label(&self) -> &'static str {
        "pytest"
    }

    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        let mut out = Vec::new();
        for root in roots(probe) {
            let reason =
                if let Some(f) = first_existing(probe, &root, &["pytest.ini", "conftest.py"]) {
                    Some(f.to_string())
                } else if file_has(probe, &root, "pyproject.toml", "[tool.pytest.ini_options]") {
                    Some("[tool.pytest.ini_options] in pyproject.toml".to_string())
                } else if file_has(probe, &root, "tox.ini", "[pytest]")
                    || file_has(probe, &root, "setup.cfg", "[tool:pytest]")
                {
                    Some("pytest section in tox.ini or setup.cfg".to_string())
                } else if ["pyproject.toml", "requirements.txt", "requirements-dev.txt"]
                    .iter()
                    .any(|f| file_has(probe, &root, f, "pytest"))
                {
                    Some("pytest dependency".to_string())
                } else {
                    None
                };
            if let Some(r) = reason {
                out.push(suite("pytest", &root, &[], &r));
            }
        }
        out
    }

    fn discover_command(&self, suite: &TestSuite, ctx: &PlanContext) -> Option<String> {
        let mut w = Self::base(suite, ctx);
        w.extend(["--collect-only".into(), "-q".into()]);
        w.extend(extra_args(suite));
        Some(words(w))
    }

    fn parse_discovery(&self, _suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String> {
        let ids: Vec<&str> = stdout
            .lines()
            .map(str::trim)
            .filter(|l| l.contains("::"))
            .filter(|l| !l.starts_with("ERROR") && !l.starts_with("FAILED") && !l.starts_with('='))
            .collect();
        if ids.is_empty() && stdout.contains("ERROR") {
            return Err(stdout
                .lines()
                .find(|l| l.contains("ERROR"))
                .unwrap_or("")
                .trim()
                .to_string());
        }
        let mut items = tree::from_ids(ids.iter().copied());
        for item in &mut items {
            let file = item.id.split("::").next().unwrap_or("");
            if !file.is_empty() {
                item.location = Some(crate::Location {
                    file: file.to_string(),
                    line: None,
                });
            }
        }
        Ok(items)
    }

    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        report: &str,
        ctx: &PlanContext,
    ) -> Result<Invocation, String> {
        let mut w = Self::base(suite, ctx);
        w.extend([
            "-o".into(),
            "junit_family=xunit1".into(),
            format!("--junitxml={report}"),
        ]);
        w.extend(extra_args(suite));
        if let Selector::Ids(ids) = selector {
            if ids.is_empty() {
                return Err("no test selected".into());
            }
            w.extend(ids.iter().cloned());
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
    fn detects_root_and_subfolder() {
        let p = MapProbe::new(&[
            ("pytest.ini", "[pytest]"),
            (
                "svc/pyproject.toml",
                "[tool.pytest.ini_options]\naddopts='-q'",
            ),
            ("web/package.json", "{}"),
        ]);
        let d = Pytest.detect(&p);
        let names: Vec<_> = d.iter().map(|d| d.suite.name.as_str()).collect();
        assert_eq!(names, ["pytest", "pytest-svc"]);
        assert_eq!(d[1].suite.root, "svc");
    }

    #[test]
    fn detects_by_dependency() {
        let p = MapProbe::new(&[("requirements.txt", "flask\npytest>=8")]);
        assert_eq!(Pytest.detect(&p).len(), 1);
        assert!(
            Pytest
                .detect(&MapProbe::new(&[("requirements.txt", "flask")]))
                .is_empty()
        );
    }

    #[test]
    fn commands() {
        let s = suite_of(
            "pytest",
            &[("module", "tests/unit"), ("args", "-x -k fast")],
        );
        let ctx = PlanContext::default();
        assert_eq!(
            Pytest.discover_command(&s, &ctx).unwrap(),
            "pytest tests/unit --collect-only -q -x -k fast"
        );
        let inv = Pytest
            .run_command(&s, &Selector::All, "/tmp/r.xml", &ctx)
            .unwrap();
        assert_eq!(
            inv.command,
            "pytest tests/unit -o junit_family=xunit1 --junitxml=/tmp/r.xml -x -k fast"
        );
        assert_eq!(inv.format, ReportFormat::JunitXml);
        assert_eq!(inv.source, ReportSource::File);
    }

    #[test]
    fn selection_uses_ids_and_python() {
        let s = suite_of("pytest", &[]);
        let ctx = PlanContext {
            python: Some("/p/.venv/bin/python".into()),
        };
        let sel = Selector::Ids(vec!["tests/a.py::T::t[1 2]".into(), "tests/b.py".into()]);
        let inv = Pytest.run_command(&s, &sel, "/r.xml", &ctx).unwrap();
        assert_eq!(
            inv.command,
            "/p/.venv/bin/python -m pytest -o junit_family=xunit1 --junitxml=/r.xml 'tests/a.py::T::t[1 2]' tests/b.py"
        );
        assert!(
            Pytest
                .run_command(&s, &Selector::Ids(vec![]), "/r", &ctx)
                .is_err()
        );
    }

    #[test]
    fn parses_discovery() {
        let out = "tests/test_a.py::TestX::test_one\ntests/test_a.py::test_two[a b]\n\n2 tests collected in 0.01s\n";
        let items = Pytest
            .parse_discovery(&suite_of("pytest", &[]), out)
            .unwrap();
        let ids: Vec<_> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "tests/test_a.py",
                "tests/test_a.py::TestX",
                "tests/test_a.py::TestX::test_one",
                "tests/test_a.py::test_two[a b]"
            ]
        );
        assert!(
            Pytest
                .parse_discovery(&suite_of("pytest", &[]), "ERROR collecting tests/a.py")
                .is_err()
        );
    }
}
