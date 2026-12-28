//! The `project` argument: how an agent whose reach is every open project works in another one
//! (`D328`).
//!
//! No server knows about it. The listener adds the argument to the tool lists of these servers and
//! takes it off a call. The run loop resolves the name, and the handler then runs with the
//! [`ProjectFacts`] of that project. **Every rule is here and in the run loop**: an open project
//! only, a read at once, a write after the user accepts, and the rest refused.
//!
//! **Data is not read as freely as a board** (`D331`). The user opens a database or a store to the
//! agents of its project. So for an agent of another one, a read there needs the approval too, and
//! only the names of the connections do not.

use std::time::Duration;

use kubiq_proto::bus::Voice;
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::{AgentReach, Message};
use serde_json::{Value, json};

use super::agents::AgentsAsk;
use super::catalogue::{
    KUBIQ_DOC, KUBIQ_KB, KUBIQ_SQL_READ, KUBIQ_SQL_WRITE, KUBIQ_STORE_READ, KUBIQ_STORE_WRITE,
    KUBIQ_TESTS, MANAGE_KUBIQ_TASKS, PROJECT_INFO,
};
use super::registry::{AgentFacts, ProjectFacts};
use super::{KbReach, PlanReach, ServiceReach, SqlReach, WorkAccess};

const WAIT: Duration = Duration::from_secs(10);

/// What a tool does to a project that is not the caller's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// At once.
    Read,
    /// It needs the user's approval, also when it only reads data.
    Write,
    /// At once, because the tool itself asks the user, each time, with its **Apply** dialog. A
    /// lease never covers that dialog.
    Asks,
    Refused,
}

/// Whether the tools of this server take the argument at all.
pub fn covers(server: &str) -> bool {
    matches!(
        server,
        MANAGE_KUBIQ_TASKS
            | KUBIQ_KB
            | KUBIQ_DOC
            | PROJECT_INFO
            | KUBIQ_TESTS
            | KUBIQ_SQL_READ
            | KUBIQ_SQL_WRITE
            | KUBIQ_STORE_READ
            | KUBIQ_STORE_WRITE
    )
}

/// Whether the tool works on the files of the project, which are not here when it runs on another
/// machine.
pub fn needs_folder(server: &str, tool: &str) -> bool {
    server == KUBIQ_TESTS || (server, tool) == (PROJECT_INFO, "list_workspaces")
}

/// The one table of what crosses. A tool that is not in it is refused, so a new tool stays inside
/// its project until somebody decides.
pub fn access(server: &str, tool: &str, arguments: &Value) -> Access {
    match (server, tool) {
        // It reads the files again and writes what it finds.
        (KUBIQ_TESTS, "tests_list")
            if arguments.get("discover").and_then(Value::as_bool) == Some(true) =>
        {
            Access::Write
        }
        // A measured plan runs the statement, so it asks with a dialog.
        (KUBIQ_SQL_READ | KUBIQ_SQL_WRITE, "explain")
            if arguments.get("analyze").and_then(Value::as_bool) == Some(true) =>
        {
            Access::Asks
        }
        (MANAGE_KUBIQ_TASKS, "overview" | "search_tasks" | "list_tags" | "get_task")
        | (KUBIQ_KB, "list_kb_sources" | "list_kb_documents" | "read_kb_document")
        | (
            KUBIQ_DOC,
            "list_annotated_docs" | "list_my_docs" | "read_doc" | "doc_changes" | "list_annotations",
        )
        | (PROJECT_INFO, "project_info" | "list_workspaces")
        | (KUBIQ_TESTS, "tests_config_get" | "tests_list" | "tests_results")
        | (KUBIQ_SQL_READ | KUBIQ_SQL_WRITE, "list_connections")
        | (KUBIQ_STORE_READ | KUBIQ_STORE_WRITE, "connections") => Access::Read,
        (MANAGE_KUBIQ_TASKS, "create_tag" | "create_task" | "update_task" | "add_comment")
        | (
            KUBIQ_KB,
            "write_kb_document" | "create_kb_entry" | "rename_kb_entry" | "sync_kb_source",
        )
        | (KUBIQ_DOC, "reply_annotation")
        | (KUBIQ_TESTS, "tests_run")
        | (
            KUBIQ_SQL_READ | KUBIQ_SQL_WRITE,
            "list_objects" | "describe_table" | "table_properties" | "object_properties"
            | "object_ddl" | "list_roles" | "list_tablespaces" | "list_settings" | "export_dbml"
            | "query" | "list_activity" | "explain" | "get_blob" | "collections" | "find"
            | "aggregate" | "sample_schema",
        )
        | (KUBIQ_STORE_READ | KUBIQ_STORE_WRITE, "roots" | "list" | "stat" | "read_text")
        | (KUBIQ_STORE_WRITE, "mkdir") => Access::Write,
        (KUBIQ_SQL_WRITE, "execute" | "apply_changes" | "edit_rows" | "edit_documents")
        | (KUBIQ_STORE_WRITE, "delete" | "copy") => Access::Asks,
        _ => Access::Refused,
    }
}

