//! The `kubiq-projects` server: the open projects, the projects in history, and the proposals to
//! open one or to create one (`D328`). For an agent whose reach is every open project.
//!
//! **A project in history answers its name, its folder and the time of its last opening, and
//! nothing else**: the user closed it. A proposal does nothing until the user accepts its card, and
//! no lease covers one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use kubiq_proto::ask::AskField;
use kubiq_proto::bus::Voice;
use kubiq_proto::ids::{ConnectionId, ProjectId};
use kubiq_proto::messages::{AgentReach, Message};
use kubiq_proto::projects::ProjectHealth;
use serde_json::{Value, json};

use super::ServiceReach;
use super::agents::{self, Act, AgentsAsk};
use super::catalogue::KUBIQ_PROJECTS;
use super::registry::AgentFacts;
use crate::kb::Kb;

const WAIT: Duration = Duration::from_secs(10);
/// The most tasks that a proposal of a new project holds.
const MAX_TASKS: usize = 20;

/// What the run loop says about one project.
#[derive(Clone, Debug)]
pub struct ProjectRow {
    pub id: ProjectId,
    pub name: String,
    pub path: String,
    /// A window holds it.
    pub open: bool,
    /// It runs on another machine, so its folder is not here.
    pub remote: bool,
    pub last_opened: Option<DateTime<Utc>>,
    /// The number of tasks for each status. Empty for a project in history.
    pub tasks: BTreeMap<&'static str, usize>,
    /// The title and the phase of each mission. Empty for a project in history.
    pub missions: Vec<(String, &'static str)>,
}

/// Where a new project comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A folder that is there.
    Folder,
    /// A repository to clone.
    Clone {
        url: String,
        /// The label of the connection that the agent asked for.
        asked: Option<String>,
        /// The connection that lends its access, by id and label. The coordinator finds it.
        via: Option<(ConnectionId, String)>,
    },
    /// A folder that Kubiq makes.
    New { git: bool },
}

/// A project that an agent proposes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub name: String,
    pub path: PathBuf,
    pub source: Source,
    pub reason: String,
    /// The titles of its first tasks.
    pub tasks: Vec<String>,
}

const NAME: &str = "Name";
const FOLDER: &str = "Folder";

impl Proposal {
    /// What the user can change on the card.
    pub fn fields(&self) -> Vec<AskField> {
        let field = |label: &str, value: String| AskField {
            label: label.to_string(),
            value,
        };
        vec![
            field(NAME, self.name.clone()),
            field(FOLDER, self.path.display().to_string()),
        ]
    }

    /// Take what the user left in the fields. An empty field changes nothing.
    pub fn edit(&mut self, fields: &[AskField]) {
        for field in fields {
            let value = field.value.trim();
            match field.label.as_str() {
                _ if value.is_empty() => {}
                NAME => self.name = value.to_string(),
                FOLDER => self.path = PathBuf::from(value),
                _ => {}
            }
        }
    }
}

pub fn reach(asks: flume::Sender<AgentsAsk>, wake: Voice, kb: Arc<Kb>) -> ServiceReach {
    ServiceReach {
        slug: KUBIQ_PROJECTS,
        call: Arc::new(move |tool, arguments, facts| {
            if facts.reach != AgentReach::Kubiq {
                return Err("this server is for an agent whose definition reaches every open \
                            project"
                    .to_string());
            }
            match tool {
                "project_list" => {
                    let agents = states(facts, &asks, &wake)?;
                    Ok(list(&rows(&asks, &wake)?, &agents))
                }
                "project_overview" => {
                    let name = needed(arguments, "project")?;
                    let rows = rows(&asks, &wake)?;
                    let row = pick(name, rows.iter().filter(|row| row.open))
                        .map_err(|error| closed(name, &rows).unwrap_or(error))?;
                    let agents = states(facts, &asks, &wake)?;
                    Ok(overview(row, &agents, &kb))
                }
                "project_open" => {
                    let rows = rows(&asks, &wake)?;
                    let row = pick(needed(arguments, "project")?, rows.iter())?;
                    let act = Act::Open {
                        project: row.id,
                        reason: needed(arguments, "reason")?.to_string(),
                    };
                    agents::act(facts, &asks, &wake, act)
                }
                "project_create" => {
                    agents::act(facts, &asks, &wake, Act::Create(proposal(arguments)?))
                }
                _ => Err(format!("unknown tool '{tool}'")),
            }
        }),
    }
}

fn needed<'a>(arguments: &'a Value, name: &str) -> Result<&'a str, String> {
    agents::text(arguments, name).ok_or(format!("needs a non-empty '{name}' argument"))
}

fn rows(asks: &flume::Sender<AgentsAsk>, wake: &Voice) -> Result<Vec<ProjectRow>, String> {
    let (answer, answered) = flume::bounded(1);
    asks.send(AgentsAsk::Projects { answer })
        .map_err(|_| "this host has no projects to list".to_string())?;
    wake.say(Message::Ping { nonce: 0 });
    answered
        .recv_timeout(WAIT)
        .map_err(|_| "the host did not answer in time".to_string())
}

