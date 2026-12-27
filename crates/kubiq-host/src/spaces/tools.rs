//! The tools of the MCP servers of Kubiq, for the power `tools` of a space.
//!
//! A call goes to the handler that an agent reaches ([`Desk`]), so the rules for agents hold: which
//! connections they see, what is read-only, what needs a confirm. The key of the space is no id of an
//! agent, so a tool that needs a conversation refuses it.
//!
//! `kubiq_spaces::tools` decides which tools a space may name. This module checks what only the
//! host can see: the project, the board, and the paths ([`Tools::guard`]).

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use kubiq_proto::bus::ClientId;
use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::work::Level;
use kubiq_spaces::dialogs::{AskUser, Confirm};
use kubiq_spaces::instances::InstanceKind;
use kubiq_spaces::powers::{CallError, not_own};
use kubiq_spaces::proto::Verb;
use kubiq_spaces::services::Caller;
use kubiq_spaces::tools::{Tool, ToolHost, known, reads};
use serde_json::Value;

use super::{Place, Shared, SpacesAsk};
use crate::mcp::AgentFacts;
use crate::mcp::catalogue::{
    self, KUBIQ_ARCHIFY, KUBIQ_BROWSER, KUBIQ_DOC, KUBIQ_HELP, KUBIQ_KB, KUBIQ_NAV, KUBIQ_NOTEBOOK,
    KUBIQ_RUNBOOK, KUBIQ_SQL_READ, KUBIQ_SQL_WRITE, KUBIQ_STORE_WRITE, KUBIQ_TESTS,
    MANAGE_KUBIQ_TASKS, PROJECT_INFO,
};
use crate::mcp::space_user::{AskSpaceUser, Held, Pickable, SpaceUser, Step};

/// The user of the space, as a handler reaches them ([`AgentFacts::space_user`]).
struct User(Arc<dyn AskUser>, ClientId);

impl AskSpaceUser for User {
    fn confirm(&self, step: Step) -> Result<(), String> {
        let verb = match step.runs {
            true => Verb::Run,
            false => Verb::Apply,
        };
        let step = Confirm {
            title: step.title,
            body: step.body,
            verb,
        };
        self.0.confirm(step).map_err(|e| e.message)
    }
    fn site(&self, origin: &str, name_it: bool) -> Result<(), String> {
        self.0.site(origin, name_it).map_err(|e| e.message)
    }
    fn browser(&self) -> Result<Held, String> {
        let held = self.0.browser().map_err(|e| e.message)?;
        Ok(Held {
            tabs: held.tabs,
            opened: held.opened,
            sites: held.sites,
        })
    }
    fn opened(&self, tab: &str) -> Result<(), String> {
        self.0.opened(tab).map_err(|e| e.message)
    }
    fn window(&self) -> ClientId {
        self.1
    }
    fn selected(&self, kind: Pickable) -> Result<Vec<String>, String> {
        let kind = match kind {
            Pickable::Database => InstanceKind::Database,
            Pickable::Store => InstanceKind::Store,
            Pickable::Tab => InstanceKind::Tab,
        };
        let all = self.0.instances(kind).map_err(|e| e.message)?;
        Ok(all.into_iter().map(|one| one.id).collect())
    }
}

pub struct Tools {
    shared: Arc<Shared>,
    window: ClientId,
}

