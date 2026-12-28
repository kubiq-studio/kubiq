//! What an agent does over several projects, as the coordinator runs it (`D328`): the way into
//! another open project, the writes that the user accepted there, and the proposals to open or to
//! create a project. The table of what crosses is [`crate::mcp::cross`], and the cards and the
//! leases are the ones of [`crate::crew`].

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::crew::{Action, CREATE, OPEN, proposal};
use crate::mcp::catalogue::{
    KUBIQ_DOC, KUBIQ_KB, KUBIQ_SQL_READ, KUBIQ_SQL_WRITE, KUBIQ_STORE_READ, KUBIQ_STORE_WRITE,
    KUBIQ_TESTS, MANAGE_KUBIQ_TASKS,
};
use crate::mcp::cross::{Access, Call, CrossReach, Entry, Named, access, inside, needs_folder};
use crate::mcp::projects::{ProjectRow, Proposal, Source, fits, make};
use crate::mcp::registry::AgentFacts;
use kubiq_proto::connectors::Connection;
use kubiq_proto::ids::{CloneId, ConnectionId};
use kubiq_proto::messages::AgentReach;
use kubiq_proto::mission::Phase;
use kubiq_proto::projects::StorageMode;
use kubiq_proto::repos::{CloneError, CloneRequest, RepoSource};

/// The most characters of a result that a settled call gives to its agent.
const MAX_RESULT: usize = 4_000;

/// A project that the user let an agent open or create, until its window has it.
pub(super) struct Proposed {
    /// The agent's window, which opens the project.
    pub client: ClientId,
    agent: AgentId,
    waits: Waits,
    /// The first words of the answer.
    done: String,
    /// The titles of the first tasks of a clone.
    tasks: Vec<String>,
}

enum Waits {
    /// The window opens it.
    Window(ProjectId),
    Clone(CloneId),
}

/// A write in another project that the user accepted.
pub(super) struct AcceptedCall {
    about: String,
    call: Call,
    facts: AgentFacts,
}

/// Run the accepted calls, on the thread that settles the batch, and say what each one answered.
pub(super) fn run_accepted(cross: &CrossReach, calls: Vec<AcceptedCall>) -> String {
    let lines: Vec<String> = calls
        .into_iter()
        .map(|AcceptedCall { about, call, facts }| {
            let mut arguments = call.arguments;
            // Nobody waits on this thread, so a test run answers its ids.
            if call.tool == "tests_run"
                && let Some(arguments) = arguments.as_object_mut()
            {
                arguments.insert("wait".to_string(), Value::Bool(false));
            }
            match cross.run(call.server, &call.tool, &arguments, &facts) {
                Ok(value) => format!(
                    "- The user accepted {about}. {}",
                    crate::crew::cut(&crate::mcp::server::said(call.server, value), MAX_RESULT)
                ),
                Err(error) => format!("- The user accepted {about}, but it failed: {error}"),
            }
        })
        .collect();
    format!("[Kubiq] Your actions:\n{}", lines.join("\n"))
}

/// The project that an add answered, or why there is none.
pub(super) fn project_of_replies(replies: &[Reply]) -> Result<ProjectId, String> {
    let found = replies.iter().find_map(|reply| match reply.message() {
        Message::ProjectAdded { project } | Message::ProjectChanged { project } => {
            Some(Ok(project.record.id))
        }
        Message::ProjectError { error, .. } => Some(Err(error.clone())),
        _ => None,
    });
    found.unwrap_or_else(|| Err("the project was not added".to_string()))
}

pub(super) fn clone_failure(error: &CloneError) -> String {
    match error {
        CloneError::Network(why) => format!("the transfer failed: {why}"),
        CloneError::Auth => {
            "the server refused access. The user can clone it with a connection.".to_string()
        }
        CloneError::HostKey(why) => format!("the ssh host key is not trusted: {why}"),
        CloneError::NotFound => "there is no such repository, or it is private".to_string(),
        CloneError::Exists => "the folder is there and is not empty".to_string(),
        CloneError::Unsupported(url) => format!("Kubiq cannot clone {url}"),
        CloneError::Refused(why) => why.clone(),
    }
}

impl Coordinator {
    // ── another open project ────────────────────────────────────────