/// The project, the name and the state of each agent of the open projects.
fn states(
    facts: &AgentFacts,
    asks: &flume::Sender<AgentsAsk>,
    wake: &Voice,
) -> Result<Vec<(ProjectId, String, &'static str)>, String> {
    let listing = agents::rows(facts, asks, wake)?;
    Ok(listing
        .rows
        .iter()
        .map(|row| {
            let digest = row.digest.as_ref().map(crate::digest::Shared::snapshot);
            (row.project, row.handle.clone(), agents::state(row, digest.as_ref()))
        })
        .collect())
}

/// The one project that `name` says, by id or by name.
fn pick<'a>(
    name: &str,
    rows: impl Iterator<Item = &'a ProjectRow>,
) -> Result<&'a ProjectRow, String> {
    let rows: Vec<&ProjectRow> = rows.collect();
    if let Some(row) = rows.iter().find(|row| row.id.to_string() == name) {
        return Ok(row);
    }
    let named: Vec<&ProjectRow> = rows.into_iter().filter(|row| row.name == name).collect();
    match named.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("there is no project '{name}': project_list names them")),
        _ => Err(format!("'{name}' names several projects: use the id")),
    }
}

fn closed(name: &str, rows: &[ProjectRow]) -> Option<String> {
    pick(name, rows.iter().filter(|row| !row.open)).ok()?;
    Some(format!(
        "the project '{name}' is not open, so its content is out of reach. Propose project_open."
    ))
}