impl Tools {
    pub fn new(shared: Arc<Shared>, window: ClientId) -> Tools {
        Tools { shared, window }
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
            return Err("the project is on another machine, out of reach of the tools.".into());
        }
        Ok(Some(place))
    }

    /// Who calls, as a handler sees it. The key has a `:` and a `/`, so it is never the id of an agent
    /// or of a pane, and the name says that it is a space.
    fn facts(
        &self,
        caller: &Caller,
        user: Arc<dyn AskUser>,
        place: Option<&Place>,
    ) -> Result<AgentFacts, String> {
        let name: String = caller.name.chars().take(64).collect();
        let mut facts = AgentFacts {
            key: format!("space:{}", caller.identity),
            name: format!("Space {name}"),
            harness: "Kubiq space".into(),
            space_user: Some(SpaceUser(Arc::new(User(user, self.window)))),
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
                        return Err(format!("not allowed in a space: `{key}` of a task."));
                    }
                }
                if let Some(task) = given("task_id") {
                    self.no_mission(place.owner, task)?;
                }
                // The user opens it with one click, and the system starts a program for some schemes.
                if server == MANAGE_KUBIQ_TASKS
                    && let Some(link) = given("link")
                    && !web_link(link)
                {
                    return Err(
                        "`link` must be an address that starts with `https://` or `http://`."
                            .into(),
                    );
                }
            }
            KUBIQ_SQL_READ | KUBIQ_SQL_WRITE if given("panel").is_some() => {
                return Err("not allowed in a space: a query panel. Leave `panel` out.".into());
            }
            _ => {}
        }
        match &place.folder {
            Some(folder) => {
                paths_stay(folder, server, args)?;
                own_files_stay(folder, server, tool, args)
            }
            None => Ok(()),
        }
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
        user: Arc<dyn AskUser>,
        project: Option<&str>,
        server: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, String> {
        let desk = self
            .shared
            .desk()
            .ok_or("the tools of Kubiq are not available.")?;
        let place = self.place(project, server)?;
        if let Some(place) = &place {
            self.guard(place, server, tool, args)?;
        }
        let mut facts = self.facts(caller, user, place.as_ref())?;
        let folder = place.and_then(|p| p.folder);
        // The agents share the places of a server, so the call has none while a dialog is open. The
        // browser takes its place for each command.
        if server != KUBIQ_BROWSER {
            let lane = desk.lane(server)?;
            let (again, name) = (desk.clone(), server.to_string());
            facts.space_user =
                (facts.space_user.take()).map(|user| user.holding(lane, move || again.lane(&name)));
        }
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
        user: Arc<dyn AskUser>,
        project: Option<&str>,
        server: &str,
        tool: &str,
        args: &Value,
    ) -> Result<Value, CallError> {
        self.answer(caller, user, project, server, tool, args)
            .map_err(|why| CallError::fail(format!("tools: {why}")))
    }
}