/// Add the argument to each tool of `tools/list` that takes it.
pub fn offer(server: &str, tools: &mut [Value]) {
    for tool in tools {
        let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
        let what = match access(server, name, &Value::Null) {
            Access::Read | Access::Asks => "An open project, by name or id. Default: your own project.",
            Access::Write => {
                "An open project, by name or id. Default: your own project. For another project, \
                 the user must accept, and the result arrives as your next message."
            }
            Access::Refused => continue,
        };
        if let Some(schema) = tool.get_mut("inputSchema").and_then(Value::as_object_mut) {
            let properties = schema.entry("properties").or_insert_with(|| json!({}));
            properties["project"] = json!({"type": "string", "description": what});
        }
    }
}

/// A call that names a project.
#[derive(Clone, Debug)]
pub struct Named {
    pub server: &'static str,
    pub tool: String,
    /// With no `project`.
    pub arguments: Value,
    /// By name or id.
    pub project: String,
}

/// A call that waits for the user, or that a lease lets run. The project is resolved.
#[derive(Clone, Debug)]
pub struct Call {
    pub server: &'static str,
    pub tool: String,
    pub arguments: Value,
    pub project: ProjectId,
}

/// What the run loop says about a [`Named`] call.
#[derive(Debug)]
pub enum Entry {
    /// Run it, with these facts.
    Go(Box<ProjectFacts>),
    /// It waits for the user. This is the answer of the tool.
    Filed(Value),
}

/// Take `project` off a call of a covered server. `None` when the call names none.
pub fn named(
    server: &'static str,
    params: &Value,
    reach: AgentReach,
) -> Option<Result<Named, String>> {
    if !covers(server) {
        return None;
    }
    let mut arguments = params.get("arguments")?.clone();
    let project = match arguments.as_object_mut()?.remove("project")? {
        Value::Null => return None,
        Value::String(name) if !name.trim().is_empty() => name.trim().to_string(),
        _ => return Some(Err("'project' must be the name or the id of a project".to_string())),
    };
    // Refused and never ignored: a call that silently read the wrong board is worse than none.
    if reach != AgentReach::Kubiq {
        return Some(Err(
            "you work in one project, so do not give 'project'. The agent definition's reach must \
             be every open project."
                .to_string(),
        ));
    }
    Some(Ok(Named {
        server,
        tool: params.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        arguments,
        project,
    }))
}

/// How a call gets into another project, and what runs it there. The listener holds one and the
/// coordinator another, for the calls that the user accepted.
#[derive(Clone)]
pub struct CrossReach {
    pub asks: flume::Sender<AgentsAsk>,
    pub voice: Voice,
    pub work: WorkAccess,
    pub plan: PlanReach,
    pub kb: KbReach,
    pub sql: Option<SqlReach>,
    /// The covered servers that are services: `project-info`, `kubiq-tests` and the stores.
    pub services: Vec<ServiceReach>,
}

impl CrossReach {
    /// Serve one call that names a project, on the call's own thread.
    pub fn serve(&self, facts: &AgentFacts, named: Named) -> Result<Value, String> {
        let caller = facts
            .key
            .parse()
            .map_err(|_| "this run is not an agent of Kubiq".to_string())?;
        let (tool, arguments) = (named.tool.clone(), named.arguments.clone());
        let server = named.server;
        let (answer, answered) = flume::bounded(1);
        self.asks
            .send(AgentsAsk::Enter {
                caller,
                named,
                answer,
            })
            .map_err(|_| "this host has no other project to reach".to_string())?;
        self.voice.say(Message::Ping { nonce: 0 });
        match answered
            .recv_timeout(WAIT)
            .map_err(|_| "the host did not answer in time".to_string())??
        {
            Entry::Filed(answer) => Ok(answer),
            Entry::Go(project) => self.run(server, &tool, &arguments, &inside(facts, *project)),
        }
    }

    /// Run the tool with these facts. A test run can wait here, so this is never the run loop.
    pub fn run(
        &self,
        server: &str,
        tool: &str,
        arguments: &Value,
        facts: &AgentFacts,
    ) -> Result<Value, String> {
        if let Some(service) = self.services.iter().find(|it| it.slug == server) {
            return (service.call)(tool, arguments, facts);
        }
        #[cfg(feature = "db")]
        let _slot = match server {
            KUBIQ_SQL_READ | KUBIQ_SQL_WRITE => match &self.sql {
                Some(sql) => Some(sql.claim().ok_or("busy: wait for a SQL call to finish and retry")?),
                None => None,
            },
            _ => None,
        };
        super::tools::call(
            server,
            tool,
            arguments,
            facts,
            &self.voice,
            Some(&self.work),
            Some(&self.plan),
            None,
            Some(&self.kb),
            None,
            None,
            self.sql.as_ref(),
            None,
        )
    }
}

