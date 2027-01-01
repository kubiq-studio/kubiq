//! The `kubiq-notebook` server: a notebook's cells as tools any hosted agent can call
//! (`crate::notebook`).
//!
//! Every call is a request to the notebook worker against the **live document** — the one every
//! window draws — so an agent's edit reaches each open view at once and lands on the notebook's
//! undo stack as the agent's. A run goes through the notebook's agent policy (`ask` / `allow` /
//! `deny`); under `allow`, `run_cells` waits for its runs here, polling the worker, so the listener
//! thread is never the one waiting. Served on a thread per call ([`super::ServiceReach`]).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use kubiq_notebook::{CellKind, CellOp};
use kubiq_proto::ids::{NotebookRunId, ProjectId};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::KUBIQ_NOTEBOOK;
use super::registry::AgentFacts;
use super::space_user::{Step, one_line};
use crate::notebook::{AgentCall, Notebooks};

/// How long a worker answer may take.
const ANSWER: Duration = Duration::from_secs(30);
/// `run_cells`'s wait when the agent names none.
const DEFAULT_WAIT: u64 = 60;
/// The longest wait for a space, whose call ends after 120 s.
const SPACE_WAIT: u64 = 100;

pub fn reach(notebooks: Notebooks) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_NOTEBOOK,
        call: std::sync::Arc::new(move |tool, args, facts| call(&notebooks, tool, args, facts)),
    }
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{key}` is required"))
}

pub fn call(
    notebooks: &Notebooks,
    tool: &str,
    args: &Value,
    facts: &AgentFacts,
) -> Result<Value, String> {
    let project_id: ProjectId = facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent has no project".to_string())?;
    let root = PathBuf::from(&facts.project.path);
    let agent = facts.key.clone();
    let ask =
        |call: AgentCall| notebooks.ask(project_id, root.clone(), agent.clone(), call, ANSWER);
    if tool == "list_notebooks" {
        return ask(AgentCall::List);
    }
    let path = str_arg(args, "path")?.to_string();
    let edit = |op: CellOp| {
        ask(AgentCall::Edit {
            path: path.clone(),
            ops: vec![op],
        })
    };
    match tool {
        "read_notebook" => ask(AgentCall::Read {
            path: path.clone(),
            full: args.get("outputs").and_then(Value::as_str) == Some("full"),
            cells: args.get("cells").and_then(Value::as_array).map(|ids| {
                ids.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            }),
        }),
        "edit_cell" => edit(CellOp::Source {
            id: str_arg(args, "cell_id")?.into(),
            source: str_arg(args, "source")?.into(),
        }),
        "delete_cell" => edit(CellOp::Delete {
            id: str_arg(args, "cell_id")?.into(),
        }),
        "move_cell" => edit(CellOp::Move {
            id: str_arg(args, "cell_id")?.into(),
            to: args
                .get("to")
                .and_then(Value::as_u64)
                .ok_or("`to` is required")? as usize,
        }),
        "insert_cell" => {
            let kind = match args.get("kind").and_then(Value::as_str) {
                Some("markdown") => CellKind::Markdown,
                Some("raw") => CellKind::Raw,
                _ => CellKind::Code,
            };
            // The position is read now: `after` names a cell, never an index.
            let index = match args.get("after").and_then(Value::as_str) {
                None => 0,
                Some(after) => {
                    let order = cell_order(notebooks, project_id, &root, &agent, &path)?;
                    order
                        .iter()
                        .position(|id| id == after)
                        .map(|n| n + 1)
                        .ok_or_else(|| format!("No cell with id {after}"))?
                }
            };
            edit(CellOp::Insert {
                index,
                id: None,
                kind,
                source: str_arg(args, "source")?.into(),
            })
        }
        "run_cells" => {
            let cells: Vec<String> = args
                .get("cell_ids")
                .and_then(Value::as_array)
                .ok_or("`cell_ids` is required")?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            let started = match &facts.space_user {
                None => ask(AgentCall::Run {
                    path: path.clone(),
                    cells: cells.clone(),
                })?,
                Some(user) => {
                    if cells.is_empty()
                        || cells
                            .iter()
                            .enumerate()
                            .any(|(n, id)| cells[..n].contains(id))
                    {
                        return Err("`cell_ids` must name each cell once, and at least one".into());
                    }
                    let seen = ask(AgentCall::Show {
                        path: path.clone(),
                        cells: cells.clone(),
                    })?;
                    let shown: Vec<(String, String)> =
                        serde_json::from_value(seen["cells"].clone()).map_err(|e| e.to_string())?;
                    user.confirm(step(&path, &seen, &shown, None))?;
                    ask(AgentCall::RunShown {
                        path: path.clone(),
                        kernel: seen["kernel"].as_u64().unwrap_or_default(),
                        shown,
                    })?
                }
            };
            if started["status"] != "running" {
                return Ok(started);
            }
            let runs: Vec<NotebookRunId> = started["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str()?.parse().ok())
                .collect();
            let most = if facts.space_user.is_some() {
                SPACE_WAIT
            } else {
                600
            };
            let wait = Duration::from_secs(
                args.get("timeout")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_WAIT)
                    .min(most),
            );
            let until = Instant::now() + wait;
            loop {
                let state = ask(AgentCall::Runs {
                    path: path.clone(),
                    runs: runs.clone(),
                })?;
                if state["done"] == true {
                    let read = ask(AgentCall::Read {
                        path: path.clone(),
                        full: false,
                        cells: Some(cells),
                    })?;
                    return Ok(
                        json!({"status": "done", "runs": state["runs"], "notebook": read["notebook"]}),
                    );
                }
                if Instant::now() >= until {
                    return Ok(
                        json!({"status": "running", "runs": state["runs"], "note": "Still running; call read_notebook later."}),
                    );
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        }
        "kernel" if facts.space_user.is_some() && args["action"] != "status" => {
            let action = str_arg(args, "action")?.to_string();
            if !matches!(action.as_str(), "interrupt" | "restart") {
                return Err(format!("Unknown kernel action: {action}"));
            }
            let seen = ask(AgentCall::Show {
                path: path.clone(),
                cells: vec![],
            })?;
            if let Some(user) = &facts.space_user {
                user.confirm(step(&path, &seen, &[], Some(&action)))?;
            }
            let kernel = seen["kernel"].as_u64().unwrap_or_default();
            ask(AgentCall::KernelShown {
                path: path.clone(),
                kernel,
                action,
            })
        }
        "kernel" => ask(AgentCall::Kernel {
            path: path.clone(),
            action: str_arg(args, "action")?.into(),
        }),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// What the user of a space reads before cells run, or before `action` on the kernel. The code is the
/// end of the text, whole.
fn step(path: &str, seen: &Value, shown: &[(String, String)], action: Option<&str>) -> Step {
    let field = |key: &str| one_line(seen[key].as_str().unwrap_or("unknown"));
    let mut body = format!(
        "Notebook: {}\nKernel: {}\nProgram: {}\n",
        one_line(path),
        field("label"),
        field("program"),
    );
    let title = match action {
        Some("restart") => {
            body.push_str("Ends what runs, and clears the memory of the kernel.\n");
            "Restart a notebook kernel"
        }
        Some(_) => {
            body.push_str("Stops the cell that runs, also one of the user.\n");
            "Stop a notebook cell"
        }
        None => {
            body.push_str(&format!(
                "Cells: {}\nRuns on this computer with the rights of the user.\n",
                shown.len()
            ));
            "Run notebook cells"
        }
    };
    for (n, (id, source)) in shown.iter().enumerate() {
        body.push_str(&format!(
            "\nCell {} of {}, {}:\n{source}\n",
            n + 1,
            shown.len(),
            one_line(id)
        ));
    }
    Step {
        title: title.into(),
        body,
        runs: action.is_none(),
    }
}

/// The notebook's cell ids in order, from an empty edit (which changes nothing and answers them).
fn cell_order(
    notebooks: &Notebooks,
    project_id: ProjectId,
    root: &std::path::Path,
    agent: &str,
    path: &str,
) -> Result<Vec<String>, String> {
    let answer = notebooks.ask(
        project_id,
        root.to_path_buf(),
        agent.to_string(),
        AgentCall::Edit {
            path: path.to_string(),
            ops: vec![],
        },
        ANSWER,
    )?;
    Ok(answer["cells"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::mcp::registry::ProjectFacts;
    use crate::mcp::space_user::Fake;
    use kubiq_proto::bus::{To, hub};
    use kubiq_proto::notebook::{KernelChoice, NotebookRequest, RunPolicy};

    #[test]
    fn the_dialog_holds_the_whole_code_and_no_false_line() {
        let long = format!("print(1)\n{}\nend", "# x\n".repeat(500));
        let seen = json!({"label": "Python\nCell 9", "program": "/usr/bin/python3"});
        let step = step("a.ipynb", &seen, &[("c1".into(), long.clone())], None);
        assert_eq!(step.title, "Run notebook cells");
        assert!(step.runs && step.body.contains(&long), "{}", step.body);
        assert!(
            step.body.contains("Kernel: Python\\nCell 9\n"),
            "{}",
            step.body
        );
    }

    /// `KUBIQ_TEST_PYTHON=/path/to/venv/bin/python cargo test -p kubiq-host --lib a_space_runs_a_real -- --ignored`
    #[test]
    #[ignore = "needs KUBIQ_TEST_PYTHON pointing at a Python with ipykernel"]
    fn a_space_runs_a_real_cell_after_a_yes() {
        let python = std::env::var("KUBIQ_TEST_PYTHON").expect("KUBIQ_TEST_PYTHON");
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let (hub, host) = hub();
        let client = hub.connect();
        let notebooks = Notebooks::start(
            dir.path().join("config"),
            host.mailbox(To::Everyone),
            host.voice(),
        );
        let project = ProjectId::generate();
        let window = |request: NotebookRequest| {
            notebooks.submit(crate::notebook::Job::Request {
                client: client.id(),
                asker: host.mailbox(To::Client(client.id())),
                project_id: project,
                root: root.clone(),
                path: "a.ipynb".into(),
                request,
            })
        };
        // `allow` is for agents: a space still asks.
        window(NotebookRequest::Open {
            default_policy: RunPolicy::Allow,
        });
        window(NotebookRequest::StartKernel {
            choice: KernelChoice::Interpreter(python),
        });
        let mut facts = AgentFacts {
            key: "space:p/shop".into(),
            project: ProjectFacts {
                id: project.to_string(),
                path: root.display().to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let cell = cell_order(&notebooks, project, &root, &facts.key, "a.ipynb")
            .unwrap()
            .remove(0);
        let source = "open('ran', 'a').write('x'); print(6 * 7)";
        let edit = json!({"path": "a.ipynb", "cell_id": cell, "source": source});
        call(&notebooks, "edit_cell", &edit, &facts).unwrap();
        let args = json!({"path": "a.ipynb", "cell_ids": [cell]});

        let (fake, no) = Fake::user(vec![], || Err("Dialog cancelled.".into()));
        facts.space_user = Some(no);
        let until = Instant::now() + Duration::from_secs(60);
        while fake.shown.lock().unwrap().is_empty() && Instant::now() < until {
            assert!(call(&notebooks, "run_cells", &args, &facts).is_err());
            std::thread::sleep(Duration::from_millis(200));
        }
        let (_, body) = fake.dialogs().remove(0);
        assert!(body.contains(source), "{body}");
        assert!(!root.join("ran").exists());

        let (fake, yes) = Fake::user(vec![], || Ok(()));
        facts.space_user = Some(yes);
        let got = call(&notebooks, "run_cells", &args, &facts).unwrap();
        assert!(got.to_string().contains("42"), "{got}");
        assert_eq!(std::fs::read_to_string(root.join("ran")).unwrap(), "x");
        assert_eq!(fake.dialogs().len(), 1);
        call(
            &notebooks,
            "kernel",
            &json!({"path": "a.ipynb", "action": "status"}),
            &facts,
        )
        .unwrap();
        assert!(fake.dialogs().is_empty());
        call(
            &notebooks,
            "kernel",
            &json!({"path": "a.ipynb", "action": "restart"}),
            &facts,
        )
        .unwrap();
        assert_eq!(fake.dialogs().remove(0).0, "Restart a notebook kernel");
    }
}