    /// The one open project that `name` says. An id wins over a name.
    pub(super) fn open_project(&self, name: &str) -> Result<ProjectId, String> {
        let mut open: Vec<ProjectId> = self
            .held_projects
            .values()
            .flatten()
            .map(|id| self.projects.project_of(*id))
            .collect();
        open.sort();
        open.dedup();
        if let Some(id) = open.iter().find(|id| id.to_string() == name) {
            return Ok(*id);
        }
        open.retain(|id| self.name_of_project(*id) == name);
        match open.as_slice() {
            [one] => Ok(*one),
            [] => Err(format!(
                "no open project '{name}' in your reach. project_open proposes to open one."
            )),
            _ => Err(format!("'{name}' names several open projects: use the id")),
        }
    }

    /// The facts of a caller whose reach is every open project.
    fn wide_facts(&self, caller: AgentId) -> Result<AgentFacts, String> {
        self.agents
            .mcp_agents()
            .facts(&caller.to_string())
            .filter(|facts| facts.reach == AgentReach::Kubiq)
            .ok_or("your definition does not reach every open project".to_string())
    }

    /// Let a call into another project: at once for a read, and for a write that a lease covers.
    pub(super) fn enter_project(&mut self, caller: AgentId, named: Named) -> Result<Entry, String> {
        let facts = self.wide_facts(caller)?;
        let Some((_, home)) = self.conversation_owners.get(&caller).copied() else {
            return Err("only an agent in a chat can reach another project".to_string());
        };
        let home = self.projects.project_of(home);
        if named.project == home.to_string() || named.project == self.name_of_project(home) {
            return Ok(Entry::Go(Box::new(facts.project)));
        }
        let project = self.open_project(&named.project)?;
        let access = access(named.server, &named.tool, &named.arguments);
        if access == Access::Refused {
            return Err(format!(
                "{} works only in your own project. Ask an agent of that project.",
                named.tool
            ));
        }
        if self.is_remote(project) && needs_folder(named.server, &named.tool) {
            return Err(format!(
                "{} works on the files of the project, and that project runs on another machine. \
                 Ask an agent of that project.",
                named.tool
            ));
        }
        let action = Action::Call(Call {
            server: named.server,
            tool: named.tool,
            arguments: named.arguments,
            project,
        });
        if access != Access::Write {
            return Ok(Entry::Go(Box::new(self.project_facts(project))));
        }
        if self.has_lease(caller, &action) {
            self.note_leased(caller, &action);
            return Ok(Entry::Go(Box::new(self.project_facts(project))));
        }
        self.file_action(caller, action).map(Entry::Filed)
    }

    /// Its files are on another machine, behind a drone. Its board, its wiki and its connections are
    /// here all the same (`D132`).
    pub(super) fn is_remote(&self, project: ProjectId) -> bool {
        self.projects.owner_record(project).is_some_and(|record| record.runs_on.is_some())
    }

    /// An accepted call, checked again: the project can close while the card is open.
    pub(super) fn accept_call(
        &self,
        caller: AgentId,
        about: String,
        call: Call,
    ) -> Result<AcceptedCall, String> {
        let facts = self.wide_facts(caller)?;
        if !self.is_held(call.project) {
            return Err("that project is not open".to_string());
        }
        let facts = inside(&facts, self.project_facts(call.project));
        Ok(AcceptedCall { about, call, facts })
    }

    /// The card of a call, as [`Self::describe`] gives it.
    pub(super) fn describe_call(&self, from: &str, call: &Call) -> (String, String, String) {
        let project = self.name_of_project(call.project);
        let (does, covers) = match call.server {
            MANAGE_KUBIQ_TASKS => ("change the tasks", "changes to the tasks"),
            KUBIQ_KB => ("change the wiki", "changes to the wiki"),
            KUBIQ_DOC => ("reply in a document", "replies in the documents"),
            KUBIQ_TESTS => ("use the tests", "uses of the tests"),
            KUBIQ_SQL_READ | KUBIQ_SQL_WRITE => {
                ("read the databases", "reads of the databases")
            }
            KUBIQ_STORE_READ => ("read the object stores", "reads of the object stores"),
            KUBIQ_STORE_WRITE => ("use the object stores", "uses of the object stores"),
            _ => ("make a change", "changes"),
        };
        let about = ["title", "name", "path", "suite", "connection"]
            .iter()
            .find_map(|key| call.arguments.get(key).and_then(Value::as_str))
            .map(|it| format!(" \u{201c}{}\u{201d}", crate::crew::cut(it, 120)))
            .unwrap_or_default();
        (
            format!(
                "{from} requires permission: {does} of the other project {project}, with {}{about}.",
                call.tool
            ),
            format!("{covers} of {project} by {from}"),
            serde_json::to_string_pretty(&call.arguments).unwrap_or_default(),
        )
    }

