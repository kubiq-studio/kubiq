//! The `kubiq-nav` server: code navigation as tools an agent can call — `find_definition`,
//! `find_references` and `project_symbols`, served to every hosted agent.
//!
//! **The window's lookups, not a copy of them.** Each call asks the run loop for the root's
//! [`Scope`] — its folder, its excludes, its index and its symbol table — through a [`CodeAsk`],
//! the way the workspace tools ask for a git context. The lookup itself then runs on the call's
//! own thread ([`super::ServiceReach`]) through [`crate::nav::lookup`] and
//! [`crate::nav::references`], with the same ceilings, the same index level and the same `partial`
//! as a Ctrl+click. Nothing here goes through the interface's wire, and the coordinator only
//! resolves the scope.
//!
//! The root is the folder the agent works in: a linked workspace when its `cwd` is inside one,
//! else the project.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use kubiq_proto::bus::Voice;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::nav::{KindHint, NavHit, NavTarget};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_NAV;
use super::registry::AgentFacts;
use crate::nav::{MAX_REFERENCES, MAX_SYMBOLS, Request, Scope, bare, lookup, references};

/// The longest a call waits for the run loop to resolve the scope. The lookup itself is not
/// timed: the nav ceilings bound it.
pub const WAIT: Duration = Duration::from_secs(30);

/// The occurrences `find_references` answers when the call names no `limit`.
pub const DEFAULT_REFERENCES: usize = 200;

/// The definitions `project_symbols` answers when the call names no `limit`.
pub const DEFAULT_SYMBOLS: usize = 50;

/// One `kubiq-nav` call, as the coordinator receives it: the scope of the root that holds `cwd`.
pub struct CodeAsk {
    /// The agent's project.
    pub project: ProjectId,
    /// The folder the agent works in.
    pub cwd: String,
    pub answer: flume::Sender<Result<Scope, String>>,
}

/// The `kubiq-nav` server as a service: the scope comes from the coordinator through `asks`, and
/// `wake` tells the run loop to look.
pub fn reach(asks: flume::Sender<CodeAsk>, wake: Voice) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_NAV,
        call: Arc::new(move |tool, arguments, facts| {
            let scope = scope(facts, &asks, &wake)?;
            answer(tool, arguments, scope)
        }),
    }
}

/// Ask the run loop for the scope of the folder the agent works in.
fn scope(facts: &AgentFacts, asks: &flume::Sender<CodeAsk>, wake: &Voice) -> Result<Scope, String> {
    let project = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent is not in a project".to_string())?;
    let (answer, answered) = flume::bounded(1);
    asks.send(CodeAsk {
        project,
        cwd: facts.cwd.clone(),
        answer,
    })
    .map_err(|_| "this host has no code navigation for agents".to_string())?;
    wake.say(Message::Ping { nonce: 0 });
    answered
        .recv_timeout(WAIT)
        .map_err(|_| "the host did not answer in time".to_string())?
}

/// Answer one `kubiq-nav` tool against a resolved scope, on the caller's thread.
pub fn answer(tool: &str, arguments: &Value, scope: Scope) -> Result<Value, String> {
    match tool {
        "find_definition" => find_definition(arguments, scope),
        "find_references" => find_references(arguments, scope),
        "project_symbols" => project_symbols(arguments, scope),
        other => Err(format!(
            "unknown tool {other}; tools: find_definition, find_references, project_symbols"
        )),
    }
}

fn find_definition(arguments: &Value, scope: Scope) -> Result<Value, String> {
    let name = required(arguments, "name")?;
    let kind_hint = match optional(arguments, "kind")? {
        None | Some("any") => KindHint::Any,
        Some("call") => KindHint::Call,
        Some("type") => KindHint::Type,
        Some(other) => return Err(format!("unknown kind {other}: any, call or type")),
    };
    let path = optional(arguments, "path")?.unwrap_or("").to_string();
    let receiver = optional(arguments, "receiver")?.map(str::to_string);
    let qualifier = optional(arguments, "qualifier")?.map(str::to_string);
    let job = scope.detached(Request::Definition {
        path: path.clone(),
        name: name.to_string(),
        kind_hint,
        receiver: receiver.clone(),
        qualifier: qualifier.clone(),
    });
    let (candidates, partial) = lookup::definitions(
        &job,
        &path,
        bare(name),
        kind_hint,
        receiver.as_deref(),
        qualifier.as_deref(),
    );
    Ok(json!({
        "candidates": candidates.iter().map(target).collect::<Vec<_>>(),
        "partial": partial,
    }))
}

