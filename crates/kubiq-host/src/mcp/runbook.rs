//! The `kubiq-runbook` server: a runbook as tools an agent can call (`crate::runbook`).
//!
//! **The agent never runs a cell and never records a verdict.** It reads, writes (revision-checked;
//! the host's `output` blocks are regenerated from the evidence whatever it sends), reads logs, and
//! files requests the human answers in the viewer. It moves, deletes and renames cells by id: a
//! move or a delete is a write of the current text, a rename also moves the cell's evidence. It
//! does not stop a run or delete a run's evidence: both are the person's (the viewer's `Stop` and
//! `DeleteRuns`). Every path resolves inside the agent's own
//! project folder. Served on a thread per call ([`super::ServiceReach`]).

use std::path::{Path, PathBuf};

use kubiq_proto::ids::ProjectId;
use kubiq_runbook::service::{Actor, Note, WriteOutcome};
use kubiq_runbook::structure::{self, Move};
use kubiq_runbook::view::{OutputQuery, PendingKind};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_RUNBOOK;
use super::registry::AgentFacts;
use crate::runbook::Handle;

/// The server's reach: the runbooks handle, closed over.
pub fn reach(runbooks: Handle) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_RUNBOOK,
        call: std::sync::Arc::new(move |tool, args, facts| call(&runbooks, tool, args, facts)),
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{key}` is required"))
}

/// The project-relative path of the runbook an agent named.
fn relative(root: &Path, given: &str) -> Result<String, String> {
    let given_path = Path::new(given);
    if given_path.is_absolute() {
        let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let file = given_path
            .parent()
            .and_then(|p| std::fs::canonicalize(p).ok())
            .map(|p| p.join(given_path.file_name().unwrap_or_default()))
            .unwrap_or_else(|| PathBuf::from(given));
        let rel = file
            .strip_prefix(&root)
            .map_err(|_| format!("{given} is not inside the project"))?;
        Ok(rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"))
    } else {
        Ok(given.trim_start_matches("./").to_string())
    }
}

pub fn call(
    runbooks: &Handle,
    tool: &str,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    // The format reference names no runbook: a string result is its markdown, as is.
    if tool == "runbook_guide" {
        let topic = args.get("topic").and_then(Value::as_str);
        return Ok(Value::String(kubiq_runbook::guide(topic)));
    }
    let project_id: ProjectId = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent has no project".to_string())?;
    let root = PathBuf::from(&facts.project.path);
    let rel = relative(&root, str_arg(args, "path")?)?;
    let doc = runbooks.doc(project_id, &root, &rel)?;
    let service = runbooks.service();
    // First, so an edit this agent made to the file with its own tools, read below, counts as
    // its own (`Service::touch`, `AGENT_GRACE`) and is not sent back to it.
    service.touch(&doc, agent(facts));
    match tool {
        "read_runbook" => {
            let (snap, text) = service.snapshot(&doc)?;
            // Names and whether each is bound or filed, never a value: an agent cannot bind a
            // connection or set a secret, and it has no need to read either.
            let front = kubiq_runbook::model::Runbook::parse(&text).front;
            let settings = runbooks.settings(&doc).unwrap_or_default();
            let connections: Vec<Value> = front
                .connections
                .iter()
                .map(|name| json!({ "name": name, "bound": settings.connections.contains_key(name) }))
                .collect();
            Ok(json!({
                "connections": connections,
                "secrets": front.secrets,
                "path": rel,
                "rev": snap.rev,
                "text": text,
                "steps": snap.states.steps,
                "commands": snap.commands,
                "lints": snap.lints.lints,
                "pending": snap.pending,
                "params": snap.params,
                "status": snap.status,
                "attempts": snap.attempts.iter().rev().take(50).rev().collect::<Vec<_>>(),
                "env": snap.env,
            }))
        }
        "write_runbook" => {
            let text = str_arg(args, "text")?;
            let rev = args.get("rev").and_then(Value::as_str).unwrap_or("");
            let note = Note {
                kind: "written".into(),
                cell: None,
                text: format!("the document was written by {}", facts.name),
                by: agent(facts),
            };
            written(service.write_noted(&doc, text, rev, Some(note))?)
        }
        "edit_cell" => {
            let (snap, mut text) = service.snapshot(&doc)?;
            let base = args
                .get("rev")
                .and_then(Value::as_str)
                .unwrap_or(&snap.rev)
                .to_string();
            let opt = |key: &str| args.get(key).and_then(Value::as_str);
            let (what, cell) = match (opt("cell"), opt("section")) {
                (Some(cell), None) => {
                    if let Some(body) = opt("body") {
                        text = structure::set_cell_body(&text, cell, body)?;
                    }
                    if let Some(attrs) = opt("attrs") {
                        text = structure::set_cell_attrs(&text, cell, attrs)?;
                    }
                    if let Some(lang) = opt("lang") {
                        text = kubiq_runbook::edit::set_cell_lang(&text, cell, lang)
                            .ok_or_else(|| {
                                format!("#{cell}: no such cell, or a manual check (its language is `check`)")
                            })?;
                    }
                    (
                        format!("#{cell} edited by {}", facts.name),
                        Some(cell.to_string()),
                    )
                }
                (None, Some(section)) => {
                    let at = structure::prose_section(&text, section)?;
                    let body = opt("body").ok_or("`body` is required to edit a prose section")?;
                    text = structure::set_prose(&text, at, body)?;
                    (
                        format!("prose section {section} edited by {}", facts.name),
                        None,
                    )
                }
                _ => return Err("name exactly one of `cell` and `section`".into()),
            };
            let note = Note {
                kind: "cell-edited".into(),
                cell,
                text: what,
                by: agent(facts),
            };
            written(service.write_noted(&doc, &text, &base, Some(note))?)
        }
        "insert_cell" => {
            let (snap, text) = service.snapshot(&doc)?;
            let base = args
                .get("rev")
                .and_then(Value::as_str)
                .unwrap_or(&snap.rev)
                .to_string();
            let opt = |key: &str| args.get(key).and_then(Value::as_str);
            let at = match (opt("after"), opt("before")) {
                (Some(id), None) => structure::At::After(id.to_string()),
                (None, Some(id)) => structure::At::Before(id.to_string()),
                (None, None) => structure::At::End,
                _ => return Err("name at most one of `after` and `before`".into()),
            };
            let body = opt("body").unwrap_or("");
            let kind = opt("kind").unwrap_or("code");
            let (chunk, id) = if kind == "markdown" {
                if body.trim().is_empty() {
                    return Err("a markdown block needs a `body`".into());
                }
                (body.to_string(), None)
            } else {
                let book = kubiq_runbook::model::Runbook::parse(&text);
                let id = opt("id")
                    .map(str::to_string)
                    .unwrap_or_else(|| kubiq_runbook::edit::new_cell_id(&book));
                let (lang, attrs) = match kind {
                    "code" => (
                        opt("lang").unwrap_or("").to_string(),
                        opt("attrs").unwrap_or("").to_string(),
                    ),
                    "check" => {
                        let attrs = opt("attrs").unwrap_or("");
                        let manual = kubiq_runbook::format::parse_attrs(attrs).has("manual");
                        let attrs = if manual {
                            attrs.to_string()
                        } else {
                            format!("{attrs} manual")
                        };
                        ("check".to_string(), attrs)
                    }
                    other => return Err(format!("unknown kind {other}: code, check or markdown")),
                };
                (
                    structure::new_fence(&text, &id, &lang, &attrs, body)?,
                    Some(id),
                )
            };
            let new = structure::insert(&text, &at, &chunk)?;
            let note = Note {
                kind: "cell-added".into(),
                cell: id.clone(),
                text: match &id {
                    Some(id) => format!("#{id} added by {}", facts.name),
                    None => format!("a prose block added by {}", facts.name),
                },
                by: agent(facts),
            };
            let mut answer = written(service.write_noted(&doc, &new, &base, Some(note))?)?;
            if let Some(id) = id {
                answer["id"] = json!(id);
            }
            Ok(answer)
        }
        "move_cell" | "delete_cell" => {
            // A structural edit is an ordinary write of the current text, addressed by id.
            let cell = str_arg(args, "cell")?;
            let (snap, text) = service.snapshot(&doc)?;
            // The revision the agent read, when it names one: a later change is a conflict.
            let base = args
                .get("rev")
                .and_then(Value::as_str)
                .unwrap_or(&snap.rev)
                .to_string();
            let by = facts.name.clone();
            let (new, kind, what) = if tool == "delete_cell" {
                let new = structure::delete_cell(&text, cell)?;
                (new, "removed", format!("#{cell} deleted by {by}"))
            } else {
                let other = || str_arg(args, "other").map(str::to_string);
                let to = match str_arg(args, "to")? {
                    "up" => Move::Up,
                    "down" => Move::Down,
                    "after" => Move::After(other()?),
                    "before" => Move::Before(other()?),
                    to => return Err(format!("unknown `to` {to}: up, down, after or before")),
                };
                let new = structure::move_cell(&text, cell, &to)?;
                let place = match &to {
                    Move::Up => "up".to_string(),
                    Move::Down => "down".to_string(),
                    Move::After(o) => format!("after #{o}"),
                    Move::Before(o) => format!("before #{o}"),
                };
                (new, "moved", format!("#{cell} moved {place} by {by}"))
            };
            let note = Note {
                kind: kind.into(),
                cell: Some(cell.to_string()),
                text: what,
                by: agent(facts),
            };
            written(service.write_noted(&doc, &new, &base, Some(note))?)
        }
        "rename_cell" => {
            let (from, to) = (str_arg(args, "from")?, str_arg(args, "to")?);
            let base = args.get("rev").and_then(Value::as_str);
            let rev = service.rename_cell(&doc, from, to, base, &agent(facts))?;
            Ok(json!({"ok": true, "rev": rev}))
        }
        "ready_steps" => {
            let (snap, _) = service.snapshot(&doc)?;
            let waiting: Vec<Value> = snap
                .states
                .steps
                .iter()
                .filter(|s| !s.waits_on.is_empty())
                .map(|s| json!({"cell": s.cell, "state": s.state, "waits_on": s.waits_on}))
                .collect();
            Ok(json!({"ready": snap.states.ready(), "waiting": waiting}))
        }
        "runbook_changes" => {
            // Without `since`: from where this agent's last call ended.
            let since = args.get("since").and_then(Value::as_u64);
            let (changes, cursor) = service.changes(&doc, since, Some(&facts.key))?;
            Ok(json!({"changes": changes, "cursor": cursor}))
        }
        "read_output" => {
            let attempt = args
                .get("attempt")
                .and_then(Value::as_u64)
                .ok_or("`attempt` is required")?;
            let cell = str_arg(args, "cell")?;
            let n = args.get("n").and_then(Value::as_u64).unwrap_or(50);
            let query = match args.get("mode").and_then(Value::as_str).unwrap_or("tail") {
                "head" => OutputQuery::Head { n },
                "tail" => OutputQuery::Tail { n },
                "range" => OutputQuery::Range {
                    from: args.get("from").and_then(Value::as_u64).unwrap_or(1),
                    to: args.get("to").and_then(Value::as_u64).unwrap_or(u64::MAX),
                },
                "grep" => OutputQuery::Grep {
                    pattern: str_arg(args, "pattern")?.to_string(),
                    context: args.get("context").and_then(Value::as_u64).unwrap_or(0),
                },
                "excerpt" => OutputQuery::Excerpt,
                other => {
                    return Err(format!(
                        "unknown mode {other}: head, tail, range, grep or excerpt"
                    ));
                }
            };
            let slice = service.read_output(&doc, attempt, cell, &query)?;
            Ok(serde_json::to_value(slice).unwrap_or(Value::Null))
        }
        "request_run" => {
            let cells: Vec<String> = args
                .get("cells")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let why = str_arg(args, "why")?.to_string();
            let id = service.request(&doc, PendingKind::Run, cells, why, facts.name.clone())?;
            // Also the agent's ask dialog when its turn ends (`D210`); the viewer's bar stays.
            runbooks.arm_gate(project_id, &facts.key, &doc, id);
            Ok(
                json!({"request": id, "status": "filed: the human decides in the runbook; poll runbook_changes"}),
            )
        }
        "request_check" => {
            let check = str_arg(args, "check")?.to_string();
            let why = str_arg(args, "why")?.to_string();
            let id = service.request(
                &doc,
                PendingKind::Check,
                vec![check],
                why,
                facts.name.clone(),
            )?;
            Ok(json!({"request": id, "status": "filed: the human records the verdict"}))
        }
        "list_runs" => {
            let (snap, _) = service.snapshot(&doc)?;
            Ok(json!({"attempts": snap.attempts}))
        }
        other => Err(format!(
            "unknown tool {other}; tools: runbook_guide, read_runbook, write_runbook, edit_cell, insert_cell, move_cell, delete_cell, rename_cell, ready_steps, runbook_changes, read_output, request_run, request_check, list_runs"
        )),
    }
}

/// The calling agent, as the change log records it.
fn agent(facts: &AgentFacts) -> Actor {
    Actor::Agent {
        key: facts.key.clone(),
        name: facts.name.clone(),
    }
}

/// A write's answer: the new revision and the lints, or the conflict to redo.
fn written(outcome: WriteOutcome) -> Result<Value, String> {
    match outcome {
        WriteOutcome::Written { rev, lints } => Ok(json!({
            "ok": true,
            "rev": rev,
            "lints": lints.lints,
        })),
        WriteOutcome::Conflict { rev } => Err(format!(
            "conflict: the runbook changed since revision {}; it is now {rev}. Read it again and redo your edit.",
            if rev.is_empty() {
                "(none)"
            } else {
                rev.as_str()
            }
        )),
    }
}
