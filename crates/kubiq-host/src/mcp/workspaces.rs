//! The workspace tools of the `project-info` server (D252): `list_workspaces`
//! and `create_workspace`.
//!
//! The records live in the coordinator's catalogue, so each call is a round trip to the run loop.
//! The call puts a [`WorkspaceAsk`] on a channel, wakes the run loop through the host's own voice,
//! and waits for the answer, at most [`WAIT`]. Each call runs on a thread of its own, as every
//! [`super::ServiceReach`] call does.
//!
//! - `list_workspaces` gets what the git read needs from the coordinator and reads git on its own
//!   thread. Any agent with `project-info` may call it.
//! - `create_workspace` runs the create a window runs: the git thread, the record, the catalogue
//!   broadcast. It never spawns. An agent whose definition does not grant `may_create_workspace`
//!   is refused.
//!
//! `project_info` and `whoami` are answered here too, by [`super::tools`], because one service
//! answers the whole server.

use std::sync::Arc;
use std::time::Duration;

use kubiq_proto::bus::Voice;
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::messages::Message;
use kubiq_proto::workspace::{BranchSpec, NewWorkspace, WorkspaceBinding, WorkspaceRecord};
use serde_json::{Value, json};

use super::ServiceReach;
use super::catalogue::PROJECT_INFO;
use super::registry::AgentFacts;
use crate::git::worktree::Context;

/// The longest a call waits for the run loop. A create checks out a tree, which takes a while on
/// a large repository.
pub const WAIT: Duration = Duration::from_secs(120);

/// One workspace tool call, as the coordinator receives it.
pub enum WorkspaceAsk {
    /// Answer what [`crate::git::worktree::list`] needs for the project.
    List {
        project: ProjectId,
        answer: flume::Sender<Result<Context, String>>,
    },
    /// Create a workspace and answer its record.
    Create {
        project: ProjectId,
        spec: NewWorkspace,
        answer: flume::Sender<Result<WorkspaceRecord, String>>,
    },
}

/// The `project-info` server as a service: the workspace tools go to the coordinator through
/// `asks`, and `wake` tells the run loop to look.
pub fn reach(asks: flume::Sender<WorkspaceAsk>, wake: Voice) -> ServiceReach {
    ServiceReach {
        slug: PROJECT_INFO,
        call: Arc::new(move |tool, arguments, facts| call(tool, arguments, facts, &asks, &wake)),
    }
}

/// Call one `project-info` tool.
pub fn call(
    tool: &str,
    arguments: &Value,
    facts: &AgentFacts,
    asks: &flume::Sender<WorkspaceAsk>,
    wake: &Voice,
) -> Result<Value, String> {
    match tool {
        "list_workspaces" => list(facts, asks, wake),
        "create_workspace" => create(arguments, facts, asks, wake),
        _ => super::tools::call(
            PROJECT_INFO,
            tool,
            arguments,
            facts,
            wake,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        ),
    }
}

/// The project the agent was started in: the owner, whichever workspace it runs in.
fn project_of(facts: &AgentFacts) -> Result<ProjectId, String> {
    facts
        .project
        .id
        .parse()
        .map_err(|_| "this agent is not in a project".to_string())
}

/// Put an ask on the channel, wake the run loop and wait for the answer.
fn ask<T>(
    asks: &flume::Sender<WorkspaceAsk>,
    wake: &Voice,
    make: impl FnOnce(flume::Sender<Result<T, String>>) -> WorkspaceAsk,
) -> Result<T, String> {
    let (answer, answered) = flume::bounded(1);
    asks.send(make(answer))
        .map_err(|_| "this host has no workspaces for agents to reach".to_string())?;
    wake.say(Message::Ping { nonce: 0 });
    answered
        .recv_timeout(WAIT)
        .map_err(|_| "the host did not answer in time".to_string())?
}

/// Every workspace of the agent's project, as [`Message::Workspaces`] rows.
fn list(
    facts: &AgentFacts,
    asks: &flume::Sender<WorkspaceAsk>,
    wake: &Voice,
) -> Result<Value, String> {
    let project = project_of(facts)?;
    let ctx = ask(asks, wake, |answer| WorkspaceAsk::List { project, answer })?;
    let rows = crate::git::worktree::list(&ctx).map_err(|error| error.to_string())?;
    Ok(json!({ "workspaces": rows }))
}