fn list(rows: &[ProjectRow], agents: &[(ProjectId, String, &'static str)]) -> Value {
    let open: Vec<Value> = rows
        .iter()
        .filter(|row| row.open)
        .map(|row| {
            let own = || agents.iter().filter(|(project, ..)| *project == row.id);
            json!({
                "project": row.name,
                "id": row.id.to_string(),
                "folder": row.path,
                "tasks": row.tasks,
                "agents": own().count(),
                "agents_that_need_the_user": own().filter(|it| it.2 == "needs_you").count(),
            })
        })
        .collect();
    let history: Vec<Value> = rows
        .iter()
        .filter(|row| !row.open)
        .map(|row| {
            let folder = match row.remote {
                true => "on another machine",
                false => match crate::health::probe(Path::new(&row.path)) {
                    ProjectHealth::Ok => "there",
                    ProjectHealth::Missing => "missing",
                    _ => "not readable",
                },
            };
            json!({
                "project": row.name,
                "id": row.id.to_string(),
                "folder": row.path,
                "folder_is": folder,
                "last_opened": row.last_opened.map(|it| it.to_rfc3339()),
            })
        })
        .collect();
    json!({"open": open, "history": history})
}

fn overview(
    row: &ProjectRow,
    agents: &[(ProjectId, String, &'static str)],
    kb: &Kb,
) -> Value {
    let folder = Path::new(&row.path);
    let checkout = (!row.remote)
        .then(|| git2::Repository::discover(folder).ok())
        .flatten()
        .and_then(|repo| repo.workdir().map(Path::to_path_buf));
    let wiki: Vec<String> = kb
        .sources(row.id, folder)
        .into_iter()
        .map(|it| it.source.name)
        .collect();
    json!({
        "project": row.name,
        "id": row.id.to_string(),
        "folder": row.path,
        "branch": checkout.as_deref().and_then(crate::git::worktree::head_branch),
        "uncommitted_files": checkout.as_deref().and_then(crate::git::worktree::changes),
        "tasks": row.tasks,
        "missions": row
            .missions
            .iter()
            .map(|(title, phase)| json!({"mission": title, "phase": phase}))
            .collect::<Vec<_>>(),
        "wiki_sources": wiki,
        "agents": agents
            .iter()
            .filter(|(project, ..)| *project == row.id)
            .map(|(_, agent, state)| json!({"agent": agent, "state": state}))
            .collect::<Vec<_>>(),
    })
}

fn proposal(arguments: &Value) -> Result<Proposal, String> {
    let path = PathBuf::from(needed(arguments, "folder")?);
    is_plain(&path)?;
    let leaf = path
        .file_name()
        .and_then(|it| it.to_str())
        .ok_or("'folder' has no name")?;
    let url = agents::text(arguments, "url");
    let source = match (needed(arguments, "source")?, url) {
        ("folder", None) => Source::Folder,
        ("new", None) => Source::New {
            git: arguments.get("git").and_then(Value::as_bool).unwrap_or(true),
        },
        ("clone", Some(url)) if kubiq_proto::repos::is_fetchable_url(url) => Source::Clone {
            url: url.to_string(),
            asked: agents::text(arguments, "connection").map(str::to_string),
            via: None,
        },
        ("clone", Some(_)) => return Err("Kubiq can clone an https or an ssh address".to_string()),
        ("clone", None) => return Err("the source 'clone' needs a 'url'".to_string()),
        ("folder" | "new", Some(_)) => {
            return Err("only the source 'clone' takes a 'url'".to_string());
        }
        (other, _) => {
            return Err(format!("unknown source '{other}': use folder, clone or new"));
        }
    };
    let tasks: Vec<String> = match arguments.get("tasks") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(titles)) => titles
            .iter()
            .map(|it| it.as_str().map(str::trim).filter(|it| !it.is_empty()))
            .map(|it| it.map(str::to_string).ok_or("each task is a title".to_string()))
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("'tasks' must be a list of titles".to_string()),
    };
    if tasks.len() > MAX_TASKS {
        return Err(format!("at most {MAX_TASKS} first tasks"));
    }
    let proposal = Proposal {
        name: agents::text(arguments, "name").unwrap_or(leaf).to_string(),
        source,
        reason: needed(arguments, "reason")?.to_string(),
        tasks,
        path,
    };
    fits(&proposal)?;
    Ok(proposal)
}

fn is_plain(path: &Path) -> Result<(), String> {
    let up = |part| matches!(part, std::path::Component::ParentDir);
    match path.is_absolute() && !path.components().any(up) {
        true => Ok(()),
        false => Err("the folder must be an absolute path with no '..'".to_string()),
    }
}

/// Whether the folder is what the source needs. Asked for the proposal, and again when the user
/// accepts, because the user can change it. Nothing is ever overwritten.
pub fn fits(proposal: &Proposal) -> Result<(), String> {
    is_plain(&proposal.path)?;
    let folder = proposal.path.display();
    if proposal.source == Source::Folder {
        return match proposal.path.is_dir() {
            true => Ok(()),
            false => Err(format!("{folder} is not a folder. Use the source 'new' to make it.")),
        };
    }
    let free = match std::fs::read_dir(&proposal.path) {
        Ok(mut entries) => entries.next().is_none(),
        Err(_) => std::fs::symlink_metadata(&proposal.path).is_err(),
    };
    match free {
        true => Ok(()),
        false => Err(format!("{folder} is there and is not empty")),
    }
}

/// Make the folder of [`Source::New`]. A folder that this made and could not finish goes again.
pub fn make(path: &Path, git: bool) -> Result<(), String> {
    let was_there = path.is_dir();
    std::fs::create_dir_all(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if git && let Err(error) = git2::Repository::init(path) {
        if !was_there {
            let _ = std::fs::remove_dir_all(path);
        }
        return Err(format!("git init: {}", error.message()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, open: bool) -> ProjectRow {
        ProjectRow {
            id: ProjectId::generate(),
            name: name.to_string(),
            path: "/no/such/folder".to_string(),
            open,
            remote: false,
            last_opened: None,
            tasks: BTreeMap::new(),
            missions: Vec::new(),
        }
    }

    #[test]
    fn history_answers_no_content_and_a_shared_name_needs_the_id() {
        let rows = [row("web", true), row("api", false), row("api", false)];
        let answer = list(&rows, &[(rows[0].id, "claude".to_string(), "needs_you")]);
        assert_eq!(answer["open"][0]["agents_that_need_the_user"], 1);
        assert_eq!(answer["history"][0]["folder_is"], "missing");
        assert!(answer["history"][0].get("tasks").is_none());

        assert!(pick("api", rows.iter()).unwrap_err().contains("use the id"));
        assert_eq!(pick(&rows[2].id.to_string(), rows.iter()).unwrap().id, rows[2].id);
        assert!(closed("web", &rows).is_none());
        let refused = closed(&rows[1].id.to_string(), &rows).unwrap();
        assert!(refused.contains("project_open"));
    }

    #[test]
    fn a_proposal_never_takes_a_folder_that_holds_something() {
        let dir = tempfile::TempDir::new().unwrap();
        let full = dir.path().join("full");
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("a"), "a").unwrap();
        let ask = |folder: &Path, source: &str, url: Option<&str>| {
            proposal(&json!({
                "folder": folder.display().to_string(), "source": source, "url": url,
                "reason": "because", "tasks": ["one"],
            }))
        };
        assert_eq!(ask(&full, "folder", None).unwrap().name, "full");
        assert!(ask(&full, "new", None).unwrap_err().contains("not empty"));
        let url = Some("https://example.com/a/b.git");
        assert!(ask(&full, "clone", url).unwrap_err().contains("not empty"));
        let fresh = dir.path().join("fresh");
        assert!(ask(&fresh, "folder", None).is_err());
        assert!(ask(&fresh, "clone", Some("file:///etc")).is_err());
        assert!(ask(&fresh, "new", url).is_err());
        assert!(ask(Path::new("fresh"), "new", None).is_err());
        assert!(ask(&dir.path().join("../up"), "new", None).is_err());

        let made = ask(&fresh, "new", None).unwrap();
        assert_eq!(made.source, Source::New { git: true });
        make(&made.path, true).unwrap();
        assert!(fresh.join(".git").is_dir());
        assert!(fits(&made).unwrap_err().contains("not empty"));
    }
}