/// Refuse an argument that leads out of the project, or to a program with more than the card says.
fn paths_stay(folder: &Path, server: &str, args: &Value) -> Result<(), String> {
    let given = |key: &str| args.get(key).filter(|v| !v.is_null());
    // A handler can read `\` as `/`.
    let inside = |path: &str| {
        inside(folder, path)?;
        inside(folder, &path.replace('\\', "/"))
    };
    match server {
        KUBIQ_RUNBOOK | KUBIQ_NOTEBOOK | KUBIQ_STORE_WRITE => {
            if let Some(path) = given("path").and_then(Value::as_str) {
                inside(path)?;
            }
        }
        // The configuration of another repository is a text of the project, and git reads it.
        KUBIQ_ARCHIFY if given("repo_root").is_some() => {
            return Err(
                "not allowed in a space: `repo_root`. Without it, the project is the repository."
                    .into(),
            );
        }
        // The handler makes the folders of `dir` before it looks where they are.
        KUBIQ_ARCHIFY => {
            for key in ["path", "dir"] {
                if let Some(path) = given(key).and_then(Value::as_str) {
                    inside(path)?;
                }
            }
        }
        // An id goes to the test program as an argument.
        KUBIQ_TESTS => {
            for id in given("ids").map(each).unwrap_or_default() {
                let id = id.as_str().unwrap_or("-");
                let file = id.split("::").next().unwrap_or_default();
                let file = file.split(" > ").next().unwrap_or_default();
                if id.trim_start().starts_with(['-', '@']) || id.contains(char::is_control) {
                    return Err("`ids` holds something that is not the id of a test.".into());
                }
                inside(file)?;
            }
        }
        // The user opens an attachment with one click. One of a knowledge base stays in it.
        MANAGE_KUBIQ_TASKS => {
            for one in given("attachments").map(each).unwrap_or_default() {
                let targets = match one {
                    Value::Object(map) => ["target", "path"].map(|key| map.get(key)).to_vec(),
                    one => vec![Some(one)],
                };
                for target in targets.into_iter().flatten() {
                    let target = target.as_str().unwrap_or("/").trim();
                    if target.starts_with("file:") {
                        return Err("an attachment is a path in the project.".into());
                    }
                    if !target.starts_with("kb:") {
                        inside(target)?;
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Refuse a tool that would write into the files of Kubiq in the project. The knowledge base checks its
/// own paths, because each source has its own folder.
fn own_files_stay(folder: &Path, server: &str, tool: &str, args: &Value) -> Result<(), String> {
    let writes = matches!(
        server,
        KUBIQ_RUNBOOK
            | KUBIQ_NOTEBOOK
            | KUBIQ_ARCHIFY
            | KUBIQ_DOC
            | KUBIQ_SQL_READ
            | KUBIQ_SQL_WRITE
    );
    if !writes || reads(server, tool) {
        return Ok(());
    }
    for key in ["path", "dir"] {
        if let Some(path) = args.get(key).and_then(Value::as_str) {
            for path in [path.to_string(), path.replace('\\', "/")] {
                not_own(Some(folder), &folder.join(path))?;
            }
        }
    }
    Ok(())
}

/// The entries of a list, or the one value that stands for a list.
fn each(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(all) => all.iter().collect(),
        one => vec![one],
    }
}

/// An address for the browser, or the empty text that clears the field.
fn web_link(link: &Value) -> bool {
    let link = link.as_str().unwrap_or("-").trim().to_ascii_lowercase();
    link.is_empty() || link.starts_with("https://") || link.starts_with("http://")
}

/// `path` and every folder on its way are in `folder`, also when one of them is a link.
fn inside(folder: &Path, path: &str) -> Result<(), String> {
    let refused = || "the path leads out of the project.".to_string();
    // After a folder that is not there, nobody can look where `..` leads.
    if Path::new(path)
        .components()
        .any(|c| c == Component::ParentDir)
    {
        return Err(refused());
    }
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
        _ => !known(server, tool),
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

    /// Without `repo_root`, the handler uses the project of the call.
    #[cfg(unix)]
    #[test]
    fn a_diagram_reads_and_writes_in_the_project_only() {
        let (project, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::os::unix::fs::symlink(other.path(), project.path().join("out")).unwrap();
        std::fs::create_dir(project.path().join("fake.git")).unwrap();
        let check = |args: Value| paths_stay(project.path(), KUBIQ_ARCHIFY, &args);
        check(json!({"path": "a.archify", "repo_root": null})).unwrap();
        check(json!({"dir": "diagrams/new"})).unwrap();
        for root in [json!("fake.git"), json!("."), json!(["fake.git"])] {
            let why = check(json!({"path": "a.archify", "repo_root": root})).unwrap_err();
            assert!(why.contains("repo_root"), "{why}");
        }
        for args in [
            json!({"dir": "out/new"}),
            json!({"dir": "../new"}),
            json!({"dir": "/tmp/new"}),
            json!({"path": "out/a.archify"}),
        ] {
            assert!(check(args.clone()).is_err(), "{args}");
        }
    }

    #[test]
    fn no_tool_writes_into_the_files_of_kubiq() {
        let project = tempfile::tempdir().unwrap();
        let check = |server: &str, tool: &str, args: Value| {
            own_files_stay(project.path(), server, tool, &args)
        };
        for made in [false, true] {
            if made {
                std::fs::create_dir_all(project.path().join(".kubiq/local")).unwrap();
            }
            for (server, tool, args) in [
                (KUBIQ_ARCHIFY, "archify_new", json!({"dir": ".kubiq/local"})),
                (KUBIQ_ARCHIFY, "archify_new", json!({"dir": "a\\.KUBIQ"})),
                (
                    KUBIQ_ARCHIFY,
                    "archify_render",
                    json!({"path": ".kubiq/a.archify"}),
                ),
                (
                    KUBIQ_RUNBOOK,
                    "write_runbook",
                    json!({"path": ".Kubiq/a.runbook.md"}),
                ),
                (
                    KUBIQ_RUNBOOK,
                    "request_run",
                    json!({"path": ".kubiq/a.runbook.md"}),
                ),
                (
                    KUBIQ_NOTEBOOK,
                    "run_cells",
                    json!({"path": ".kubiq/a.ipynb"}),
                ),
                (KUBIQ_DOC, "write_doc", json!({"path": ".kubiq/plans/a.md"})),
                (
                    KUBIQ_SQL_READ,
                    "save_plan",
                    json!({"path": "./.kubiq/a.pgplan.md"}),
                ),
                (
                    KUBIQ_SQL_WRITE,
                    "save_plan",
                    json!({"path": ".kubiq/a.pgplan.md"}),
                ),
            ] {
                let why = check(server, tool, args.clone()).unwrap_err();
                assert!(why.contains(".kubiq"), "{tool} {args}: {why}");
            }
        }
        let read = json!({"path": ".kubiq/a.runbook.md"});
        check(KUBIQ_RUNBOOK, "read_runbook", read).unwrap();
        check(KUBIQ_ARCHIFY, "archify_new", json!({"dir": "docs/new"})).unwrap();
        check(KUBIQ_SQL_READ, "save_plan", json!({})).unwrap();
    }

    /// The test program gets each id as an argument.
    #[test]
    fn the_id_of_a_test_is_no_option_and_no_other_file() {
        let project = tempfile::tempdir().unwrap();
        let check = |ids: Value| paths_stay(project.path(), KUBIQ_TESTS, &json!({"ids": ids}));
        for good in [
            "tests/a.py::T::t[1 2]",
            "src/a.test.ts > sum > adds",
            "src/a.test.ts > goes up .. and down",
            "example.com/m/a/TestA",
            "my-crate::bin/cli::main",
        ] {
            check(json!([good])).unwrap_or_else(|why| panic!("{good}: {why}"));
        }
        for bad in [
            "--config=/tmp/evil.js",
            " -p",
            "-exec=sh",
            "@args.txt",
            "/tmp/evil.py",
            "/tmp/evil.py::test",
            "../evil/test.py::t",
            "a/../../evil.test.ts > x",
            "..\\evil.py",
            "a\nb",
        ] {
            assert!(check(json!(["tests/a.py", bad])).is_err(), "{bad}");
        }
        assert!(check(json!("--config=x")).is_err());
        assert!(check(json!([1])).is_err());
        paths_stay(project.path(), KUBIQ_TESTS, &json!({"failed": true})).unwrap();
    }

    #[test]
    fn the_link_of_a_task_is_for_the_browser() {
        for good in ["", "https://a.example/1", "HTTP://a.example"] {
            assert!(web_link(&json!(good)), "{good}");
        }
        for bad in [
            json!("file:///etc/passwd"),
            json!("vscode://x"),
            json!("/bin/sh"),
            json!(1),
        ] {
            assert!(!web_link(&bad), "{bad}");
        }
    }

    /// The user opens an attachment with one click.
    #[test]
    fn an_attachment_of_a_task_is_in_the_project() {
        let project = tempfile::tempdir().unwrap();
        let check = |all: Value| {
            paths_stay(
                project.path(),
                MANAGE_KUBIQ_TASKS,
                &json!({"attachments": all}),
            )
        };
        for good in [
            json!([]),
            json!("docs/spec.md"),
            json!(["kb:notes:a/b.md", {"target": "docs/spec.md", "label": "Spec"}]),
        ] {
            check(good.clone()).unwrap_or_else(|why| panic!("{good}: {why}"));
        }
        for bad in [
            json!("/etc/passwd"),
            json!(["docs/spec.md", "../x"]),
            json!([{"target": "/etc/passwd", "label": "Spec"}]),
            json!([{"path": "/etc/passwd"}]),
            json!([{"target": "a.md", "path": "/etc/passwd"}]),
            json!([" /etc/passwd"]),
            json!(["file:///etc/passwd"]),
            json!([{"target": 1}]),
        ] {
            assert!(check(bad.clone()).is_err(), "{bad}");
        }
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
            "not-there/../../x",
        ] {
            assert!(at(path).is_err(), "{path}");
        }
    }
}