    pub(super) fn end_leases_of_closed_projects(&mut self) {
        let mut crew = std::mem::take(&mut self.crew);
        let lost = crew.end_leases(|project| self.is_held(project));
        self.crew = crew;
        for agent in lost {
            self.publish_control(agent);
        }
    }

    // ── the catalogue ───────────────────────────────────────────────

    /// Every project, with the content of the open ones only.
    pub(super) fn project_rows(&self) -> Vec<ProjectRow> {
        let mut work = self.work.lock();
        self.projects
            .records()
            .iter()
            .filter(|record| !record.system)
            .filter_map(|record| {
                let open = self.is_held(record.id);
                if record.temporary && !open {
                    return None;
                }
                let mut counts = BTreeMap::new();
                let mut missions = Vec::new();
                if open {
                    for task in work.tasks(record.id).1 {
                        *counts.entry(task.status.label()).or_default() += 1;
                        if task.level.is_some() {
                            missions.push((task.title, Phase::of(task.status).label()));
                        }
                    }
                }
                Some(ProjectRow {
                    id: record.id,
                    name: record.name.clone(),
                    path: record.path.clone(),
                    open,
                    remote: record.runs_on.is_some(),
                    last_opened: record.last_opened_at,
                    tasks: counts,
                    missions,
                })
            })
            .collect()
    }

    // ── proposals ───────────────────────────────────────────────────

    pub(super) fn propose_open(
        &mut self,
        caller: AgentId,
        project: ProjectId,
        reason: String,
    ) -> Result<Value, String> {
        self.wide_facts(caller)?;
        if self.is_held(project) {
            return Ok(json!({"status": "open", "note": "The project is open already."}));
        }
        self.can_open(project)?;
        self.file_action(caller, Action::Open { project, reason })
    }

    fn can_open(&self, project: ProjectId) -> Result<(), String> {
        let folder = &self.projects.record(project).ok_or("there is no such project")?.path;
        // The window connects to its machine, and only that machine knows its folder.
        if self.is_remote(project) {
            return Ok(());
        }
        match Path::new(folder).is_dir() {
            true => Ok(()),
            false => Err(format!("its folder {folder} is not there")),
        }
    }

    pub(super) fn propose_create(
        &mut self,
        caller: AgentId,
        mut project: Proposal,
    ) -> Result<Value, String> {
        self.wide_facts(caller)?;
        self.is_new(&project)?;
        if let Source::Clone { url, asked, via } = &mut project.source {
            *via = connection_for(&self.settings.host().connections, url, asked.as_deref())?;
        }
        self.file_action(caller, Action::Create(project))
    }

    fn is_new(&self, project: &Proposal) -> Result<(), String> {
        fits(project)?;
        let path = std::fs::canonicalize(&project.path).unwrap_or(project.path.clone());
        let known = self
            .projects
            .records()
            .iter()
            .find(|record| Path::new(&record.path) == path);
        match known {
            Some(record) => Err(format!(
                "that folder is the project '{}' already: use project_open",
                record.name
            )),
            None => Ok(()),
        }
    }

