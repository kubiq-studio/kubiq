//! JUnit XML: Surefire, pytest (xunit1), vitest, node:test and nextest.
//!
//! The id comes from what the testcase carries:
//! - a `file` attribute (pytest xunit1): `file::Class::name`, the class from `classname`;
//! - a path as `classname` (vitest, jest): `classname > name`;
//! - a Rust path (nextest, `binary-id::test`): `classname::name`;
//! - a dotted class (Surefire): `classname#name`.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{first_line, secs_to_ms};
use crate::{Location, Status, TestResult};

#[derive(Clone, Copy, PartialEq)]
enum Child {
    Failure,
    Error,
    Skipped,
    Out,
    Err,
}

struct Case {
    result: TestResult,
    out: String,
    err: String,
}

fn attr(e: &BytesStart, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .and_then(|a| {
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

/// The testcase id, from its attributes.
fn case_id(classname: &str, name: &str, file: Option<&str>) -> String {
    if let Some(file) = file.filter(|f| !f.is_empty()) {
        let rest = strip_module(classname, file);
        let mut id = file.to_string();
        for part in rest.split('.').filter(|p| !p.is_empty()) {
            id.push_str("::");
            id.push_str(part);
        }
        return format!("{id}::{name}");
    }
    const EXTS: [&str; 6] = [".ts", ".js", ".tsx", ".jsx", ".mjs", ".mts"];
    if classname.is_empty() {
        name.to_string()
    } else if !classname.contains("::")
        && (classname.contains('/') || EXTS.iter().any(|e| classname.ends_with(e)))
    {
        format!("{classname} > {name}")
    } else if classname.contains("::") || !classname.contains('.') {
        format!("{classname}::{name}")
    } else {
        format!("{classname}#{name}")
    }
}

/// `classname` without the dotted module of `file`: `tests.test_a.TestX` and `tests/test_a.py`
/// give `TestX`. Leading folders may be missing from `classname`, so shorter modules are tried.
fn strip_module<'a>(classname: &'a str, file: &str) -> &'a str {
    let stem = file.strip_suffix(".py").unwrap_or(file);
    let parts: Vec<&str> = stem.split('/').collect();
    for i in 0..parts.len() {
        let module = parts[i..].join(".");
        if classname == module {
            return "";
        }
        if let Some(rest) = classname.strip_prefix(&format!("{module}.")) {
            return rest;
        }
    }
    classname
}

fn start_case(e: &BytesStart) -> Case {
    let name = attr(e, "name").unwrap_or_default();
    let classname = attr(e, "classname").unwrap_or_default();
    let file = attr(e, "file");
    let line = attr(e, "line").and_then(|l| l.parse::<u32>().ok());
    Case {
        result: TestResult {
            id: case_id(&classname, &name, file.as_deref()),
            label: name,
            status: Status::Passed,
            duration_ms: attr(e, "time")
                .and_then(|t| t.parse::<f64>().ok())
                .and_then(secs_to_ms),
            message: None,
            expected: None,
            actual: None,
            location: file
                .filter(|f| !f.is_empty())
                .map(|file| Location { file, line }),
            stack: None,
            output: None,
        },
        out: String::new(),
        err: String::new(),
    }
}

fn mark(case: &mut Case, kind: Child, e: &BytesStart) {
    case.result.status = match kind {
        Child::Failure => Status::Failed,
        Child::Error => Status::Errored,
        _ => Status::Skipped,
    };
    if let Some(m) = attr(e, "message").filter(|m| !m.is_empty()) {
        case.result.message = Some(m);
    }
}

fn finish(mut case: Case) -> TestResult {
    let mut output = case.out;
    if !case.err.is_empty() {
        if !output.is_empty() {
            output.push('\n');
        }
        output.push_str(&case.err);
    }
    if !output.trim().is_empty() {
        case.result.output = Some(output);
    }
    case.result
}

pub fn parse(text: &str) -> Result<Vec<TestResult>, String> {
    let mut reader = Reader::from_str(text);
    let mut results = Vec::new();
    let mut case: Option<Case> = None;
    let mut child: Option<Child> = None;
    let mut buf = String::new();
    let mut saw_xml = false;
    loop {
        let ev = reader
            .read_event()
            .map_err(|e| format!("invalid XML: {e}"))?;
        match &ev {
            Event::Eof => break,
            Event::Start(e) | Event::Empty(e) => {
                saw_xml = true;
                let is_empty = matches!(ev, Event::Empty(_));
                let name = e.local_name();
                let kind = match name.as_ref() {
                    "failure" => Some(Child::Failure),
                    "error" => Some(Child::Error),
                    "skipped" => Some(Child::Skipped),
                    "system-out" => Some(Child::Out),
                    "system-err" => Some(Child::Err),
                    _ => None,
                };
                if name.as_ref() == "testcase" {
                    if let Some(done) = case.take() {
                        results.push(finish(done));
                    }
                    case = Some(start_case(e));
                    if is_empty {
                        results.extend(case.take().map(finish));
                    }
                } else if let (Some(kind), Some(c)) = (kind, case.as_mut()) {
                    if matches!(kind, Child::Failure | Child::Error | Child::Skipped) {
                        mark(c, kind, e);
                    }
                    if !is_empty {
                        child = Some(kind);
                        buf.clear();
                    }
                }
            }
            Event::Text(t) if child.is_some() => buf.push_str(t),
            Event::CData(t) if child.is_some() => buf.push_str(t),
            Event::GeneralRef(r) if child.is_some() => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    buf.push(c);
                } else {
                    match &**r {
                        "lt" => buf.push('<'),
                        "gt" => buf.push('>'),
                        "amp" => buf.push('&'),
                        "quot" => buf.push('"'),
                        "apos" => buf.push('\''),
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                let name = e.local_name();
                match name.as_ref() {
                    "testcase" => {
                        if let Some(done) = case.take() {
                            results.push(finish(done));
                        }
                        child = None;
                    }
                    "failure" | "error" | "skipped" | "system-out" | "system-err" => {
                        if let (Some(c), Some(kind)) = (case.as_mut(), child.take()) {
                            let body = std::mem::take(&mut buf);
                            let body = body.trim_matches('\n').to_string();
                            match kind {
                                Child::Out => c.out = body,
                                Child::Err => c.err = body,
                                _ if !body.trim().is_empty() => {
                                    if c.result.message.is_none() {
                                        c.result.message = Some(first_line(&body));
                                    }
                                    c.result.stack = Some(body);
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(done) = case.take() {
        results.push(finish(done));
    }
    if results.is_empty() && !text.trim().is_empty() && !saw_xml {
        return Err("no JUnit XML found".into());
    }
    if results.is_empty() && !text.trim().is_empty() {
        return Err("the JUnit report has no testcase".into());
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pytest_xunit1() {
        let x = r#"<?xml version="1.0" encoding="utf-8"?><testsuites><testsuite name="pytest" tests="3">
<testcase classname="tests.test_a.TestX" name="test_ok[1]" file="tests/test_a.py" line="4" time="0.002"/>
<testcase classname="tests.test_a" name="test_bad" file="tests/test_a.py" line="9" time="0.010">
<failure message="assert 1 == 2">def test_bad():
&gt;       assert 1 == 2
E       assert 1 == 2</failure><system-out>hello</system-out></testcase>
<testcase classname="test_b" name="test_skip" file="tests/test_b.py"><skipped type="pytest.skip" message="nope"/></testcase>
</testsuite></testsuites>"#;
        let r = parse(x).unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].id, "tests/test_a.py::TestX::test_ok[1]");
        assert_eq!(r[0].duration_ms, Some(2));
        assert_eq!(r[1].id, "tests/test_a.py::test_bad");
        assert_eq!(r[1].status, Status::Failed);
        assert_eq!(r[1].message.as_deref(), Some("assert 1 == 2"));
        assert!(r[1].stack.as_ref().unwrap().contains("> "));
        assert_eq!(r[1].output.as_deref(), Some("hello"));
        assert_eq!(r[1].location.as_ref().unwrap().line, Some(9));
        assert_eq!(r[2].id, "tests/test_b.py::test_skip");
        assert_eq!(r[2].status, Status::Skipped);
    }

    #[test]
    fn vitest_nested_suites() {
        let x = r#"<testsuites><testsuite name="src/a.test.ts" tests="2"><testsuite name="inner">
<testcase classname="src/a.test.ts" name="outer &gt; adds" time="0.003"></testcase></testsuite>
<testcase classname="src/a.test.ts" name="outer &gt; fails"><failure message="expected 1 to be 2" type="AssertionError"><![CDATA[AssertionError: expected 1 to be 2
 at a.test.ts:5]]></failure></testcase></testsuite></testsuites>"#;
        let r = parse(x).unwrap();
        assert_eq!(r[0].id, "src/a.test.ts > outer > adds");
        assert_eq!(r[1].id, "src/a.test.ts > outer > fails");
        assert_eq!(r[1].status, Status::Failed);
        assert!(r[1].stack.as_ref().unwrap().contains("a.test.ts:5"));
    }

    #[test]
    fn nextest_and_surefire() {
        let x = r#"<testsuites><testsuite name="my-crate::bin/my-crate" tests="2">
<testcase name="tests::ok" classname="my-crate::bin/my-crate" time="0.001"/>
<testcase name="tests::boom" classname="my-crate::bin/my-crate" time="0.002"><error message="panicked">trace</error>
<flakyFailure message="x"/></testcase></testsuite>
<testsuite name="s"><testcase classname="com.acme.CalcTest" name="adds" time="1.5"/></testsuite></testsuites>"#;
        let r = parse(x).unwrap();
        assert_eq!(r[0].id, "my-crate::bin/my-crate::tests::ok");
        assert_eq!(r[1].status, Status::Errored);
        assert_eq!(r[1].message.as_deref(), Some("panicked"));
        assert_eq!(r[2].id, "com.acme.CalcTest#adds");
        assert_eq!(r[2].duration_ms, Some(1500));
    }

    #[test]
    fn nothing_parseable_is_err() {
        assert!(parse("not xml at all").is_err());
        assert!(parse("<testsuites/>").is_err());
        assert_eq!(parse("").unwrap(), vec![]);
    }
}
