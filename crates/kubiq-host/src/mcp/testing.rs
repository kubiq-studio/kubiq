//! The `kubiq-tests` server: a project's tests as tools any hosted agent can call
//! (`crate::tests`). The tools mirror the window's actions, so an agent and a person share one
//! interface and see each other's runs. A run an agent starts is attributed to it.
//!
//! Answers are short by design: a passing run is one line, a failing one its failures first,
//! each capped, with how much was cut. Served on a thread per call ([`super::ServiceReach`]);
//! `tests_run` with `wait` waits on the worker's condition variable, never on the listener.

use std::path::PathBuf;
use std::time::Duration;

use kubiq_proto::ids::{ProjectId, TestRunId};
use kubiq_proto::tests::{RunInfo, RunState, RunTarget, Selector, Status, TestOrigin, TestResult};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_TESTS;
use super::registry::AgentFacts;
use crate::tests::Tests;

/// `tests_run`'s wait when the agent names none, and the most it may ask.
const DEFAULT_WAIT: u64 = 300;
const MAX_WAIT: u64 = 1_800;
/// Failures a result lists when the agent names no `max_items`.
const DEFAULT_ITEMS: usize = 20;
/// Tree rows `tests_list` lists when the agent names no `max_items`.
const DEFAULT_ROWS: usize = 200;
/// A failure's message, stack and output are each cut to this many characters.
const FIELD_CAP: usize = 1_500;
/// Output lines a run with no results answers with.
const OUTPUT_TAIL: usize = 30;

pub fn reach(tests: Tests) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_TESTS,
        call: std::sync::Arc::new(move |tool, args, facts| call(&tests, tool, args, facts)),
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str).filter(|it| !it.is_empty())
}

fn usize_arg(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|it| it as usize)
        .unwrap_or(default)
        .max(1)
}

fn run_arg(args: &Value) -> Result<Option<TestRunId>, String> {
    str_arg(args, "run")
        .map(|it| it.parse().map_err(|_| format!("`{it}` is not a run id")))
        .transpose()
}

pub fn call(tests: &Tests, tool: &str, args: &Value, facts: &AgentFacts) -> Result<Value, String> {
    let project: ProjectId = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent has no project".to_string())?;
    let root = PathBuf::from(&facts.project.path);
    match tool {
        "tests_config_get" => Ok(config(tests, project, &root)),
        "tests_list" => list(tests, project, &root, args),
        "tests_run" => {
            let target = if args.get("failed").and_then(Value::as_bool) == Some(true) {
                RunTarget::Failed
            } else {
                match args.get("ids").and_then(Value::as_array) {
                    Some(ids) if !ids.is_empty() => RunTarget::Selector(Selector::Ids(
                        ids.iter()
                            .filter_map(|it| it.as_str().map(str::to_string))
                            .collect(),
                    )),
                    _ => RunTarget::Selector(Selector::All),
                }
            };
            let origin = TestOrigin::Agent {
                key: facts.key.clone(),
                name: facts.name.clone(),
            };
            let runs = tests.start(project, &root, str_arg(args, "suite"), target, origin)?;
            if args.get("wait").and_then(Value::as_bool) == Some(false) {
                return Ok(json!({
                    "status": "started",
                    "runs": runs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "note": "Call tests_results with a run id when it has finished.",
                }));
            }
            let wait = args
                .get("timeout")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_WAIT)
                .min(MAX_WAIT);
            if !tests.wait(&runs, Duration::from_secs(wait)) {
                return Ok(json!({
                    "status": "running",
                    "runs": runs.iter().map(ToString::to_string).collect::<Vec<_>>(),
                    "note": "Still running. Call tests_results later, or tests_cancel.",
                }));
            }
            let max = usize_arg(args, "max_items", DEFAULT_ITEMS);
            let found: Vec<Value> = runs
                .iter()
                .flat_map(|run| tests.results(project, Some(*run), None))
                .map(|(info, results)| report(tests, &info, results, true, max))
                .collect();
            Ok(json!({ "runs": found }))
        }
        "tests_results" => {
            let run = run_arg(args)?;
            let only_failed = args.get("only_failed").and_then(Value::as_bool).unwrap_or(true);
            let max = usize_arg(args, "max_items", DEFAULT_ITEMS);
            let found = tests.results(project, run, str_arg(args, "test"));
            if found.is_empty() {
                return Err(match run {
                    Some(_) => "No such run.".to_string(),
                    None => "No suite has run yet. Call tests_run.".to_string(),
                });
            }
            let runs: Vec<Value> = found
                .into_iter()
                .map(|(info, results)| report(tests, &info, results, only_failed, max))
                .collect();
            Ok(json!({ "runs": runs }))
        }
        "tests_cancel" => {
            let run = run_arg(args)?.ok_or("`run` is required")?;
            if tests.cancel(run) {
                Ok(json!("cancelled"))
            } else {
                Err("That run is not queued or running.".to_string())
            }
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn config(tests: &Tests, project: ProjectId, root: &std::path::Path) -> Value {
    let view = tests.config_view(project, root);
    let suites: Vec<Value> = view
        .config
        .iter()
        .flat_map(|config| &config.suites)
        .map(|suite| {
            json!({
                "name": suite.name,
                "adapter": suite.adapter,
                "root": if suite.root.is_empty() { "." } else { suite.root.as_str() },
                "stale": view.stale.get(&suite.name),
            })
        })
        .collect();
    let mut out = json!({
        "suites": suites,
        "trusted": view.trusted,
        "active": view.active.iter().map(summary).collect::<Vec<_>>(),
    });
    if view.config.is_none() {
        out["note"] = json!(
            "This project has no test configuration. A person sets it up through project discovery."
        );
        out["detected"] = json!(
            view.detections
                .iter()
                .map(|it| json!({"suite": it.suite.name, "adapter": it.suite.adapter, "reason": it.reason}))
                .collect::<Vec<_>>()
        );
    } else if !view.trusted {
        out["note"] = json!(
            "The configuration is not approved on this machine: runs are refused until a person approves it in Kubiq."
        );
    }
    if let Some(error) = view.error {
        out["error"] = json!(error);
    }
    out
}

fn list(tests: &Tests, project: ProjectId, root: &std::path::Path, args: &Value) -> Result<Value, String> {
    let discover = args.get("discover").and_then(Value::as_bool).unwrap_or(false);
    let trees = tests.tree(project, root, str_arg(args, "suite"), str_arg(args, "node"), discover)?;
    let max = usize_arg(args, "max_items", DEFAULT_ROWS);
    let suites: Vec<Value> = trees
        .into_iter()
        .map(|tree| {
            let total = tree.items.len();
            let rows: Vec<Value> = tree
                .items
                .iter()
                .take(max)
                .map(|item| {
                    json!({
                        "id": item.id,
                        "kind": format!("{:?}", item.kind).to_lowercase(),
                        "status": tree.status.get(&item.id).map(|it| status(*it)).unwrap_or(""),
                        "file": item.location.as_ref().map(|it| it.file.as_str()).unwrap_or(""),
                        "line": item.location.as_ref().and_then(|it| it.line),
                    })
                })
                .collect();
            let mut out = json!({"suite": tree.suite, "items": rows});
            if total > max {
                out["truncated"] = json!(format!("{} of {total} shown: pass `node` or a larger max_items", max));
            }
            if total == 0 {
                out["note"] = json!("No tree yet: pass discover=true, or run the suite.");
            }
            if let Some(stale) = tree.stale {
                out["stale"] = json!(stale);
            }
            out
        })
        .collect();
    Ok(json!({ "suites": suites }))
}

fn status(status: Status) -> &'static str {
    match status {
        Status::Passed => "passed",
        Status::Failed => "failed",
        Status::Skipped => "skipped",
        Status::Errored => "errored",
    }
}

fn state(state: RunState) -> &'static str {
    match state {
        RunState::Queued => "queued",
        RunState::Running => "running",
        RunState::Finished => "finished",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
    }
}