    /// The card of a proposal. `None` for an action that is not one.
    pub(super) fn proposal_card(
        &self,
        from: &str,
        action: &Action,
    ) -> Option<kubiq_proto::ask::AskQuestion> {
        match action {
            Action::Open { project, reason } => {
                let name = self.name_of_project(*project);
                let folder = self.projects.record(*project).map(|it| it.path.clone());
                Some(proposal(
                    format!(
                        "{from} requires permission: open the project {name}, behind the one on screen."
                    ),
                    OPEN,
                    &format!(
                        "Folder: {}{}\nReason: {reason}",
                        folder.unwrap_or_default(),
                        match self.is_remote(*project) {
                            true => ", on another machine",
                            false => "",
                        }
                    ),
                    Vec::new(),
                ))
            }
            Action::Create(new) => {
                let source = match &new.source {
                    Source::Folder => "a folder that is there".to_string(),
                    Source::Clone { url, via, .. } => match via {
                        Some((_, label)) => {
                            format!(
                                "a clone of {url}, with your connection \u{201c}{label}\u{201d}"
                            )
                        }
                        None => format!("a clone of {url}"),
                    },
                    Source::New { git: true } => "a new folder, with git init".to_string(),
                    Source::New { git: false } => "a new folder".to_string(),
                };
                let mut body = format!(
                    "Name: {}\nFolder: {}\nFrom: {source}\nReason: {}",
                    new.name,
                    new.path.display(),
                    new.reason
                );
                if !new.tasks.is_empty() {
                    body.push_str(&format!("\nFirst tasks:\n- {}", new.tasks.join("\n- ")));
                }
                Some(proposal(
                    format!(
                        "{from} requires permission: create the project {} from {source}, in {}.",
                        new.name,
                        new.path.display()
                    ),
                    CREATE,
                    &body,
                    new.fields(),
                ))
            }
            _ => None,
        }
    }

    /// Ask the window to open the project. The agent hears when it is open.
    pub(super) fn open_accepted(
        &mut self,
        client: ClientId,
        agent: AgentId,
        project: ProjectId,
    ) -> Result<(), String> {
        self.can_open(project)?;
        let done = "The user accepted, and".to_string();
        self.open_behind(client, agent, project, done);
        Ok(())
    }

    fn open_behind(
        &mut self,
        client: ClientId,
        agent: AgentId,
        project: ProjectId,
        done: String,
    ) {
        self.proposed.push(Proposed {
            client,
            agent,
            waits: Waits::Window(project),
            done,
            tasks: Vec::new(),
        });
        let message = Message::OpenProjectBehind {
            project_id: project,
        };
        self.host.send(To::Client(client), message);
    }

    /// The window opened the project, or could not.
    pub(super) fn opened_behind(
        &mut self,
        client: ClientId,
        project: ProjectId,
        error: Option<String>,
    ) {
        let (ours, rest) = std::mem::take(&mut self.proposed)
            .into_iter()
            .partition(|it| {
                it.client == client && matches!(it.waits, Waits::Window(id) if id == project)
            });
        self.proposed = rest;
        let ours: Vec<Proposed> = ours;
        if ours.is_empty() {
            return;
        }
        let name = self.name_of_project(project);
        if error.is_none() {
            let replies = self.projects.opened(project);
            self.answer(client, replies);
        }
        for Proposed { agent, done, .. } in ours {
            let text = match &error {
                None => format!(
                    "[Kubiq] {done} the project '{name}' ({project}) is open. You can use it now.{}",
                    match self.is_remote(project) {
                        true => " It runs on another machine, and an agent can start there when the \
                                 window is connected to it.",
                        false => "",
                    }
                ),
                Some(error) => {
                    format!("[Kubiq] {done} the project '{name}' did not open: {error}")
                }
            };
            self.tell(agent, text);
        }
    }

    fn tell(&mut self, agent: AgentId, text: String) {
        if let Some((client, _)) = self.conversation_owners.get(&agent).copied() {
            self.answer_as_turn(client, agent, text);
        }
    }

    pub(super) fn create_accepted(
        &mut self,
        client: ClientId,
        agent: AgentId,
        new: Proposal,
    ) -> Result<(), String> {
        self.is_new(&new)?;
        match &new.source {
            Source::Clone { url, via, .. } => {
                let clone_id = CloneId::generate();
                let parent = new.path.parent().ok_or("the folder has no parent")?;
                let folder = new.path.file_name().and_then(|it| it.to_str());
                let request = CloneRequest {
                    clone_id,
                    source: match via {
                        Some((connection, _)) => RepoSource::Connection {
                            connection: *connection,
                            repo: String::new(),
                            clone_url: url.clone(),
                        },
                        None => RepoSource::Url(url.clone()),
                    },
                    branch: None,
                    shallow: false,
                    parent: parent.display().to_string(),
                    name: folder.ok_or("the folder has no name")?.to_string(),
                    ephemeral: false,
                };
                let (asker, _) = self.sinks(client);
                self.repos.clone(client, request, asker);
                self.proposed.push(Proposed {
                    client,
                    agent,
                    waits: Waits::Clone(clone_id),
                    done: new.name,
                    tasks: new.tasks,
                });
                return Ok(());
            }
            Source::New { git } => make(&new.path, *git)?,
            Source::Folder => {}
        }
        let replies = self.projects.add(
            &new.path.display().to_string(),
            Some(new.name),
            None,
            None,
            false,
            StorageMode::KubiqManaged,
        );
        let made = project_of_replies(&replies);
        self.answer(client, replies);
        self.created(client, agent, made?, new.tasks);
        Ok(())
    }

