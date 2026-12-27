//! The tools of the MCP servers of Kubiq, for the power `tools` of a space.
//!
//! A call goes to the handler that an agent reaches ([`Desk`]), so the rules for agents hold: which
//! connections they see, what is read-only, what needs a confirm. The key of the space is no id of an
//! agent, so a tool that needs a conversation refuses it.
//!
//! `kubiq_spaces::tools` decides which tools a space may name. This module checks what only the
//! host can see: the project, the board, and the paths ([`Tools::guard`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::work::Level;
use kubiq_spaces::powers::CallError;
use kubiq_spaces::services::Caller;
use kubiq_spaces::tools::{Tool, ToolHost, known, reads};
use serde_json::Value;

use super::{Place, Shared, SpacesAsk};
use crate::mcp::AgentFacts;
use crate::mcp::catalogue::{
    self, KUBIQ_ARCHIFY, KUBIQ_DOC, KUBIQ_HELP, KUBIQ_KB, KUBIQ_NAV, KUBIQ_NOTEBOOK, KUBIQ_RUNBOOK,
    KUBIQ_SQL_READ, KUBIQ_TESTS, MANAGE_KUBIQ_TASKS, PROJECT_INFO,
};

pub struct Tools {
    shared: Arc<Shared>,
}

impl Tools {
    pub fn new(shared: Arc<Shared>) -> Tools {
        Tools { shared }
    }

    /// The place of the call. `None` without a project, for the one server that needs none.
    fn place(&self, project: Option<&str>, server: &str) -> Result<Option<Place>, String> {
        let Some(project) = project else {
            return match server {
                KUBIQ_HELP => Ok(None),
                _ => Err(format!(
                    "`{server}` needs a project, and no project is open."
                )),
            };
        };
        let id = project.parse().map_err(|_| "there is no such project.")?;
        let place = self.shared.place(id, None);
        let place = place.ok_or("there is no such project.")?;
        if place.folder.is_none() {
            return Err("the project is on another machine, and the tools do not reach it.".into());
        }
        Ok(Some(place))
    }

    /// Who calls, as a handler sees it. The key has a `:` and a `/`, so it is never the id of an agent
    /// or of a pane, and the name says that it is a space.
    fn facts(&self, caller: &Caller, place: Option<&Place>) -> Result<AgentFacts, String> {
        let name: String = caller.name.chars().take(64).collect();
        let mut facts = AgentFacts {
            key: format!("space:{}", caller.identity),
            name: format!("Space {name}"),
            harness: "Kubiq space".into(),
            ..AgentFacts::default()
        };
        if let Some(place) = place {
            let project = place.root;
            let ask = |answer| SpacesAsk::Facts { project, answer };
            facts.project = self.shared.ask(ask)?;
            facts.cwd.clone_from(&facts.project.path);
        }
        Ok(facts)
    }

