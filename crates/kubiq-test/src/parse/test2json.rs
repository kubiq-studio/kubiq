//! `go test -json` (test2json): one JSON event per line. A line that is not JSON (a build error,
//! a `go` message) is skipped. The id is `package/TestName[/sub]`.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use super::{file_line, first_line, secs_to_ms};
use crate::{Status, TestResult};

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "Action")]
    action: String,
    #[serde(rename = "Package", default)]
    package: String,
    #[serde(rename = "Test", default)]
    test: Option<String>,
    #[serde(rename = "Elapsed", default)]
    elapsed: Option<f64>,
    #[serde(rename = "Output", default)]
    output: Option<String>,
}

pub fn parse(text: &str) -> Result<Vec<TestResult>, String> {
    let mut output: HashMap<(String, String), String> = HashMap::new();
    let mut pkg_output: HashMap<String, String> = HashMap::new();
    let mut results = Vec::new();
    let mut with_tests: HashSet<String> = HashSet::new();
    let mut seen = false;
    for line in text.lines() {
        let Ok(ev) = serde_json::from_str::<Event>(line.trim()) else {
            continue;
        };
        seen = true;
        let Some(test) = ev.test.clone() else {
            match ev.action.as_str() {
                "output" => pkg_output
                    .entry(ev.package.clone())
                    .or_default()
                    .push_str(ev.output.as_deref().unwrap_or("")),
                "fail" if !with_tests.contains(&ev.package) => {
                    let out = pkg_output.remove(&ev.package).unwrap_or_default();
                    results.push(TestResult {
                        id: ev.package.clone(),
                        label: ev.package.clone(),
                        status: Status::Errored,
                        duration_ms: ev.elapsed.and_then(secs_to_ms),
                        message: Some(first_line(&out)).filter(|m| !m.is_empty()),
                        expected: None,
                        actual: None,
                        location: None,
                        stack: None,
                        output: Some(out).filter(|o| !o.is_empty()),
                    });
                }
                _ => {}
            }
            continue;
        };
        let key = (ev.package.clone(), test.clone());
        let status = match ev.action.as_str() {
            "output" => {
                output
                    .entry(key)
                    .or_default()
                    .push_str(ev.output.as_deref().unwrap_or(""));
                continue;
            }
            "pass" => Status::Passed,
            "fail" => Status::Failed,
            "skip" => Status::Skipped,
            _ => continue,
        };
        with_tests.insert(ev.package.clone());
        let out = output.remove(&key).unwrap_or_default();
        let body: String = out
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !(t.starts_with("=== ")
                    || t.starts_with("--- ")
                    || t.starts_with("PASS")
                    || t.starts_with("FAIL"))
            })
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n");
        let location = body.lines().find_map(file_line);
        let failing = status == Status::Failed;
        results.push(TestResult {
            id: format!("{}/{}", ev.package, test),
            label: test.rsplit('/').next().unwrap_or(&test).to_string(),
            status,
            duration_ms: ev.elapsed.and_then(secs_to_ms),
            message: failing.then(|| first_line(&body)).filter(|m| !m.is_empty()),
            expected: None,
            actual: None,
            location,
            stack: None,
            output: Some(out).filter(|o| !o.trim().is_empty()),
        });
    }
    if !seen && !text.trim().is_empty() {
        return Err(format!("no test2json event found: {}", first_line(text)));
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUN: &str = r#"{"Action":"start","Package":"ex.com/m/pkg"}
{"Action":"run","Package":"ex.com/m/pkg","Test":"TestA"}
{"Action":"output","Package":"ex.com/m/pkg","Test":"TestA","Output":"=== RUN   TestA\n"}
{"Action":"output","Package":"ex.com/m/pkg","Test":"TestA","Output":"--- PASS: TestA (0.00s)\n"}
{"Action":"pass","Package":"ex.com/m/pkg","Test":"TestA","Elapsed":0.01}
{"Action":"run","Package":"ex.com/m/pkg","Test":"TestB"}
{"Action":"run","Package":"ex.com/m/pkg","Test":"TestB/sub_one"}
{"Action":"output","Package":"ex.com/m/pkg","Test":"TestB/sub_one","Output":"    b_test.go:12: got 1, want 2\n"}
{"Action":"fail","Package":"ex.com/m/pkg","Test":"TestB/sub_one","Elapsed":0}
{"Action":"fail","Package":"ex.com/m/pkg","Test":"TestB","Elapsed":0.25}
{"Action":"skip","Package":"ex.com/m/pkg","Test":"TestC","Elapsed":0}
{"Action":"fail","Package":"ex.com/m/pkg","Elapsed":0.3}
"#;

    #[test]
    fn parses_events() {
        let r = parse(RUN).unwrap();
        let ids: Vec<_> = r.iter().map(|x| (x.id.as_str(), x.status)).collect();
        assert_eq!(
            ids,
            [
                ("ex.com/m/pkg/TestA", Status::Passed),
                ("ex.com/m/pkg/TestB/sub_one", Status::Failed),
                ("ex.com/m/pkg/TestB", Status::Failed),
                ("ex.com/m/pkg/TestC", Status::Skipped),
            ]
        );
        assert_eq!(r[0].duration_ms, Some(10));
        assert_eq!(r[1].label, "sub_one");
        assert_eq!(r[1].message.as_deref(), Some("b_test.go:12: got 1, want 2"));
        assert_eq!(r[1].location.as_ref().unwrap().line, Some(12));
    }

    #[test]
    fn build_failure_is_an_error() {
        let t = "{\"Action\":\"output\",\"Package\":\"p\",\"Output\":\"p/a.go:3:1: syntax error\\n\"}\n{\"Action\":\"fail\",\"Package\":\"p\",\"Elapsed\":0}\n";
        let r = parse(t).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].status, Status::Errored);
        assert_eq!(r[0].id, "p");
    }

    #[test]
    fn garbage_is_err() {
        assert!(parse("hello\nworld").is_err());
        assert_eq!(parse("").unwrap(), vec![]);
    }
}