    /// A clone ended. It is an agent's when this table has it.
    pub(super) fn cloned_for_agent(&mut self, clone: CloneId, made: Result<ProjectId, String>) {
        let ours = |it: &Proposed| matches!(it.waits, Waits::Clone(id) if id == clone);
        let Some(at) = self.proposed.iter().position(ours) else {
            return;
        };
        let Proposed {
            client,
            agent,
            tasks,
            done: name,
            ..
        } = self.proposed.remove(at);
        match made {
            Ok(project) => {
                // The clone took the name of its folder.
                if self.name_of_project(project) != name {
                    let replies = self.projects.update(
                        project,
                        Some(name),
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                        None,
                    );
                    self.answer(client, replies);
                }
                self.created(client, agent, project, tasks);
            }
            Err(error) => self.tell(
                agent,
                format!("[Kubiq] The user accepted, but the clone of '{name}' failed: {error}"),
            ),
        }
    }

    fn created(
        &mut self,
        client: ClientId,
        agent: AgentId,
        project: ProjectId,
        tasks: Vec<String>,
    ) {
        let count = tasks.len();
        // The board shows a new task first.
        for title in tasks.into_iter().rev() {
            self.work_job(client, project, |work| work.create(project, title, None));
        }
        let done = format!(
            "The user accepted. The project was created with {count} first tasks, and"
        );
        self.open_behind(client, agent, project, done);
    }
}

/// The connection that lends its access to the clone of `url`. With no name it is the only one that
/// signs in to that server, and none for a server that no connection signs in to.
fn connection_for(
    connections: &[Connection],
    url: &str,
    asked: Option<&str>,
) -> Result<Option<(ConnectionId, String)>, String> {
    let fits: Vec<&Connection> = connections
        .iter()
        .filter(|it| crate::repos::lend::is_own_host(it, url))
        .filter(|it| asked.is_none_or(|name| it.label == name))
        .collect();
    match (fits.as_slice(), asked) {
        ([one], _) => Ok(Some((one.id, one.label.clone()))),
        ([], None) => Ok(None),
        ([], Some(name)) => Err(format!(
            "no connection '{name}' signs in to the server of {url}"
        )),
        (several, _) => Err(format!(
            "several connections sign in to that server. Name one in 'connection': {}",
            several
                .iter()
                .map(|it| it.label.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One connection to the server is used without a word. Several need a name, and a connection
    /// never goes to a server that is not its own.
    #[test]
    fn a_clone_uses_the_connection_of_its_own_server() {
        let github = |label: &str| -> Connection {
            serde_json::from_value(json!({
                "id": ConnectionId::generate(),
                "provider": "github",
                "label": label,
                "instance": null,
                "auth": "token",
                "account": "ada",
            }))
            .unwrap()
        };
        let label = |found: Option<(ConnectionId, String)>| found.map(|it| it.1);
        let url = "https://github.com/a/b.git";
        let one = [github("work")];
        assert_eq!(
            label(connection_for(&one, url, None).unwrap()).as_deref(),
            Some("work")
        );
        let elsewhere = "https://example.com/a/b.git";
        assert_eq!(connection_for(&one, elsewhere, None).unwrap(), None);
        assert!(connection_for(&one, elsewhere, Some("work")).is_err());
        let two = [github("work"), github("home")];
        let error = connection_for(&two, url, None).unwrap_err();
        assert!(error.contains("work, home"), "{error}");
        let found = connection_for(&two, url, Some("home")).unwrap();
        assert_eq!(label(found).as_deref(), Some("home"));
    }
}