/// The caller, as the tools see it in another project. What is about its own project goes.
pub fn inside(facts: &AgentFacts, project: ProjectFacts) -> AgentFacts {
    let mut facts = facts.clone();
    if facts.project.id != project.id {
        facts.visits = true;
        facts.mission = None;
        facts.remote = None;
        facts.may_create_workspace = false;
        facts.cwd = project.path.clone();
    }
    facts.project = project;
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::catalogue;

    /// Every tool of the table exists, and a tool that nobody decided about is refused.
    #[test]
    fn the_table_names_real_tools_and_refuses_the_rest() {
        let none = Value::Null;
        for (server, reads, writes) in [
            (MANAGE_KUBIQ_TASKS, 4, 4),
            (KUBIQ_KB, 3, 4),
            (KUBIQ_DOC, 5, 1),
            (PROJECT_INFO, 2, 0),
            (KUBIQ_TESTS, 3, 1),
            (KUBIQ_SQL_READ, 1, 17),
            (KUBIQ_SQL_WRITE, 1, 17),
            (KUBIQ_STORE_READ, 1, 4),
            (KUBIQ_STORE_WRITE, 1, 5),
        ] {
            let tools = catalogue::server(server).unwrap().tools;
            let count = |wanted| {
                tools.iter().filter(|it| access(server, it.name, &none) == wanted).count()
            };
            assert_eq!((count(Access::Read), count(Access::Write)), (reads, writes), "{server}");
        }
        for (server, tool) in [
            (MANAGE_KUBIQ_TASKS, "delete_task"),
            (KUBIQ_KB, "delete_kb_entry"),
            (KUBIQ_DOC, "write_doc"),
            (PROJECT_INFO, "create_workspace"),
            (KUBIQ_TESTS, "tests_cancel"),
            (KUBIQ_SQL_READ, "sql_query"),
            (KUBIQ_SQL_READ, "export_table"),
            (KUBIQ_SQL_WRITE, "restore_database"),
            (KUBIQ_SQL_READ, "execute"),
            (KUBIQ_STORE_READ, "download"),
            (KUBIQ_STORE_WRITE, "upload"),
        ] {
            assert_eq!(access(server, tool, &none), Access::Refused, "{tool}");
        }
        let discover = json!({"discover": true});
        assert_eq!(access(KUBIQ_TESTS, "tests_list", &discover), Access::Write);

        // What asks the user with a dialog of its own needs no card before it.
        for tool in ["execute", "apply_changes", "edit_rows", "edit_documents"] {
            assert!(crate::mcp::sql::write_only(tool));
            assert_eq!(access(KUBIQ_SQL_WRITE, tool, &none), Access::Asks);
        }
        assert_eq!(access(KUBIQ_STORE_WRITE, "copy", &none), Access::Asks);
        let analyze = json!({"analyze": true});
        assert_eq!(access(KUBIQ_SQL_READ, "explain", &analyze), Access::Asks);
    }

    #[test]
    fn the_argument_is_offered_where_it_works_and_taken_off_a_call() {
        let mut tools = catalogue::server(MANAGE_KUBIQ_TASKS).unwrap().tool_list();
        offer(MANAGE_KUBIQ_TASKS, &mut tools);
        let takes = |name: &str| {
            let tool = tools.iter().find(|it| it["name"] == name).unwrap();
            tool["inputSchema"]["properties"]["project"].is_object()
        };
        assert!(takes("overview") && takes("create_task"));
        assert!(!takes("delete_task"));

        let named = |server, arguments: Value, reach| {
            super::named(server, &json!({"name": "get_task", "arguments": arguments}), reach)
        };
        let wide = AgentReach::Kubiq;
        let found = named(MANAGE_KUBIQ_TASKS, json!({"id": "1", "project": "api"}), wide);
        let found = found.unwrap().unwrap();
        assert_eq!((found.project.as_str(), found.arguments), ("api", json!({"id": "1"})));
        assert!(named(MANAGE_KUBIQ_TASKS, json!({"id": "1"}), wide).is_none());
        assert!(named(MANAGE_KUBIQ_TASKS, json!({"project": 3}), wide).unwrap().is_err());
        let narrow = named(MANAGE_KUBIQ_TASKS, json!({"project": "api"}), AgentReach::Project);
        assert!(narrow.unwrap().unwrap_err().contains("you work in one project"));
        assert!(named(catalogue::KUBIQ_AGENTS, json!({"project": "api"}), wide).is_none());
    }
}