/// Create a linked workspace on a new branch, optionally bound to a task. A task with a bound
/// workspace answers that one.
fn create(
    arguments: &Value,
    facts: &AgentFacts,
    asks: &flume::Sender<WorkspaceAsk>,
    wake: &Voice,
) -> Result<Value, String> {
    if !facts.may_create_workspace {
        return Err(
            "this agent may not create a workspace: its definition does not grant \
             may_create_workspace"
                .to_string(),
        );
    }
    let project = project_of(facts)?;
    let branch = arguments
        .get("branch")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|branch| !branch.is_empty())
        .ok_or("needs a non-empty 'branch' argument")?
        .to_string();
    let base = arguments
        .get("base")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .map(str::to_string);
    let binding = match arguments.get("bind_task").and_then(Value::as_str) {
        None => None,
        Some(id) if id.trim().is_empty() => None,
        Some(id) => Some(WorkspaceBinding::Task(
            id.trim()
                .parse::<TaskId>()
                .map_err(|_| format!("'{id}' is not a task id"))?,
        )),
    };
    let spec = NewWorkspace {
        branch: BranchSpec::New { name: branch, base },
        binding,
        item: None,
    };
    let record = ask(asks, wake, |answer| WorkspaceAsk::Create {
        project,
        spec,
        answer,
    })?;
    Ok(json!({
        "id": record.id.to_string(),
        "name": record.name,
        "branch": record.branch,
        "base": record.base,
        "path": record.path,
        "bound_to": record.binding.map(|binding| match binding {
            WorkspaceBinding::Mission(task) | WorkspaceBinding::Task(task) => task.to_string(),
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::registry::ProjectFacts;
    use kubiq_proto::bus;
    use std::collections::HashMap;
    use std::path::Path;

    fn facts(project: ProjectId, may_create_workspace: bool) -> AgentFacts {
        AgentFacts {
            key: "agent".to_string(),
            project: ProjectFacts {
                id: project.to_string(),
                ..Default::default()
            },
            may_create_workspace,
            ..Default::default()
        }
    }

    /// A repository on `main` with one commit.
    fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("proj");
        std::fs::create_dir(&main).unwrap();
        let repo = git2::Repository::init(&main).unwrap();
        repo.set_head("refs/heads/main").unwrap();
        std::fs::write(main.join("a.txt"), "a").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("a.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let sig = git2::Signature::now("t", "t@example.com").unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, "a", &tree, &[]).unwrap();
        (dir, main)
    }

    #[test]
    fn create_workspace_is_refused_without_the_grant_and_asks_nothing() {
        let (_hub, host) = bus::hub();
        let (asks, asked) = flume::unbounded();
        let project = ProjectId::generate();
        let refused = call(
            "create_workspace",
            &json!({"branch": "feat/x"}),
            &facts(project, false),
            &asks,
            &host.voice(),
        )
        .unwrap_err();
        assert!(refused.contains("may_create_workspace"), "{refused}");
        assert!(asked.try_recv().is_err());
    }

    #[test]
    fn create_workspace_with_the_grant_asks_the_host_and_answers_the_record() {
        let (_hub, host) = bus::hub();
        let (asks, asked) = flume::unbounded::<WorkspaceAsk>();
        let project = ProjectId::generate();
        let task = TaskId::generate();
        let workspace = ProjectId::generate();
        let host_side = std::thread::spawn(move || match asked.recv().unwrap() {
            WorkspaceAsk::Create {
                project: asked_for,
                spec,
                answer,
            } => {
                assert_eq!(asked_for, project);
                assert_eq!(spec.binding, Some(WorkspaceBinding::Task(task)));
                let BranchSpec::New { name, base } = spec.branch else {
                    panic!("a new branch");
                };
                assert_eq!(name, "feat/x");
                assert_eq!(base.as_deref(), Some("main"));
                answer
                    .send(Ok(WorkspaceRecord {
                        id: workspace,
                        name: "feat-x".to_string(),
                        path: "/tmp/proj.worktrees/feat-x".to_string(),
                        branch: Some(name),
                        base,
                        origin: Default::default(),
                        binding: spec.binding,
                        item: None,
                    }))
                    .unwrap();
            }
            WorkspaceAsk::List { .. } => panic!("a create"),
        });
        let made = call(
            "create_workspace",
            &json!({"branch": "feat/x", "base": "main", "bind_task": task.to_string()}),
            &facts(project, true),
            &asks,
            &host.voice(),
        )
        .unwrap();
        host_side.join().unwrap();
        assert_eq!(made["id"], workspace.to_string());
        assert_eq!(made["branch"], "feat/x");
        assert_eq!(made["bound_to"], task.to_string());
    }

    #[test]
    fn list_workspaces_answers_the_rows_git_reads() {
        let (_hub, host) = bus::hub();
        let (asks, asked) = flume::unbounded::<WorkspaceAsk>();
        let (_dir, main) = repo();
        let project = ProjectId::generate();
        let host_side = std::thread::spawn(move || match asked.recv().unwrap() {
            WorkspaceAsk::List { answer, .. } => {
                answer
                    .send(Ok(Context {
                        project_id: project,
                        project_name: "proj".to_string(),
                        main,
                        records: Vec::new(),
                        live: HashMap::new(),
                    }))
                    .unwrap();
            }
            WorkspaceAsk::Create { .. } => panic!("a listing"),
        });
        let listed = call(
            "list_workspaces",
            &json!({}),
            &facts(project, false),
            &asks,
            &host.voice(),
        )
        .unwrap();
        host_side.join().unwrap();
        let rows = listed["workspaces"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["main"], true);
        assert_eq!(rows[0]["branch"], "main");
    }

    #[test]
    fn the_other_project_info_tools_are_still_answered() {
        let (_hub, host) = bus::hub();
        let (asks, _asked) = flume::unbounded();
        let project = ProjectId::generate();
        let info = call(
            "project_info",
            &json!({}),
            &facts(project, false),
            &asks,
            &host.voice(),
        )
        .unwrap();
        assert_eq!(info["id"], project.to_string());
    }
}
