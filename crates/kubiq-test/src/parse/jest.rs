//! Jest's `--json` report. The id is `relativeFile > describe > test`. The file name is as jest
//! gives it. The jest adapter makes it relative to the suite root in the command.

use serde::Deserialize;

use super::first_line;
use crate::{Location, Status, TestResult};

#[derive(Deserialize)]
struct Report {
    #[serde(rename = "testResults")]
    test_results: Vec<Suite>,
}

#[derive(Deserialize)]
struct Suite {
    #[serde(default)]
    name: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(rename = "assertionResults", default)]
    assertions: Vec<Assertion>,
}

#[derive(Deserialize)]
struct Assertion {
    #[serde(rename = "ancestorTitles", default)]
    ancestors: Vec<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(rename = "failureMessages", default)]
    failures: Vec<String>,
    #[serde(default)]
    location: Option<Loc>,
}

#[derive(Deserialize)]
struct Loc {
    line: Option<u32>,
}

pub fn parse(text: &str) -> Result<Vec<TestResult>, String> {
    let start = text.find('{').unwrap_or(0);
    let report: Report =
        serde_json::from_str(&text[start..]).map_err(|e| format!("not a jest JSON report: {e}"))?;
    let mut out = Vec::new();
    for suite in report.test_results {
        if suite.assertions.is_empty() && suite.status == "failed" {
            out.push(TestResult {
                id: suite.name.clone(),
                label: suite.name.clone(),
                status: Status::Errored,
                duration_ms: None,
                message: Some(first_line(&suite.message)).filter(|m| !m.is_empty()),
                expected: None,
                actual: None,
                location: None,
                stack: Some(suite.message).filter(|m| !m.is_empty()),
                output: None,
            });
            continue;
        }
        for a in suite.assertions {
            let mut id = suite.name.clone();
            for t in a.ancestors.iter().chain(std::iter::once(&a.title)) {
                id.push_str(" > ");
                id.push_str(t);
            }
            let status = match a.status.as_str() {
                "passed" => Status::Passed,
                "failed" => Status::Failed,
                _ => Status::Skipped,
            };
            let failure = a.failures.join("\n");
            out.push(TestResult {
                id,
                label: a.title,
                status,
                duration_ms: a.duration.filter(|d| *d >= 0.0).map(|d| d.round() as u64),
                message: Some(first_line(&failure)).filter(|m| !m.is_empty()),
                expected: None,
                actual: None,
                location: a.location.map(|l| Location {
                    file: suite.name.clone(),
                    line: l.line,
                }),
                stack: Some(failure).filter(|m| !m.is_empty()),
                output: None,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"{"numTotalTests":3,"success":false,"testResults":[
{"name":"src/sum.test.ts","status":"failed","message":"","assertionResults":[
 {"ancestorTitles":["sum"],"title":"adds","status":"passed","duration":3,"failureMessages":[],"fullName":"sum adds"},
 {"ancestorTitles":["sum","neg"],"title":"subtracts","status":"failed","duration":12,
  "failureMessages":["Error: expect(received).toBe(expected)\n\nExpected: 1\nReceived: 2\n    at Object.<anonymous> (src/sum.test.ts:9:5)"],
  "location":{"line":9,"column":5}},
 {"ancestorTitles":[],"title":"todo","status":"pending","failureMessages":[]}]},
{"name":"src/broken.test.ts","status":"failed","message":"Cannot find module './x'\n at ...","assertionResults":[]}]}"#;

    #[test]
    fn parses_report() {
        let r = parse(REPORT).unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].id, "src/sum.test.ts > sum > adds");
        assert_eq!(r[0].status, Status::Passed);
        assert_eq!(r[1].id, "src/sum.test.ts > sum > neg > subtracts");
        assert_eq!(r[1].status, Status::Failed);
        assert_eq!(r[1].location.as_ref().unwrap().line, Some(9));
        assert!(r[1].message.as_ref().unwrap().starts_with("Error: expect"));
        assert_eq!(r[2].status, Status::Skipped);
        assert_eq!(r[3].status, Status::Errored);
        assert_eq!(r[3].id, "src/broken.test.ts");
    }

    #[test]
    fn bad_input_is_err() {
        assert!(parse("<xml/>").is_err());
    }
}
