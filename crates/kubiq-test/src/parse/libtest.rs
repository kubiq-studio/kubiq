//! libtest's plain text: `test name ... ok|FAILED|ignored` lines, and the `---- name stdout ----`
//! sections of the failures block. The id is the test path as libtest prints it.

use std::collections::HashMap;

use super::{file_line, first_line};
use crate::{Status, TestResult};

/// One `---- name stdout ----` section, as message, expected, actual, location and the raw text.
struct Section {
    text: String,
}

fn sections(text: &str) -> HashMap<String, Section> {
    let mut map: HashMap<String, Section> = HashMap::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            cur = Some(name.to_string());
            map.entry(name.to_string()).or_insert(Section {
                text: String::new(),
            });
        } else if line == "failures:" || line.starts_with("test result:") {
            cur = None;
        } else if let Some(s) = cur.as_ref().and_then(|n| map.get_mut(n)) {
            s.text.push_str(line);
            s.text.push('\n');
        }
    }
    map
}

/// The status word after `... `.
fn status_of(word: &str) -> Option<Status> {
    let word = word.trim();
    if word == "ok" {
        Some(Status::Passed)
    } else if word == "FAILED" {
        Some(Status::Failed)
    } else if word == "ignored" || word.starts_with("ignored,") {
        Some(Status::Skipped)
    } else {
        None
    }
}

/// A panic section's message, location, and the left and right of an assertion.
fn fill(r: &mut TestResult, text: &str) {
    r.output = Some(text.trim_end().to_string()).filter(|t| !t.is_empty());
    let lines: Vec<&str> = text.lines().collect();
    let Some(p) = lines.iter().position(|l| l.contains("panicked at ")) else {
        r.message = Some(first_line(text)).filter(|m| !m.is_empty());
        return;
    };
    let at = lines[p].split("panicked at ").nth(1).unwrap_or("");
    r.location = file_line(at.trim_end_matches(':'));
    let mut msg = Vec::new();
    for l in &lines[p + 1..] {
        if l.starts_with("note:") || l.trim().is_empty() {
            break;
        }
        msg.push(*l);
    }
    // An old compiler prints the message on the panic line: `panicked at 'msg', src/x.rs:1:2`.
    if msg.is_empty() {
        msg.push(at);
    }
    let left = msg.iter().find_map(|l| l.trim().strip_prefix("left: "));
    let right = msg.iter().find_map(|l| l.trim().strip_prefix("right: "));
    if let (Some(l), Some(rt)) = (left, right) {
        r.actual = Some(l.to_string());
        r.expected = Some(rt.to_string());
    }
    r.message = Some(
        msg.first()
            .map(|m| m.trim().to_string())
            .unwrap_or_default(),
    )
    .filter(|m| !m.is_empty());
    r.stack = Some(lines[p..].join("\n")).filter(|s| !s.is_empty());
}

pub fn parse(text: &str) -> Result<Vec<TestResult>, String> {
    let secs = sections(text);
    let mut out = Vec::new();
    let mut ran = false;
    for line in text.lines() {
        if line.starts_with("running ") && line.ends_with(" tests") || line == "running 1 test" {
            ran = true;
        }
        let Some(rest) = line.strip_prefix("test ") else {
            continue;
        };
        let Some((name, word)) = rest.rsplit_once(" ... ") else {
            continue;
        };
        let Some(status) = status_of(word) else {
            continue;
        };
        let name = name.trim();
        let mut r = TestResult {
            id: name.to_string(),
            label: name.rsplit("::").next().unwrap_or(name).to_string(),
            status,
            duration_ms: None,
            message: None,
            expected: None,
            actual: None,
            location: None,
            stack: None,
            output: None,
        };
        if let (Status::Failed, Some(s)) = (status, secs.get(name)) {
            fill(&mut r, &s.text);
        }
        out.push(r);
    }
    if out.is_empty() && !ran && !text.trim().is_empty() {
        return Err(format!("no libtest output found: {}", first_line(text)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = "\nrunning 4 tests
test util::tests::adds ... ok
test util::tests::subtracts ... FAILED
test util::tests::slow ... ignored, takes long
test io::reads ... FAILED

failures:

---- util::tests::subtracts stdout ----
thread 'util::tests::subtracts' panicked at src/util.rs:21:9:
assertion `left == right` failed
  left: 3
 right: 4
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- io::reads stdout ----
thread 'io::reads' panicked at src/io.rs:7:5:
file missing


failures:
    util::tests::subtracts
    io::reads

test result: FAILED. 1 passed; 2 failed; 1 ignored; 0 measured; 0 filtered out
";

    #[test]
    fn parses_lines_and_sections() {
        let r = parse(OUT).unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].status, Status::Passed);
        assert_eq!(r[2].status, Status::Skipped);
        let f = &r[1];
        assert_eq!(f.id, "util::tests::subtracts");
        assert_eq!(f.label, "subtracts");
        assert_eq!(
            f.message.as_deref(),
            Some("assertion `left == right` failed")
        );
        assert_eq!(f.actual.as_deref(), Some("3"));
        assert_eq!(f.expected.as_deref(), Some("4"));
        let loc = f.location.as_ref().unwrap();
        assert_eq!((loc.file.as_str(), loc.line), ("src/util.rs", Some(21)));
        assert_eq!(r[3].message.as_deref(), Some("file missing"));
    }

    #[test]
    fn nothing_parseable_is_err() {
        assert!(parse("error: could not compile `x`").is_err());
        assert_eq!(
            parse("running 0 tests\n\ntest result: ok.").unwrap(),
            vec![]
        );
    }
}