fn find_references(arguments: &Value, scope: Scope) -> Result<Value, String> {
    let name = required(arguments, "name")?;
    let text_matches = match arguments.get("text_matches") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(on)) => *on,
        Some(_) => return Err("text_matches must be a boolean".to_string()),
    };
    let limit = limit(arguments, DEFAULT_REFERENCES, MAX_REFERENCES)?;
    let job = scope.detached(Request::References {
        name: name.to_string(),
        text_matches,
    });
    let mut hits: Vec<NavHit> = Vec::new();
    let truncated = references::collect(&job, bare(name), text_matches, limit, |batch| {
        hits.extend(batch);
        true
    })
    .unwrap_or(false);
    let total = hits.len();
    // Path order, then file order, as the search found them.
    let mut files: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for hit in hits {
        files.entry(hit.path.clone()).or_default().push(json!({
            "line": hit.line,
            "col": hit.col,
            "line_text": hit.line_text,
            "role": format!("{:?}", hit.role).to_lowercase(),
        }));
    }
    Ok(json!({
        "files": files
            .into_iter()
            .map(|(path, hits)| json!({"path": path, "hits": hits}))
            .collect::<Vec<_>>(),
        "total": total,
        "truncated": truncated,
    }))
}

fn project_symbols(arguments: &Value, scope: Scope) -> Result<Value, String> {
    let query = required(arguments, "query")?;
    let limit = limit(arguments, DEFAULT_SYMBOLS, MAX_SYMBOLS)?;
    let job = scope.detached(Request::Symbols {
        query: query.to_string(),
    });
    let (symbols, partial) = lookup::symbols(&job, query);
    Ok(json!({
        "symbols": symbols.iter().take(limit).map(target).collect::<Vec<_>>(),
        "partial": partial,
    }))
}

fn target(target: &NavTarget) -> Value {
    json!({
        "path": target.path,
        "line": target.line,
        "col": target.col,
        "name": target.name,
        "kind": format!("{:?}", target.kind).to_lowercase(),
        "container": target.container,
    })
}

/// `limit`, between 1 and `max`; `default` when absent.
fn limit(arguments: &Value, default: usize, max: usize) -> Result<usize, String> {
    match arguments.get("limit") {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|limit| *limit > 0)
            .map(|limit| (limit as usize).min(max))
            .ok_or_else(|| "limit must be a positive integer".to_string()),
    }
}

fn required<'a>(arguments: &'a Value, key: &str) -> Result<&'a str, String> {
    optional(arguments, key)?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{key} is required"))
}

fn optional<'a>(arguments: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    match arguments.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::registry::ProjectFacts;
    use kubiq_proto::bus;

    #[test]
    fn a_call_asks_the_run_loop_for_the_agent_s_folder_and_answers_from_it() {
        let (_hub, host) = bus::hub();
        let (asks, asked) = flume::unbounded::<CodeAsk>();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("a.rs"),
            "fn walk() {}\nfn run() { walk(); }\n",
        )
        .unwrap();
        let project = ProjectId::generate();
        let root = dir.path().to_path_buf();
        let host_side = std::thread::spawn(move || {
            let ask = asked.recv().unwrap();
            assert_eq!(ask.project, project);
            assert_eq!(ask.cwd, "/work/here");
            ask.answer
                .send(Ok(Scope {
                    root,
                    excludes: Vec::new(),
                    index: None,
                    table: None,
                }))
                .unwrap();
        });
        let facts = AgentFacts {
            key: "agent".to_string(),
            cwd: "/work/here".to_string(),
            project: ProjectFacts {
                id: project.to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let service = reach(asks, host.voice());
        let found = (service.call)("find_definition", &json!({"name": "walk"}), &facts).unwrap();
        host_side.join().unwrap();
        assert_eq!(found["candidates"][0]["path"], "a.rs");
        assert_eq!(found["candidates"][0]["line"], 1);
    }

    #[test]
    fn an_agent_with_no_project_asks_nothing() {
        let (_hub, host) = bus::hub();
        let (asks, asked) = flume::unbounded::<CodeAsk>();
        let service = reach(asks, host.voice());
        let refused = (service.call)(
            "project_symbols",
            &json!({"query": "x"}),
            &AgentFacts::default(),
        )
        .unwrap_err();
        assert!(refused.contains("not in a project"), "{refused}");
        assert!(asked.try_recv().is_err());
    }
}