    /// Refuse what the handler would do for an agent and may not do for a space.
    fn guard(&self, place: &Place, server: &str, tool: &str, args: &Value) -> Result<(), String> {
        let given = |key: &str| args.get(key).filter(|v| !v.is_null());
        match server {
            MANAGE_KUBIQ_TASKS | KUBIQ_DOC if !reads(server, tool) => {
                // A task in a mission can start an agent, and only `agents.start` asks for that.
                for key in ["parent", "level", "assigned_to"] {
                    if server == MANAGE_KUBIQ_TASKS && given(key).is_some() {
                        return Err(format!("a space may not set `{key}` of a task."));
                    }
                }
                if let Some(task) = given("task_id") {
                    self.no_mission(place.owner, task)?;
                }
            }
            KUBIQ_SQL_READ => {
                if given("panel").is_some() {
                    return Err("a space may not open a query panel. Leave `panel` out.".into());
                }
                if tool == "explain" && given("analyze").is_some_and(|v| *v != Value::Bool(false)) {
                    return Err("`analyze` runs the statement, and the user confirms that in the conversation of an agent.".into());
                }
            }
            KUBIQ_RUNBOOK | KUBIQ_NOTEBOOK => {
                if let (Some(path), Some(folder)) =
                    (given("path").and_then(Value::as_str), &place.folder)
                {
                    // A handler can read `\` as `/`.
                    for path in [path.to_string(), path.replace('\\', "/")] {
                        inside(folder, &path)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The task is no mission and is in none.
    fn no_mission(&self, project: ProjectId, task: &Value) -> Result<(), String> {
        let id = task.as_str().and_then(|t| t.parse::<TaskId>().ok());
        let mut next = Some(id.ok_or("`task_id` is not the id of a task.")?);
        let tasks = self.shared.work.work.lock().tasks(project).1;
        // A loop of parents ends too.
        for _ in 0..=tasks.len() {
            let Some(task) = next.and_then(|id| tasks.iter().find(|t| t.id == id)) else {
                return Ok(());
            };
            if task.level == Some(Level::Mission) {
                return Err("the task is of a mission, and a mission can start agents.".into());
            }
            next = task.parent;
        }
        Ok(())
    }

    fn answer(
        &self,
        caller: &Caller,
        project: Option<&str>,
        server: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let desk = self.shared.desk.get().and_then(|desk| desk.upgrade());
        let desk = desk.ok_or("the tools of Kubiq are not available.")?;
        let place = self.place(project, server)?;
        if let Some(place) = &place {
            self.guard(place, server, tool, args)?;
        }
        let facts = self.facts(caller, place.as_ref())?;
        let folder = place.and_then(|p| p.folder);
        let _lane = desk.lane(server)?;
        match desk.call(server, tool, args, &facts) {
            Ok(mut answer) => {
                if says_paths(server, tool) {
                    hide(&mut answer, &Hidden::new(folder.as_deref()));
                }
                Ok(answer)
            }
            Err(why) => Err(Hidden::new(folder.as_deref()).text(&why)),
        }
    }
}

impl ToolHost for Tools {
    fn describe(&self, server: &str, tool: &str) -> Option<Tool> {
        let spec = catalogue::server(server)?;
        // A tool of Kubiq itself that nobody looked at is not there. One of an edition counts as a write.
        let ours = catalogue::SERVERS.iter().any(|s| s.name == server);
        if ours && !known(server, tool) {
            return None;
        }
        let found = spec.tools.iter().find(|t| t.name == tool)?;
        Some(Tool {
            server: server.into(),
            name: tool.into(),
            description: found.description.into(),
            schema: serde_json::from_str(found.schema).unwrap_or(Value::Null),
        })
    }

    fn call(
        &self,
        caller: &Caller,
        project: Option<&str>,
        server: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, CallError> {
        self.answer(caller, project, server, tool, args)
            .map_err(|why| CallError::fail(format!("tools: {why}")))
    }
}

/// `path` and every folder on its way are in `folder`, also when one of them is a link.
fn inside(folder: &Path, path: &str) -> Result<(), String> {
    let refused = || "the path leads out of the project.".to_string();
    let root = folder.canonicalize().map_err(|_| refused())?;
    let target = folder.join(path);
    for part in target.ancestors() {
        match part.canonicalize() {
            Ok(real) if real.starts_with(&root) => return Ok(()),
            Ok(_) => return Err(refused()),
            // A link to nothing: a write would make the file at its end.
            Err(_) if part.symlink_metadata().is_ok() => return Err(refused()),
            Err(_) => {}
        }
    }
    Err(refused())
}

/// Does the answer name folders of this computer? The answers of the other tools are texts and rows of
/// the user. A space can write one back, so nothing in them changes.
fn says_paths(server: &str, tool: &str) -> bool {
    match server {
        PROJECT_INFO | KUBIQ_ARCHIFY | KUBIQ_NAV | KUBIQ_TESTS => true,
        KUBIQ_KB => tool == "list_kb_sources",
        // Nobody looked at the tools of an edition.
        _ => !known(server, tool) || matches!(tool, "export_table" | "download"),
    }
}

/// The folders that a space never sees, each with the name that it has for a space.
struct Hidden(Vec<(String, &'static str)>);

impl Hidden {
    fn new(project: Option<&Path>) -> Hidden {
        let home = directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf());
        let mut all = Vec::new();
        // The project first, because it is often in the home folder.
        for (folder, name) in [
            (project.map(Path::to_path_buf), "$project"),
            (home, "$home"),
        ] {
            let Some(folder) = folder else { continue };
            let real: Option<PathBuf> = folder.canonicalize().ok();
            for one in [Some(folder), real].into_iter().flatten() {
                // `/` alone would match everything.
                if one.parent().is_some() {
                    all.push((one.to_string_lossy().into_owned(), name));
                }
            }
        }
        Hidden(all)
    }

    fn text(&self, text: &str) -> String {
        let mut text = text.to_string();
        for (folder, name) in &self.0 {
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(at) = rest.find(folder.as_str()) {
                let after = &rest[at + folder.len()..];
                // `/home/ann` is not in `/home/anna`.
                let whole = !after.starts_with(|c: char| c.is_alphanumeric() || "-_.".contains(c));
                out.push_str(&rest[..at]);
                out.push_str(if whole { name } else { folder });
                rest = after;
            }
            out.push_str(rest);
            text = out;
        }
        text
    }
}

/// Write the names of [`Hidden`] into an answer. A whole path to another place goes.
fn hide(value: &mut Value, hidden: &Hidden) {
    match value {
        Value::String(text) => {
            *text = hidden.text(text);
            if Path::new(text.as_str()).is_absolute() && !text.contains('\n') {
                *text = "(outside the project)".into();
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|v| hide(v, hidden)),
        Value::Object(map) => map.values_mut().for_each(|v| hide(v, hidden)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use kubiq_spaces::manifest::NO_TOOLS;
    use kubiq_spaces::tools::{READS, REFUSED, WRITES};
    use serde_json::json;

    use super::*;

    /// A new tool of Kubiq is in no table. Read what it does, and then put it into one of them.
    #[test]
    fn somebody_decided_about_every_tool_of_the_catalogue() {
        let mut there = BTreeSet::new();
        for spec in catalogue::SERVERS {
            if NO_TOOLS.contains(&spec.name) {
                continue;
            }
            for tool in spec.tools {
                there.insert((spec.name, tool.name));
            }
        }
        let mut decided = Vec::new();
        for (server, tools) in READS.iter().chain(WRITES) {
            decided.extend(tools.iter().map(|tool| (*server, *tool)));
        }
        for (server, tools, _) in REFUSED {
            decided.extend(tools.iter().map(|tool| (*server, *tool)));
        }
        let once: BTreeSet<_> = decided.iter().copied().collect();
        assert_eq!(once.len(), decided.len(), "a tool is in two tables");
        let missing: Vec<_> = there.difference(&once).collect();
        assert!(missing.is_empty(), "in no table: {missing:?}");
        let gone: Vec<_> = once.difference(&there).collect();
        assert!(gone.is_empty(), "not in the catalogue: {gone:?}");
        for server in NO_TOOLS {
            assert!(
                catalogue::SERVERS.iter().any(|s| s.name == server),
                "{server}"
            );
        }
    }

    #[test]
    fn a_folder_of_the_user_has_another_name_in_an_answer() {
        let hidden = Hidden(vec![
            ("/home/ann/work".into(), "$project"),
            ("/home/ann".into(), "$home"),
        ]);
        assert_eq!(
            hidden.text("no /home/ann/work/a.md, /home/ann/b and /home/anna/c"),
            "no $project/a.md, $home/b and /home/anna/c"
        );
        let mut answer = json!({"path": "/home/ann/work", "all": ["/srv/other/x", "main"], "n": 1});
        hide(&mut answer, &hidden);
        assert_eq!(
            answer,
            json!({"path": "$project", "all": ["(outside the project)", "main"], "n": 1})
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_does_not_lead_out_of_the_project() {
        use std::os::unix::fs::symlink;
        let (project, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(other.path().join("a.runbook.md"), "secret").unwrap();
        std::fs::write(project.path().join("in.runbook.md"), "").unwrap();
        let link = |to: &str, name: &str| {
            symlink(other.path().join(to), project.path().join(name)).unwrap();
        };
        link("a.runbook.md", "file.runbook.md");
        link("", "folder");
        link("not-there.md", "broken.runbook.md");
        let at = |path: &str| inside(project.path(), path);
        assert!(at("in.runbook.md").is_ok());
        assert!(at("new/new.runbook.md").is_ok());
        for path in [
            "file.runbook.md",
            "folder/a.runbook.md",
            "folder/new.runbook.md",
            "broken.runbook.md",
            "/etc/passwd",
            "../x",
        ] {
            assert!(at(path).is_err(), "{path}");
        }
    }
}