/// One line about a run.
fn summary(info: &RunInfo) -> Value {
    let c = info.counts;
    json!(format!(
        "run {} suite {} {}: {} passed, {} failed, {} errored, {} skipped",
        info.run,
        info.suite,
        state(info.state),
        c.passed,
        c.failed,
        c.errored,
        c.skipped
    ))
}

fn cap(text: &Option<String>) -> Option<String> {
    let text = text.as_deref()?.trim();
    if text.is_empty() {
        return None;
    }
    let mut chars = text.char_indices();
    match chars.nth(FIELD_CAP) {
        None => Some(text.to_string()),
        Some((at, _)) => Some(format!(
            "{}… [{} more characters]",
            &text[..at],
            text.chars().count() - FIELD_CAP
        )),
    }
}

/// A run's answer: one line when nothing failed, else its failures first, capped.
fn report(tests: &Tests, info: &RunInfo, results: Vec<TestResult>, only_failed: bool, max: usize) -> Value {
    let failing = |it: &&TestResult| matches!(it.status, Status::Failed | Status::Errored);
    let failed = results.iter().filter(failing).count();
    let mut out = json!({ "summary": summary(info) });
    if let Some(error) = &info.error {
        out["error"] = json!(error);
    }
    if info.state == RunState::Failed || (info.state == RunState::Cancelled && results.is_empty()) {
        out["output"] = json!(tests.output(info.run, OUTPUT_TAIL).join("\n"));
        return out;
    }
    let shown: Vec<&TestResult> = results
        .iter()
        .filter(|it| !only_failed || failing(it))
        .collect();
    if shown.is_empty() {
        return out;
    }
    let total = shown.len();
    let items: Vec<Value> = shown
        .into_iter()
        .take(max)
        .map(|it| {
            let mut row = json!({"id": it.id, "status": status(it.status)});
            if let Some(location) = &it.location {
                row["at"] = json!(match location.line {
                    Some(line) => format!("{}:{line}", location.file),
                    None => location.file.clone(),
                });
            }
            for (key, value) in [
                ("message", &it.message),
                ("expected", &it.expected),
                ("actual", &it.actual),
                ("stack", &it.stack),
                ("output", &it.output),
            ] {
                if let Some(text) = cap(value) {
                    row[key] = json!(text);
                }
            }
            row
        })
        .collect();
    out["results"] = json!(items);
    if total > max {
        out["truncated"] = json!(format!(
            "{max} of {total} shown ({failed} failed or errored): pass max_items, or `test` for one"
        ));
    }
    out
}
