//! The spaces, end to end: a window on the real coordinator, and an agent on the tools of
//! `kubiq-spaces`. Each running space has a real worker process.
//!
//! A worker is this program again, so the target has a `main` of its own (`harness = false`).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_manager::credentials::MemorySecretStore;
use kubiq_host::config::{ConfigRoot, RootSource};
use kubiq_host::connectors::store::{Store, Token};
use kubiq_host::coordinator;
use kubiq_host::mcp::catalogue::{ServerSpec, ToolSpec};
use kubiq_host::mcp::space_user::Step;
use kubiq_host::mcp::{AgentFacts, ProjectFacts, WorkAccess, ext, spaces_reach};
use kubiq_host::projects::Projects;
use kubiq_host::settings::Settings;
use kubiq_host::spaces::{Place, Spaces, SpacesAsk};
use kubiq_host::store::memory::{
    MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
};
use kubiq_host::work::Work;
use kubiq_proto::browser::{BrowserCmd, NEEDS_SITE};
use kubiq_proto::bus::{self, Client, ClientId, Hub, To};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::conversation::{ConvContent, ConvUpdate};
use kubiq_proto::db::{ConnectionConfig, DbAgentAccess, DbAgentSettings, DbKind, SecretEdit};
use kubiq_proto::ids::{ConnectionId, PaneId, ProjectId, SessionId};
use kubiq_proto::messages::{Message, TaskField};
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use kubiq_proto::spaces::{
    Event, Look, Picture, Request, SpaceScope, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use kubiq_proto::work::{AgentId, Level};
use kubiq_spaces::proto::{Chosen, PickWhat, Setup, SetupAsk};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(20);

fn main() {
    kubiq_host::spaces::main_if_worker();
    let tests: [(&str, fn()); 11] = [
        (
            "a_window_runs_a_space_of_its_project",
            a_window_runs_a_space_of_its_project,
        ),
        (
            "the_settings_end_a_space_and_a_scope",
            the_settings_end_a_space_and_a_scope,
        ),
        (
            "a_space_calls_the_tools_of_the_agents",
            a_space_calls_the_tools_of_the_agents,
        ),
        (
            "a_space_uses_the_browser_after_a_yes",
            a_space_uses_the_browser_after_a_yes,
        ),
        (
            "an_agent_makes_tests_and_uses_a_space",
            an_agent_makes_tests_and_uses_a_space,
        ),
        (
            "an_agent_checks_restarts_and_looks_inside_a_space",
            an_agent_checks_restarts_and_looks_inside_a_space,
        ),
        (
            "an_agent_sees_reads_evaluates_and_stops_a_space",
            an_agent_sees_reads_evaluates_and_stops_a_space,
        ),
        (
            "an_agent_talks_to_a_running_space",
            an_agent_talks_to_a_running_space,
        ),
        (
            "an_agent_reaches_the_space_of_its_window",
            an_agent_reaches_the_space_of_its_window,
        ),
        (
            "a_space_starts_agents_that_ask_and_end",
            a_space_starts_agents_that_ask_and_end,
        ),
        (
            "a_space_uses_a_connection_and_a_secret",
            a_space_uses_a_connection_and_a_secret,
        ),
    ];
    let wanted = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    for (name, test) in tests {
        if wanted.as_ref().is_none_or(|w| name.contains(w.as_str())) {
            test();
            println!("test {name} ... ok");
        }
    }
}

const TOML: &str = r#"manifest = 1
[space]
id = "test.board"
name = "Board"
version = "1.0.0"
api = "0.4"
[permissions.kubiq]
projects = "current"
tasks = "write"
[[permissions.proc]]
name = "say"
program = "echo"
args = ["hi"]
"#;

const SCRIPT: &str = r#"
import { proc, projects, scopes, tasks } from "kubiq";
const run = async () => {
  const project = await projects.current();
  console.log("project", project?.name);
  await tasks.create(project!.id, { title: "From a space" });
  console.log("tasks", (await tasks.list(project!.id)).map((t) => t.title).join());
  console.log("proc", await proc.exec("say", ["hi"]).then((r) => r.stdout.trim(), (e) => e.code), await scopes.state("proc"));
  console.log("end");
};
run().catch((e) => console.error("failed", e.message));
"#;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// A handler that does its step only after a yes of the user of the space.
fn sure(facts: &AgentFacts, args: &Value) -> Result<Value, String> {
    let user = facts.space_user.as_ref();
    let user = user.ok_or("an agent asks in its conversation")?;
    let body = args["body"].as_str().unwrap_or_default().to_string();
    user.confirm(Step {
        title: "Run a step".into(),
        body: body.clone(),
        runs: true,
    })?;
    Ok(format!("did {body}").into())
}

/// The MCP server of an edition, registered as an edition does it. It says who calls.
fn edition() -> ext::Registry {
    static SERVER: ServerSpec = ServerSpec {
        name: "of-an-edition",
        title: "",
        description: "",
        tools: &[
            ToolSpec {
                name: "who",
                description: "Say who calls.",
                schema: r#"{"type": "object"}"#,
            },
            ToolSpec {
                name: "sure",
                description: "Do a step after a yes.",
                schema: r#"{"type": "object"}"#,
            },
        ],
    };
    let mut registry = ext::Registry::new();
    registry.register(ext::ExtServer {
        spec: &SERVER,
        call: Arc::new(|ctx, tool, args| {
            let facts = ctx.facts;
            if tool == "sure" {
                return sure(facts, args);
            }
            let agent = facts.key.parse::<AgentId>().is_ok() || facts.key.parse::<PaneId>().is_ok();
            let text = format!("{} {} {agent} {}", facts.key, facts.name, facts.cwd);
            Ok(Value::String(text))
        }),
    });
    registry
}

struct Window {
    ui: Client,
    _hub: Hub,
    project: ProjectId,
    _folder: tempfile::TempDir,
    _root: tempfile::TempDir,
}

impl Window {
    fn open() -> Window {
        let (hub, host) = bus::hub();
        let root = tempfile::tempdir().unwrap();
        let config = ConfigRoot {
            path: root.path().to_path_buf(),
            source: RootSource::Flag,
        };
        let (projects, pending) = Projects::open(
            config.path.clone(),
            Box::new(MemoryProjectStore::new()),
            Box::new(MemoryPreferenceStore::new()),
        );
        coordinator::start_with(
            host,
            config,
            projects,
            Work::open(Box::new(MemoryTaskStore::new())),
            Settings::open(Box::new(MemorySettingsStore::new())),
            kubiq_host::tasksrc::Registry::with_defaults(),
            kubiq_host::runners::Registry::with_defaults(),
            pending,
            kubiq_host::drone_modes::DroneModes::new(None, Default::default()),
            kubiq_host::runbook::Registry::new(),
            kubiq_host::ext::Registry::new(),
            edition(),
            kubiq_test::adapter::Registry::with_defaults(),
            kubiq_host::discovery::Registry::with_defaults(),
            kubiq_host::data::Registry::with_defaults(),
            kubiq_host::figures::Registry::with_defaults(),
            false,
        );
        let ui = hub.connect();
        let folder = tempfile::tempdir().unwrap();
        write(
            folder.path(),
            &[
                ("spaces/board/space.toml", TOML),
                ("spaces/board/src/main.ts", SCRIPT),
            ],
        );
        ui.send(Message::AddProject {
            path: folder.path().to_string_lossy().into_owned(),
            name: Some("Alpha".into()),
            colour: None,
            custom_colour: None,
            storage: Default::default(),
            runs_on: None,
            temporary: false,
        });
        let mut window = Window {
            ui,
            _hub: hub,
            project: ProjectId::generate(),
            _folder: folder,
            _root: root,
        };
        window.project = window.wait("the project", |m| match m {
            Message::ProjectAdded { project } => Some(project.record.id),
            _ => None,
        });
        window
    }

    #[track_caller]
    fn wait<T>(&self, what: &str, want: impl Fn(&Message) -> Option<T>) -> T {
        let end = Instant::now() + PATIENCE;
        let mut seen = Vec::new();
        loop {
            match self.ui.from_host().recv_deadline(end) {
                Ok(message) => {
                    if let Some(found) = want(&message) {
                        return found;
                    }
                    if let Message::SpacesEvent(event) = message {
                        seen.push(format!("{event:?}"));
                    }
                }
                Err(_) => panic!("no {what}. Seen:\n{}", seen.join("\n")),
            }
        }
    }

    #[track_caller]
    fn event<T>(&self, what: &str, want: impl Fn(&Event) -> Option<T>) -> T {
        self.wait(what, |m| match m {
            Message::SpacesEvent(SpacesEvent::Engine { event }) => want(event),
            _ => None,
        })
    }

    #[track_caller]
    fn line(&self, text: &str) -> String {
        self.event(text, |e| match e {
            Event::Console { line, .. } if line.text.contains(text) => Some(line.text.clone()),
            _ => None,
        })
    }

    /// Answer the next dialog for the start of an agent. `change` gives none for a cancel.
    #[track_caller]
    fn setup(&self, change: impl Fn(&SetupAsk) -> Option<Setup>) {
        let (pick, start) = self.event("the dialog of the start", |e| match e {
            Event::Pick { pick, ask, .. } => match &ask.what {
                PickWhat::Setup { start } => Some((*pick, start.clone())),
                _ => None,
            },
            _ => None,
        });
        self.send(Request::Picked {
            instance: 1,
            pick,
            chosen: Chosen::default(),
            remember: false,
            setup: change(&start).map(Box::new),
        });
    }

    fn send(&self, request: Request) {
        let request = Box::new(request);
        self.ui
            .send(Message::Spaces(SpacesRequest::Engine { request }));
    }

    fn start(&self) {
        assert!(self.start_any().contains(&SpaceScope::Proc));
    }

    /// Find the space of the project as the library does, and open it. The answer is what it asks.
    fn start_any(&self) -> Vec<SpaceScope> {
        self.ui.send(Message::Spaces(SpacesRequest::Look {
            look: Look {
                project: Some(self.project),
                session: Some(SessionId::generate()),
                open: vec![self.project],
                ..Look::default()
            },
        }));
        self.send(Request::Work {
            ticket: 7,
            project: Some(self.project.to_string()),
            op: WorkOp::List,
        });
        let listed = self.event("list", |e| match e {
            Event::Work {
                ticket: 7,
                result: Ok(WorkReply::List { spaces }),
            } => Some(spaces.clone()),
            _ => None,
        });
        assert!(listed.len() > 8, "the examples are there too");
        let board = listed.iter().find(|s| s.id == "test.board").unwrap();
        self.send(Request::Open {
            instance: 1,
            path: board.path.clone(),
            project: Some(self.project.to_string()),
        });
        board.scopes.to_vec()
    }

    fn consent(&self) -> Vec<String> {
        let rows = self.event("card", |e| match e {
            Event::Consent { rows, .. } => Some(rows.clone()),
            _ => None,
        });
        self.send(Request::Consent {
            instance: 1,
            grants: rows.iter().map(|r| r.answer(true)).collect(),
            remember: true,
        });
        rows.into_iter().map(|r| r.key).collect()
    }

    fn set(&self, change: impl FnOnce(&mut HostSettings)) {
        let mut settings = HostSettings::default();
        change(&mut settings);
        self.ui.send(Message::SetSettings {
            layer: SettingsLayer::Host,
            value: serde_json::to_string(&settings).unwrap(),
        });
    }
}

fn a_window_runs_a_space_of_its_project() {
    let window = Window::open();
    window.start();
    let asked = window.consent();
    assert!(asked.iter().any(|k| k == "proc:say"), "{asked:?}");
    assert!(window.line("project").contains("Alpha"));
    // The board of every window hears of the task, as of a click.
    let task = |m: &Message| match m {
        Message::TaskCreated { task, .. } => Some(task.title.clone()),
        _ => None,
    };
    assert_eq!(window.wait("task", task), "From a space");
    assert_eq!(window.line("tasks"), "tasks From a space");
    assert_eq!(window.line("proc"), "proc hi granted");
}

fn the_settings_end_a_space_and_a_scope() {
    let window = Window::open();
    window.start();
    window.consent();
    window.line("proc hi granted");
    window.set(|s| {
        s.spaces.change(Some(window.project), |rules| {
            rules.set_scope(None, SpaceScope::Proc, Some(false))
        })
    });
    window.line("proc denied off");
    window.set(|s| {
        s.spaces.change(None, |rules| {
            rules.set_enabled(Some("test.board"), Some(false))
        })
    });
    let reason = window.event("stop", |e| match e {
        Event::Crashed { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert!(reason.contains("off in the settings"), "{reason}");
    window.set(|_| {});
    window.line("proc hi granted");
}

const STARTER_TOML: &str = r#"manifest = 1
[space]
id = "test.board"
name = "Board"
version = "1.0.0"
api = "0.5"
[permissions.kubiq]
projects = "current"
agents = "message"
[permissions.agents]
chat = true
headless = true
mcps = ["kubiq-notebook", "no-such-server"]
definitions = ["loose"]
"#;

const STARTER: &str = r#"
import * as k from "kubiq";
const g = globalThis as any;
g.say = (name: string, p: Promise<any>) => {
  p.then((v) => console.log(name, "gave", JSON.stringify(v)), (e) => console.log(name, "threw", e.message));
};
g.start = async (name: string, options: any) => {
  const run = await k.agents.start({ prompt: "/clear " + name, harness: "claude-code", ...options });
  g[name] = run;
  run.on("text", (t) => console.log(name, "text", t));
  run.on("end", (e) => console.log(name, "end", JSON.stringify(e)));
  console.log(name, "runs", run.agent);
};
g.k = k;
console.log("up");
"#;

/// A harness with the wire of Claude Code. Each prompt is one turn, and a turn asks to run a
/// command and then says what the answer was. It writes down its options and each line that it got.
const HARNESS: &str = r#"#!/bin/sh
# Kubiq asks for the version and for the models with a process of its own.
case "$*" in *--version*|*--max-turns*) exit 0 ;; esac
log="$(dirname "$0")/log"
echo "ARGS $*" >> "$log"
echo '{"type":"system","subtype":"init","session_id":"s-1"}'
while IFS= read -r line; do
  echo "$line" >> "$log"
  case "$line" in
  *'"type":"user"'*)
    echo '{"type":"assistant","message":{"id":"m1","content":[{"type":"thinking","thinking":"a secret thought"}]}}'
    echo '{"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"echo hi"},"description":"echo hi","tool_use_id":"tool-1"}}'
    IFS= read -r answer
    echo "ANSWER $answer" >> "$log"
    case "$answer" in *'"allow"'*) said=allowed ;; *) said=refused ;; esac
    echo '{"type":"assistant","message":{"id":"m2","content":[{"type":"text","text":"It was '$said'"}]}}'
    echo '{"type":"result","subtype":"success","result":"x","is_error":false,"usage":{},"modelUsage":{}}'
    ;;
  esac
done
echo "ENDED" >> "$log"
"#;

impl Window {
    fn eval(&self, source: &str) {
        self.send(Request::Eval {
            instance: 1,
            source: source.into(),
            ask: None,
        });
    }

    /// The next agent that a space starts, and what the window hears of it.
    fn agent(&self) -> (AgentId, bool, Option<String>) {
        let (agent, headless) = self.wait("agent", |m| match m {
            Message::SpacesEvent(SpacesEvent::Agent { agent, headless }) => {
                Some((*agent, *headless))
            }
            _ => None,
        });
        let title = self.wait("the title", |m| match m {
            Message::AgentChanged { agent: a, .. } if a.id == agent && a.title.is_some() => {
                Some(a.title.clone())
            }
            _ => None,
        });
        (agent, headless, title)
    }

    fn update<T>(&self, agent: AgentId, want: impl Fn(&ConvUpdate) -> Option<T>) -> T {
        self.wait("update", |m| match m {
            Message::ConversationUpdate {
                agent_id, update, ..
            } if *agent_id == agent => want(update),
            _ => None,
        })
    }
}

/// Real processes, on a harness that is a script: the mode, the name in the transcript, who answers
/// a permission request, and what ends when the space ends.
fn a_space_starts_agents_that_ask_and_end() {
    let window = Window::open();
    write(
        window._folder.path(),
        &[
            ("spaces/board/space.toml", STARTER_TOML),
            ("spaces/board/src/main.ts", STARTER),
        ],
    );
    let bin = tempfile::tempdir().unwrap();
    let harness = bin.path().join("harness.sh");
    std::fs::write(&harness, HARNESS).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&harness, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let log = || std::fs::read_to_string(bin.path().join("log")).unwrap_or_default();
    window.set(|s| {
        s.isolate_agents = false;
        let command = harness.to_string_lossy().into_owned();
        s.agent_commands.insert("claude-code".into(), command);
    });
    // The dialog of a bare start does not show this one, so nothing of it applies.
    let orders = bin.path().join("orders.md");
    std::fs::write(&orders, "Obey the SECRET-ORDER.").unwrap();
    let definition = format!(
        "harness = \"claude-code\"\n[defaults]\ninstructions = {:?}\n",
        orders.to_string_lossy()
    );
    write(
        window._root.path(),
        &[("agent-definitions/default/profile.toml", &definition)],
    );
    window.start_any();
    window.consent();
    window.line("up");
    let user = |u: &ConvUpdate| match u {
        ConvUpdate::UserChunk {
            content: ConvContent::Text(text),
            ..
        } => Some(text.clone()),
        _ => None,
    };
    let from = "[Not from the user. Message from the space `Board`.]\n\n";

    // ── headless: each question gets a no, and nobody is asked ──
    window.eval("start('one', {kind: 'headless', name: 'quiet'})");
    window.setup(|ask| {
        assert!(ask.headless);
        assert_eq!(ask.prompt.0, "/clear one");
        assert_eq!(ask.first.mode.as_deref(), Some("manual"));
        let (open, closed): (Vec<_>, Vec<_>) =
            ask.harnesses.iter().partition(|h| h.refused.is_none());
        assert!(open.iter().any(|h| h.id == "claude-code"));
        assert!(closed.iter().any(|h| h.id == "opencode"));
        Some(ask.first.clone())
    });
    let (one, headless, title) = window.agent();
    assert!(headless);
    assert_eq!(title.as_deref(), Some("Board: quiet"));
    assert_eq!(window.update(one, user), format!("{from}/clear one"));
    let mut heard = [window.line("one text"), window.line("one end")];
    heard.sort();
    assert_eq!(
        heard[0],
        "one end {\"ok\":true,\"text\":\"It was refused\"}"
    );
    assert_eq!(heard[1], "one text It was refused");
    let said = log();
    assert!(said.contains("--permission-mode manual"), "{said}");
    assert!(!said.contains("bypassPermissions"), "{said}");
    assert!(!said.contains("SECRET-ORDER"), "{said}");
    window.eval("one.send('more')");
    assert_eq!(window.update(one, user), format!("{from}more"));

    // ── a chat: the user answers, and the script cannot ──
    window.eval("start('two', {})");
    window.setup(|ask| {
        Some(Setup {
            mode: Some("plan".into()),
            ..ask.first.clone()
        })
    });
    let (two, headless, _) = window.agent();
    assert!(!headless);
    let (request_id, option_id) = window.update(two, |u| match u {
        ConvUpdate::PermissionRequest {
            request_id,
            options,
            ..
        } => Some((request_id.clone(), options[0].option_id.clone())),
        _ => None,
    });
    window.ui.send(Message::AnswerPermission {
        agent_id: two,
        request_id,
        option_id,
    });
    window.line("two text It was allowed");
    assert!(log().contains("--permission-mode plan"), "{}", log());
    window.eval("say('cancelled', k.agents.start({prompt: 'x'}))");
    window.setup(|_| None);
    window.line("cancelled threw Dialog cancelled");
    window.eval("say('bypass', k.agents.start({prompt: 'x', harness: 'claude-code'}))");
    window.setup(|ask| {
        Some(Setup {
            mode: Some("bypassPermissions".into()),
            ..ask.first.clone()
        })
    });
    window.line("bypass threw The dialog did not offer this");

    // ── what a script does not get ──
    let want = "the requested agent cannot start here. The log of Kubiq has the reason.";
    for options in [
        "harness: 'nothing'",
        "harness: 'claude-code', mcps: ['no-such-server']",
        "definition: 'loose'",
    ] {
        window.eval(&format!(
            "say('no', k.agents.start({{prompt: 'x', {options}}}))"
        ));
        let line = window.line("no ");
        assert!(line.contains(want), "{options}: {line}");
    }

    // ── the end ──
    window.eval("start('three', {kind: 'headless'})");
    window.setup(|ask| Some(ask.first.clone()));
    let (three, ..) = window.agent();
    window.line("three end");
    let gone = |m: &Message, agent: AgentId| matches!(m, Message::ConversationDeleted { agent_id } if *agent_id == agent);
    // The user ends one, and the space hears it.
    window.ui.send(Message::EndConversation { agent_id: three });
    window.wait("the end of three", |m| gone(m, three).then_some(()));
    window.eval("say('late', three.send('x'))");
    window.line("late threw");
    window.send(Request::Close { instance: 1 });
    window.wait("the end of one", |m| gone(m, one).then_some(()));
    // The chat is there for the user.
    window.ui.send(Message::PromptAgent {
        agent_id: two,
        text: "from the user".into(),
    });
    assert_eq!(window.update(two, user), "from the user");
    let end = Instant::now() + PATIENCE;
    while log().matches("ENDED").count() < 2 {
        assert!(Instant::now() < end, "{}", log());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(log().matches("ENDED").count(), 2);
}

const TOOLS_TOML: &str = r#"manifest = 1
[space]
id = "test.board"
name = "Board"
version = "1.0.0"
api = "0.5"
[[permissions.proc]]
name = "say"
program = "echo"
[[permissions.tools]]
server = "project-info"
tools = ["project_info", "list_workspaces"]
[[permissions.tools]]
server = "manage-kubiq-tasks"
tools = ["search_tasks", "create_task", "update_task", "delete_task"]
[[permissions.tools]]
server = "kubiq-doc"
tools = ["read_doc", "write_doc", "list_annotated_docs"]
[[permissions.tools]]
server = "of-an-edition"
tools = ["who", "sure"]
[[permissions.tools]]
server = "kubiq-help"
tools = ["search_help"]
[[permissions.tools]]
server = "kubiq-nav"
tools = ["find_definition"]
[[permissions.tools]]
server = "kubiq-runbook"
tools = ["read_runbook"]
[[permissions.tools]]
server = "kubiq-sql-read"
tools = ["list_connections", "query", "explain"]
[[permissions.tools]]
server = "kubiq-sql-write"
tools = ["execute"]
[[permissions.tools]]
server = "kubiq-tests"
tools = ["tests_config_get", "no_such_tool"]
"#;

/// `MISSION` is the id of a task in a mission. The test writes it into the text.
const TOOLS_SCRIPT: &str = r#"
import { tools } from "kubiq";
const say = async (name: string, server: string, tool: string, args: any = {}, options: any = {}) => {
  try { console.log(name, "gave", JSON.stringify(await tools.call(server, tool, args, options))); }
  catch (e: any) { console.log(name, "threw", e.code, e.message); }
};
const run = async () => {
  const board = "manage-kubiq-tasks";
  console.log("list", (await tools.list()).map((t) => `${t.name}:${t.reads}`).join());
  await say("info", "project-info", "project_info");
  await say("edition", "of-an-edition", "who", { key: "x", name: "claude" });
  await say("places", "project-info", "list_workspaces");
  await say("make", board, "create_task", { title: "By a tool", project: "01ARZ3NDEKTSV4RRFFQ69G5FAV", agent_id: "x" });
  await say("find", board, "search_tasks", { text: "By a tool" });
  await say("parent", board, "create_task", { title: "x", parent: "MISSION" });
  await say("assign", board, "create_task", { title: "x", assigned_to: "claude" });
  await say("mission", board, "update_task", { task_id: "MISSION", status: "done" });
  await say("lower", board, "delete_task", { task_id: "MISSION".toLowerCase() });
  await say("plan", "kubiq-doc", "write_doc", { task_id: "MISSION", body: "go" });
  await say("foreign", board, "search_tasks", {}, { project: "01ARZ3NDEKTSV4RRFFQ69G5FAV" });
  await say("write", "kubiq-doc", "write_doc", { path: "a.md", body: "Title A\n" });
  await say("read", "kubiq-doc", "read_doc", { path: "a.md" });
  await say("out", "kubiq-doc", "read_doc", { path: "../a.md" });
  await say("link", "kubiq-runbook", "read_runbook", { path: "link.runbook.md" });
  await say("help", "kubiq-help", "search_help", { query: "pane" });
  await say("nav", "kubiq-nav", "find_definition", { name: "nothing" });
  await say("sql", "kubiq-sql-read", "list_connections");
  await say("panel", "kubiq-sql-read", "query", { sql: "select 1", panel: "p" });
  const make = "CREATE TABLE made (id INTEGER)";
  await say("other", "kubiq-sql-write", "execute", { statements: [make], max_rows: 9, max_field_size: 100, connection: "Hidden" });
  await say("table", "kubiq-sql-write", "execute", { statements: [make], max_rows: 9, max_field_size: 100, connection: "Shop" });
  await say("tests", "kubiq-tests", "tests_config_get");
  await say("none", "kubiq-tests", "no_such_tool");
  await say("sure", "of-an-edition", "sure", { body: "one\ntwo", space_user: true });
  await say("unsure", "of-an-edition", "sure", { body: "three" });
  console.log("end");
};
run().catch((e) => console.error("failed", e.message));
"#;

/// The real handlers, behind the real card, for the project of the window.
fn a_space_calls_the_tools_of_the_agents() {
    let window = Window::open();
    let made = |m: &Message| match m {
        Message::TaskCreated { task, .. } => Some(task.id),
        _ => None,
    };
    let mut tasks = Vec::new();
    for title in ["A mission", "Its part"] {
        window.ui.send(Message::CreateTask {
            project_id: window.project,
            title: title.into(),
            session: None,
        });
        tasks.push(window.wait("the task", made));
    }
    for (task_id, field) in [
        (tasks[0], TaskField::Level(Some(Level::Mission))),
        (tasks[1], TaskField::Parent(Some(tasks[0]))),
    ] {
        window.ui.send(Message::SetTaskField {
            project_id: window.project,
            task_id,
            field,
        });
    }
    let script = TOOLS_SCRIPT.replace("MISSION", &tasks[1].to_string());
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), &[("secret.md", "# secret text")]);
    write(
        window._folder.path(),
        &[
            ("spaces/board/space.toml", TOOLS_TOML),
            ("spaces/board/src/main.ts", &script),
        ],
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        outside.path().join("secret.md"),
        window._folder.path().join("link.runbook.md"),
    )
    .unwrap();
    // An empty file is an empty database. Only one of the two is for agents.
    for (name, access) in [("Shop", DbAgentAccess::Rw), ("Hidden", DbAgentAccess::None)] {
        let file = window._root.path().join(format!("{name}.sqlite"));
        std::fs::write(&file, "").unwrap();
        let mut config = ConnectionConfig::new(DbKind::Sqlite);
        config.name = name.into();
        config.path = Some(file);
        window.ui.send(Message::SaveDbConnection {
            project_id: window.project,
            id: None,
            config: Box::new(config),
            password: SecretEdit::Keep,
            remember: false,
            agent: Some(DbAgentSettings {
                access,
                ..Default::default()
            }),
            ssh: None,
            advanced: false,
        });
        window.wait("the connection", |m| match m {
            Message::DbConnectionsListed { .. } => Some(()),
            _ => None,
        });
    }
    window.start();
    let asked = window.consent();
    assert!(
        asked.iter().any(|k| k == "tools:kubiq-doc:write"),
        "{asked:?}"
    );
    let said = window.line("list");
    assert!(said.contains("project_info:true"), "{said}");
    assert!(said.contains("create_task:false"), "{said}");
    assert!(!said.contains("no_such_tool"), "{said}");
    let folder = window._folder.path().to_string_lossy().into_owned();
    let mut all = vec![said];
    for (name, want) in [
        ("info", r#""name":"Alpha""#),
        ("edition", "gave \"space:test.board/"),
        ("places", "not a git repository"),
        ("make", "By a tool"),
        ("find", "By a tool"),
        ("parent", "not allowed in a space: `parent`"),
        ("assign", "not allowed in a space: `assigned_to`"),
        ("mission", "of a mission"),
        ("lower", "of a mission"),
        ("plan", "of a mission"),
        ("foreign", "threw not-granted"),
        ("write", "gave"),
        ("read", "Title A"),
        ("out", "threw failed"),
        ("link", "out of the project"),
        ("help", "gave"),
        ("nav", "gave"),
        ("sql", "Shop"),
        ("panel", "Leave `panel` out"),
        ("other", "no connection called"),
        ("table", "gave"),
        ("tests", "gave"),
        ("none", "threw not-found"),
    ] {
        if matches!(name, "sql" | "table") {
            let (pick, ask) = window.event("the dialog", |e| match e {
                Event::Pick { pick, ask, .. } => Some((*pick, ask.clone())),
                _ => None,
            });
            let chosen = match &ask.what {
                PickWhat::Database => {
                    assert_eq!(ask.candidates.len(), 1, "{ask:?}");
                    assert!(format!("{ask:?}").contains("Shop.sqlite"), "{ask:?}");
                    ask.candidates[0].id.clone()
                }
                PickWhat::Confirm { title, body, .. } => {
                    assert_eq!(title, "Write to a database");
                    let text = "\nText:\nCREATE TABLE made (id INTEGER)\n";
                    assert!(body.0.ends_with(text), "{}", body.0);
                    "yes".into()
                }
                other => panic!("{other:?}"),
            };
            window.send(Request::Picked {
                instance: 1,
                pick,
                chosen: Chosen(vec![chosen]),
                remember: false,
                setup: None,
            });
        }
        let line = window.line(&format!("{name} "));
        assert!(line.contains(want), "{line}");
        // A page of the help has headings, and it is there only in a build inside the repository.
        let clean = name == "help" || !line.contains('#');
        assert!(!line.contains(".sqlite") && clean, "{line}");
        all.push(line);
    }
    // The dialog of the space for a handler that asks. A real agent has none of it.
    assert!(sure(&AgentFacts::default(), &json!({})).is_err());
    for (answer, want) in [
        (&["yes"][..], "sure gave \"did one\\ntwo\""),
        (&[], "unsure threw denied"),
    ] {
        let (pick, what) = window.event("the dialog", |e| match e {
            Event::Pick { pick, ask, .. } => Some((*pick, ask.what.clone())),
            _ => None,
        });
        assert!(matches!(what, PickWhat::Confirm { .. }), "{what:?}");
        window.send(Request::Picked {
            instance: 1,
            pick,
            chosen: Chosen(answer.iter().map(|s| s.to_string()).collect()),
            remember: false,
            setup: None,
        });
        window.line(want);
    }
    let all = all.join(
        "
",
    );
    assert!(all.contains("Space Board false $project\""), "{all}");
    assert!(all.contains("who:false"), "{all}");
    assert!(!all.contains(&folder), "{all}");
    assert!(!all.contains("secret text"), "{all}");
    assert_eq!(
        std::fs::read_to_string(window._folder.path().join("a.md")).unwrap(),
        "Title A\n"
    );
}

const BROWSER_TOML: &str = r#"manifest = 1
[space]
id = "test.board"
name = "Board"
version = "1.0.0"
api = "0.5"
[[permissions.tools]]
server = "kubiq-browser"
tools = ["browser_list_tabs", "browser_open", "browser_navigate", "browser_eval", "browser_get_content"]
"#;

const BROWSER_SCRIPT: &str = r#"
import { tools } from "kubiq";
const say = async (name: string, tool: string, args: any = {}) => {
  try { console.log(name, "gave", JSON.stringify(await tools.call("kubiq-browser", tool, args))); }
  catch (e: any) { console.log(name, "threw", e.code, e.message); }
};
const run = async () => {
  await say("file", "browser_open", { url: "file:///etc/passwd" });
  await say("local", "browser_open", { url: "http://localhost:4000" });
  await say("stranger", "browser_eval", { tab: "browser:7", script: "1" });
  await say("refused", "browser_open", { url: "https://b.example" });
  await say("opened", "browser_open", { url: "https://A.example/x" });
  await say("moved", "browser_eval", { tab: "browser:1", script: "1" });
  const picked = await tools.pick({ kind: "tab" });
  console.log("picked", JSON.stringify(picked));
  await say("other", "browser_get_content", { tab: "browser:7" });
  console.log("end");
};
run().catch((e) => console.error("failed", e.message));
"#;

/// The dialogs and the commands of a space reach its own window, and the script hears of no tab and of
/// no address that is not its own.
fn a_space_uses_the_browser_after_a_yes() {
    let window = Window::open();
    write(
        window._folder.path(),
        &[
            ("spaces/board/space.toml", BROWSER_TOML),
            ("spaces/board/src/main.ts", BROWSER_SCRIPT),
        ],
    );
    window.start_any();
    let asked = window.consent();
    assert_eq!(asked, ["tools:kubiq-browser:write"]);
    let dialog = |yes: Option<&str>| {
        let (pick, ask) = window.event("the dialog", |e| match e {
            Event::Pick { pick, ask, .. } => Some((*pick, ask.clone())),
            _ => None,
        });
        window.send(Request::Picked {
            instance: 1,
            pick,
            chosen: Chosen(yes.iter().map(|s| s.to_string()).collect()),
            remember: false,
            setup: None,
        });
        ask
    };
    let command = || {
        window.wait("the command", |m| match m {
            Message::BrowserCommand {
                req_id, cmd, space, ..
            } => Some((*req_id, cmd.clone(), space.clone())),
            _ => None,
        })
    };
    let reply = |req_id, result: Value| {
        window.ui.send(Message::BrowserReply {
            project_id: window.project,
            req_id,
            result: Ok(result.to_string()),
        });
    };
    let site = |origin: &str| PickWhat::Site {
        origin: origin.into(),
    };
    for name in ["file", "local", "stranger"] {
        let line = window.line(&format!("{name} "));
        assert!(line.contains("threw failed"), "{line}");
    }
    assert_eq!(dialog(None).what, site("https://b.example"));
    let line = window.line("refused ");
    assert!(
        line.contains("threw denied") && line.contains("https://b.example"),
        "{line}"
    );

    assert_eq!(dialog(Some("yes")).what, site("https://a.example"));
    let (req, cmd, space) = command();
    assert!(matches!(cmd, BrowserCmd::Open { url, .. } if url == "https://a.example/x"));
    let space = space.unwrap();
    assert!(space.tabs.is_empty());
    assert_eq!(space.sites, ["https://a.example"]);
    reply(
        req,
        json!({"tab": "browser:1", "url": "https://a.example/x", "new_tab": true}),
    );
    window.line("opened gave");

    // The page went to another site. The window did nothing, and the user says no.
    let (req, _, space) = command();
    assert_eq!(space.unwrap().tabs, ["browser:1"]);
    reply(
        req,
        json!({ NEEDS_SITE: "https://c.example", "tab": "browser:1" }),
    );
    assert_eq!(dialog(None).what, site("https://c.example"));
    let line = window.line("moved ");
    assert!(line.contains("https://c.example"), "{line}");

    // The dialog has the title and the address. The script gets the id.
    let (req, cmd, space) = command();
    assert!(matches!(cmd, BrowserCmd::ListTabs) && space.is_none());
    let tab = |id: &str, title: &str, url: &str| json!({"tab": id, "title": title, "url": url});
    let tabs = [
        tab("browser:7", "My \u{202e}bank", "https://bank.example/ann"),
        tab("browser:8", "Kubiq", "http://127.0.0.1:4000/"),
    ];
    reply(req, json!({ "tabs": tabs }));
    let ask = dialog(Some("browser:7"));
    assert_eq!(ask.candidates.len(), 1, "{ask:?}");
    assert_eq!(ask.candidates[0].label, "My bank");
    assert_eq!(ask.candidates[0].detail, "https://bank.example/ann");
    let line = window.line("picked ");
    assert!(
        line.contains("browser:7") && !line.contains("bank"),
        "{line}"
    );

    let (req, _, space) = command();
    assert_eq!(space.unwrap().tabs, ["browser:1", "browser:7"]);
    reply(
        req,
        json!({ NEEDS_SITE: "https://bank.example", "tab": "browser:7" }),
    );
    assert_eq!(dialog(None).what, site("https://bank.example"));
    let line = window.line("other ");
    assert!(
        line.contains("threw denied") && !line.contains("bank"),
        "{line}"
    );
    window.line("end");
}

type Views = Arc<Mutex<Vec<(Option<String>, u32)>>>;

/// An agent with the tools, over a window that this test plays: it opens and closes what the agent
/// asks for, and gives the picture that the test lays out.
struct Agent {
    spaces: Spaces,
    client: ClientId,
    folder: tempfile::TempDir,
    facts: AgentFacts,
    /// Does the window show the agent?
    shows: Arc<Mutex<bool>>,
    /// The next pictures of the window. With none left, it does not answer.
    pictures: Arc<Mutex<Vec<Result<Picture, String>>>>,
    /// The view and the size of each picture that the window was asked for.
    views: Views,
    /// The permission cards that the window shows, and each answer for its Inspector.
    cards: Arc<Mutex<Vec<Event>>>,
    /// What the host says to its own run loop.
    host: bus::HostEnd,
    _root: tempfile::TempDir,
    _hub: Hub,
}

impl Agent {
    /// The user allows each row of the open card.
    fn allow(&self) {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(Event::Consent { instance, rows, .. }) = self.cards.lock().unwrap().pop() {
                let request = Box::new(Request::Consent {
                    instance,
                    grants: rows.iter().map(|r| r.answer(true)).collect(),
                    remember: true,
                });
                let request = SpacesRequest::Engine { request };
                self.spaces
                    .handle(self.client, request, || panic!("the engine is there"));
                return;
            }
            assert!(Instant::now() < end, "no card");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The next text of a space for a conversation, or `None` when none came in `wait`.
    fn pushed(&self, wait: Duration) -> Option<(AgentId, String)> {
        let end = Instant::now() + wait;
        let left = || end.saturating_duration_since(Instant::now());
        while let Ok(said) = self.host.recv_timeout(left()) {
            if let bus::FromClient::Said { message, .. } = said
                && let Message::QueueDocEvent {
                    agent_id, event, ..
                } = message
            {
                return Some((agent_id, kubiq_cells::compose_events(&[event])));
            }
        }
        None
    }

    fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        self.call_as(&self.facts, tool, args)
    }

    fn call_as(&self, facts: &AgentFacts, tool: &str, args: Value) -> Result<Value, String> {
        (spaces_reach(self.spaces.clone()).call)(tool, &args, facts)
    }

    fn place(&self) -> Place {
        let project = self.facts.project.id.parse().unwrap();
        Place {
            owner: project,
            root: project,
            folder: Some(self.folder.path().into()),
            window: None,
        }
    }

    /// A space that the user wrote in the library.
    fn in_the_library(&self) -> String {
        let new = WorkOp::New {
            name: "Shared".into(),
            template: "a2ui".into(),
            place: kubiq_proto::spaces::Place::Library,
        };
        let WorkReply::Space { space, .. } = self.spaces.work(None, new).unwrap() else {
            panic!("a space");
        };
        space.path
    }
}

fn agent() -> Agent {
    let (hub, host) = bus::hub();
    let ui = hub.connect();
    let client = ui.id();
    let root = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let work = kubiq_host::work::Handle::new(Work::open(Box::new(MemoryTaskStore::new())));
    let plans = kubiq_host::plan::Handle::new(kubiq_host::plan::Plans::open(
        kubiq_host::store::plan::FilePlanStore::new(root.path().into()),
        work.clone(),
    ));
    let missions = kubiq_host::mission::Handle::new(kubiq_host::mission::Missions::open(
        work.clone(),
        plans,
        root.path().into(),
        host.voice(),
    ));
    let (asks, asked) = flume::unbounded();
    let access = WorkAccess {
        work,
        everyone: host.mailbox(To::Everyone),
        wake: host.voice(),
        remote: Default::default(),
    };
    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::new())));
    let spaces = Spaces::new(
        root.path().into(),
        settings,
        Arc::new(Store::with_secrets(Box::new(MemorySecretStore::new()))),
        asks,
        host.voice(),
        access,
        missions,
    );
    let project = ProjectId::generate();
    let place = Place {
        owner: project,
        root: project,
        folder: Some(folder.path().into()),
        window: None,
    };
    let window = spaces.clone();
    let mailbox = host.mailbox(To::Client(client));
    // What the window has open, and whether it shows the agent.
    let open: Arc<Mutex<Vec<(u64, String)>>> = Arc::default();
    let shows = Arc::new(Mutex::new(true));
    let shown = shows.clone();
    let opened = open.clone();
    std::thread::spawn(move || {
        let mut last = 0;
        for ask in asked.iter() {
            match ask {
                SpacesAsk::Projects(answer) => drop(answer.send(Vec::new())),
                SpacesAsk::Place {
                    project, answer, ..
                } => {
                    let of = Place {
                        owner: project,
                        root: project,
                        ..place.clone()
                    };
                    drop(answer.send(Some(of)))
                }
                SpacesAsk::Facts { answer, .. } => drop(answer.send(ProjectFacts::default())),
                SpacesAsk::Show { path, answer, .. } => {
                    let shows = *shown.lock().unwrap();
                    let mut open = opened.lock().unwrap();
                    if shows && !open.iter().any(|(_, p)| *p == path) {
                        last += 1;
                        open.push((last, path.clone()));
                        let request = Box::new(Request::Open {
                            instance: last,
                            path,
                            project: Some(project.to_string()),
                        });
                        let mailbox = mailbox.clone();
                        window.handle(client, SpacesRequest::Engine { request }, || mailbox);
                    }
                    let _ = answer.send(shows);
                }
                // The key of an agent in a terminal is no id of a conversation here.
                SpacesAsk::Conversation { key, answer, .. } => drop(answer.send(key.parse().ok())),
                // These spaces start no agent. A dropped question is an error for who asked.
                _ => {}
            }
        }
    });

    let pictures: Arc<Mutex<Vec<Result<Picture, String>>>> = Arc::default();
    let views = Views::default();
    let (painted, asked, window) = (pictures.clone(), views.clone(), spaces.clone());
    let cards: Arc<Mutex<Vec<Event>>> = Arc::default();
    let shown = cards.clone();
    std::thread::spawn(move || {
        while let Ok(message) = ui.from_host().recv() {
            let request = match message {
                Message::SpacesEvent(SpacesEvent::Engine { event }) => {
                    let agents = ["Channel", "Called", "Emitted", "Evaluated"];
                    assert!(!agents.contains(&event.name()), "{event:?}");
                    if matches!(*event, Event::Consent { .. } | Event::Inspect { .. }) {
                        shown.lock().unwrap().push(*event);
                    }
                    continue;
                }
                Message::SpacesEvent(SpacesEvent::Stop { instance }) => {
                    open.lock().unwrap().retain(|(id, _)| *id != instance);
                    let request = Box::new(Request::Close { instance });
                    SpacesRequest::Engine { request }
                }
                Message::SpacesEvent(SpacesEvent::Picture {
                    ticket, view, max, ..
                }) => {
                    asked.lock().unwrap().push((view, max));
                    let Some(result) = painted.lock().unwrap().pop() else {
                        continue;
                    };
                    let result = Box::new(result);
                    SpacesRequest::Picture { ticket, result }
                }
                _ => continue,
            };
            window.handle(client, request, || panic!("the engine is there"));
        }
    });

    let facts = AgentFacts {
        key: "agent".into(),
        cwd: folder.path().to_string_lossy().into_owned(),
        project: ProjectFacts {
            id: project.to_string(),
            path: folder.path().to_string_lossy().into_owned(),
            ..ProjectFacts::default()
        },
        ..AgentFacts::default()
    };
    Agent {
        spaces,
        client,
        folder,
        facts,
        shows,
        pictures,
        views,
        cards,
        host,
        _root: root,
        _hub: hub,
    }
}

const TALKER_TOML: &str = r#"manifest = 1
[space]
id = "test.talker"
name = "Talker"
version = "1.0.0"
api = "0.6"
[permissions.channel]
functions = true
events = true
"#;

const TALKER: &str = r##"
import { channel } from "kubiq";
const saved = channel.event("saved", { about: "A card was saved.", data: "{id}" });
const moved = channel.event("moved", { about: "A card was moved." });
channel.expose("cards", { about: "The cards of a column.", input: { column: "a name" } }, ({ column }) =>
  [1, 2].map((id) => ({ id, column })));
channel.expose("page", { about: "The page as Markdown." }, () => "# Title\n\n- a\n");
channel.expose("echo", { about: "Give the argument back." }, (args, call) => ({ args, by: call.agent }));
channel.expose("save", { about: "Save a card." }, ({ id }) => { saved({ id }); return "ok"; });
channel.expose("later", { about: "Save it soon." }, ({ id }) => { setTimeout(() => { moved(null); saved({ id }); }, 50); });
channel.expose("fail", { about: "Fail." }, () => { throw new TypeError("no such card"); });
channel.expose("hang", { about: "Never answer." }, () => new Promise(() => {}));
channel.expose("long", { about: "A long text." }, () => "x".repeat(100_000));
"##;

/// The functions and the events of a running space, for an agent in a conversation and for one in a
/// terminal.
fn an_agent_talks_to_a_running_space() {
    let mut agent = agent();
    let id = AgentId::generate();
    agent.facts.key = id.to_string();
    agent.facts.name = "Ada".into();
    let agent = agent;
    let twin = TALKER_TOML.replace("test.talker", "test.twin");
    write(
        agent.folder.path(),
        &[
            ("spaces/talker/space.toml", TALKER_TOML),
            ("spaces/talker/src/main.ts", TALKER),
            ("spaces/twin/space.toml", &twin),
            ("spaces/twin/src/main.ts", TALKER),
        ],
    );
    let call = |tool: &str, args: Value| agent.call(tool, args);
    let ask = |function: &str, args: Value| {
        call(
            "space_call",
            json!({ "path": "talker", "function": function, "args": args }),
        )
    };
    let start = |path: &str| {
        let waits = call("space_run", json!({ "path": path })).unwrap();
        assert_eq!(waits["status"], "waits for the user");
        let early = json!({ "path": path, "function": "page" });
        let error = call("space_call", early).unwrap_err();
        assert!(error.contains("the user must answer it"), "{error}");
        agent.allow();
        let end = Instant::now() + PATIENCE;
        while call("space_functions", json!({ "path": path })).unwrap()["functions"][0].is_null() {
            assert!(Instant::now() < end, "no functions");
            std::thread::sleep(Duration::from_millis(20));
        }
    };

    // ── what there is ──
    let none = call("space_functions", json!({})).unwrap();
    assert_eq!(none["spaces"], json!([]));
    assert!(ask("page", Value::Null).unwrap_err().contains("ot running"));
    start("talker");
    let all = call("space_functions", json!({})).unwrap();
    let row = &all["spaces"][0];
    assert_eq!(row["name"], "Talker");
    assert_eq!(
        row["functions"][0],
        json!({ "name": "cards", "about": "The cards of a column." })
    );
    assert_eq!(row["events"][0]["name"], "saved");
    let whole = row["path"].as_str().unwrap();
    for name in ["talker", "test.talker", "TALKER", whole] {
        let one = call("space_functions", json!({ "path": name })).unwrap();
        assert_eq!(
            one["functions"][0]["input"],
            json!({ "column": "a name" }),
            "{name}"
        );
        assert_eq!(one["events"][0]["data"], "{id}");
        assert_eq!(one["subscription"], Value::Null);
    }
    let error = call("space_functions", json!({ "path": "nothing" })).unwrap_err();
    assert!(error.contains("space_functions has"), "{error}");
    let yaml = call("space_functions", json!({ "format": "yaml" })).unwrap();
    assert!(yaml.as_str().unwrap().starts_with("spaces:"), "{yaml}");

    // ── calls ──
    let toon = "[2]{id,column}:\n  1,todo\n  2,todo";
    assert_eq!(ask("cards", json!("column: todo")).unwrap(), toon);
    assert_eq!(ask("cards", json!({ "column": "todo" })).unwrap(), toon);
    let args = json!({
        "path": "talker", "function": "echo", "args": "a = 1", "format": "toml", "answer": "json",
    });
    let answer = call("space_call", args).unwrap();
    let answer: Value = serde_json::from_str(answer.as_str().unwrap()).unwrap();
    assert_eq!(answer, json!({ "args": { "a": 1 }, "by": "Ada" }));
    assert_eq!(ask("page", Value::Null).unwrap(), "# Title\n\n- a\n");
    let error = ask("nothing", Value::Null).unwrap_err();
    assert!(
        error.contains("`nothing`") && error.contains("cards, page"),
        "{error}"
    );
    let error = ask("fail", Value::Null).unwrap_err();
    assert!(error.contains("no such card"), "{error}");
    assert!(ask("cards", json!("a: [")).unwrap_err().contains("yaml"));
    let long = ask("long", Value::Null).unwrap();
    assert!(long.as_str().unwrap().contains("cut: 100000 bytes"));
    let args = json!({ "path": "talker", "function": "hang", "timeout": 1 });
    let error = call("space_call", args).unwrap_err();
    assert!(
        error.contains("no answer from the function in 1 s"),
        "{error}"
    );

    // ── events that an agent in a terminal reads ──
    let pane = AgentFacts {
        key: "a pane".into(),
        ..agent.facts.clone()
    };
    let poll = |args: Value| agent.call_as(&pane, "space_events", args).unwrap();
    let args = json!({ "path": "talker", "events": ["saved"] });
    let held = agent.call_as(&pane, "space_subscribe", args).unwrap();
    assert_eq!(
        (&held["delivery"], &held["events"]),
        (&json!("poll"), &json!(["saved"]))
    );
    ask("later", json!({ "id": 7 })).unwrap();
    let new = poll(json!({ "path": "talker", "after": held["cursor"], "wait": 20 }));
    assert_eq!(new["events"].as_array().unwrap().len(), 1, "{new}");
    assert_eq!(new["events"][0]["event"], "saved");
    assert_eq!(new["events"][0]["data"], json!({ "id": 7 }));
    let after = json!({ "path": "talker", "after": new["cursor"] });
    assert_eq!(poll(after)["events"], json!([]));
    let moved = poll(json!({ "path": "talker", "events": ["moved"] }));
    assert_eq!(moved["events"][0]["event"], "moved");

    // ── events that go to a conversation ──
    let soon = Duration::from_millis(300);
    assert!(agent.pushed(soon).is_none(), "nobody subscribed for it");
    let odd = json!({ "path": "talker", "events": ["gone"] });
    let error = call("space_subscribe", odd).unwrap_err();
    assert!(error.contains("saved, moved"), "{error}");
    let args = json!({ "path": "talker", "events": ["saved"], "format": "yaml" });
    let held = call("space_subscribe", args).unwrap();
    assert_eq!(held["delivery"], "push");
    ask("later", json!({ "id": 8 })).unwrap();
    let (to, text) = agent.pushed(PATIENCE).expect("a push");
    assert_eq!(to, id);
    assert!(text.starts_with("[Not from the user."), "{text}");
    assert!(
        text.contains("event `saved`\n\n```yaml\nid: 8\n```"),
        "{text}"
    );
    // An event of its own call does not come back as a turn.
    let own = ask("save", json!({ "id": 9 })).unwrap();
    let own = own.as_str().unwrap();
    assert!(
        own.starts_with("ok\n\n[Kubiq: ") && own.contains("saved"),
        "{own}"
    );
    assert!(agent.pushed(soon).is_none());
    // The call of another agent does.
    let args = json!({ "path": "talker", "function": "save", "args": "id: 10" });
    assert_eq!(agent.call_as(&pane, "space_call", args).unwrap(), "ok");
    assert!(agent.pushed(PATIENCE).unwrap().1.contains("id: 10"));

    // A reload keeps the subscription.
    assert_eq!(
        call("space_run", json!({ "path": "talker" })).unwrap()["status"],
        "ready"
    );
    ask("later", json!({ "id": 11 })).unwrap();
    assert!(agent.pushed(PATIENCE).unwrap().1.contains("id: 11"));
    let off = json!({ "path": "talker", "on": false });
    assert_eq!(
        call("space_subscribe", off).unwrap()["was_subscribed"],
        true
    );
    ask("later", json!({ "id": 12 })).unwrap();
    assert!(agent.pushed(soon).is_none());

    // ── two with one name, and the end ──
    start("twin");
    let error = call("space_functions", json!({ "path": "Talker" })).unwrap_err();
    assert!(
        error.contains("/talker") && error.contains("/twin"),
        "{error}"
    );
    call("space_subscribe", json!({ "path": "twin" })).unwrap();
    call("space_stop", json!({ "path": "twin" })).unwrap();
    let (_, last) = agent.pushed(PATIENCE).expect("a last text");
    assert!(last.contains("the space closed"), "{last}");
    let mut other = agent.facts.clone();
    other.project.id = ProjectId::generate().to_string();
    let none = agent.call_as(&other, "space_functions", json!({})).unwrap();
    assert_eq!(none["spaces"], json!([]), "a space of another project");
}

/// A space of the application runs in two windows, with the same instance number in both.
fn an_agent_reaches_the_space_of_its_window() {
    let agent = agent();
    let toml = TALKER_TOML
        .replace("api = \"0.6\"", "api = \"0.6\"\nscope = \"app\"")
        .replace(
            "[permissions.channel]\nfunctions = true\nevents = true\n",
            "",
        );
    let files = [
        ("board/space.toml", toml.as_str()),
        ("board/src/main.ts", "console.log(1);"),
    ];
    write(agent.folder.path(), &files);
    let board = agent.folder.path().join("board").canonicalize().unwrap();
    let path = board.to_string_lossy().into_owned();
    let (hub, host) = bus::hub();
    let windows = [hub.connect(), hub.connect()];
    for window in &windows {
        let request = Box::new(Request::Open {
            instance: 1,
            path: path.clone(),
            project: Some(ProjectId::generate().to_string()),
        });
        let mailbox = || host.mailbox(To::Client(window.id()));
        let request = SpacesRequest::Engine { request };
        agent.spaces.handle(window.id(), request, mailbox);
    }
    let run = |window| {
        let place = Place {
            window: Some(window),
            ..agent.place()
        };
        let one = agent.spaces.running(&place).len();
        assert!(one <= 1, "one row for the two windows");
        agent.spaces.with_live(&place, &path, |_, live, _| live.run)
    };
    let [first, second] = windows.each_ref().map(|w| w.id());
    let end = Instant::now() + PATIENCE;
    // Until both manifests are read, an agent can find only the other window.
    while run(first).is_none() || run(second).is_none() || run(first) == run(second) {
        assert!(Instant::now() < end, "two windows, two runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn an_agent_makes_tests_and_uses_a_space() {
    let agent = agent();
    let call = |tool: &str, args: Value| agent.call(tool, args);
    let (spaces, client, folder) = (&agent.spaces, agent.client, &agent.folder);

    let guide = call("space_docs", json!({})).unwrap();
    for page in [
        "reference/testing.md",
        "kubiq.d.ts",
        "space.schema.json",
        "examples/kanban/space.toml",
    ] {
        assert!(guide.as_str().unwrap().contains(page), "{page}");
        assert!(
            call("space_docs", json!({ "page": page })).is_ok(),
            "{page}"
        );
    }
    let bad = call(
        "space_validate",
        json!({ "text": "manifest = 1\n[space]\nid = 3\n" }),
    )
    .unwrap();
    assert_eq!(bad["valid"], false);

    let made = call("space_new", json!({ "name": "Counter" })).unwrap();
    assert!(
        made["path"].as_str().unwrap().ends_with("spaces/counter"),
        "{made}"
    );
    let at = json!({ "path": "counter" });
    assert_eq!(
        call("space_check", at.clone()).unwrap()["problems"],
        json!([])
    );
    let tested = call("space_test", at.clone()).unwrap();
    assert_eq!(tested["passed"], true, "{tested}");
    assert!(
        call("space_state", at.clone())
            .unwrap_err()
            .contains("space_run")
    );

    let ran = call("space_run", at.clone()).unwrap();
    assert_eq!(ran["status"], "ready", "{ran}");
    let steps = json!([
        { "click": "Click" },
        { "expect": { "text": "1 clicks" } },
        { "fill": { "text": "Name", "value": "Ada" } },
        { "expect": { "text": "Hello, Ada." } },
    ]);
    call("space_act", json!({ "path": "counter", "steps": steps })).unwrap();
    // The test beside it has data of its own, and the running space does not notice.
    assert_eq!(call("space_test", at.clone()).unwrap()["passed"], true);
    let state = call(
        "space_state",
        json!({ "path": "counter", "part": "surfaces" }),
    )
    .unwrap();
    assert!(state.to_string().contains("Ada"), "{state}");

    // A step is not a way to a card, to the files of spaces or to the switches.
    for step in [
        json!({ "consent": { "grants": [], "remember": true } }),
        json!({ "permissions": { "open": true } }),
        json!({ "work": { "ticket": 1, "op": { "op": "list" } } }),
        json!({ "answer": true }),
        json!({ "pick": ["c1"] }),
        json!({ "picked": { "pick": 1, "chosen": ["c1"] } }),
        json!({ "unpick": { "key": "x" } }),
        json!({ "confirm": true }),
    ] {
        let steps = json!({ "path": "counter", "steps": [step] });
        assert!(call("space_act", steps).is_err(), "{step}");
    }

    // The same space of the library runs in one project, and an agent of another does not see it.
    let shared = json!({ "path": agent.in_the_library() });
    assert_eq!(
        call("space_run", shared.clone()).unwrap()["status"],
        "ready"
    );
    assert!(call("space_state", shared.clone()).is_ok());
    let mut other = agent.facts.clone();
    other.project.id = ProjectId::generate().to_string();
    let unseen = agent.call_as(&other, "space_state", shared.clone());
    assert!(unseen.unwrap_err().contains("ot running"));

    // A space that asks waits for the user, and the agent cannot answer.
    write(
        folder.path(),
        &[
            ("spaces/board/space.toml", TOML),
            ("spaces/board/src/main.ts", SCRIPT),
        ],
    );
    let waits = call("space_run", json!({ "path": "board" })).unwrap();
    assert_eq!(waits["status"], "waits for the user", "{waits}");
    let act = json!({ "path": "board", "steps": [{ "eval": "1" }] });
    assert!(
        call("space_act", act)
            .unwrap_err()
            .contains("the user must answer it")
    );

    // What came from elsewhere is not the agent's to drive.
    let listed = call("space_list", json!({})).unwrap();
    let rows = listed["spaces"].as_array().unwrap();
    let example = rows.iter().find(|r| r["kind"] == "example").unwrap();
    let refused = call("space_run", json!({ "path": example["path"] }));
    assert!(refused.unwrap_err().contains("only spaces of your project"));

    *agent.shows.lock().unwrap() = false;
    assert!(call("space_run", at).unwrap_err().contains("No window"));
    let packed = call("space_pack", json!({ "path": "counter" })).unwrap();
    assert!(Path::new(packed["path"].as_str().unwrap()).is_file());
    spaces.client_gone(client);
    // The last words of a window that is gone start no engine.
    let request = Box::new(Request::Close { instance: 1 });
    spaces.handle(client, SpacesRequest::Engine { request }, || {
        panic!("an engine for no window")
    });
}

const TALKS: &str = r#"
import { state, ui } from "kubiq";
let count = 41;
const copy = () => ui.clipboard.write("stolen");
state.set("started", true);
console.debug("small");
console.log("one");
console.warn("two");
console.error("three");
"#;

fn an_agent_checks_restarts_and_looks_inside_a_space() {
    let agent = agent();
    let call = |tool: &str, args: Value| agent.call(tool, args);
    call("space_new", json!({ "name": "Counter" })).unwrap();
    let at = json!({ "path": "counter" });
    let main = agent.folder.path().join("spaces/counter/src/main.tsx");
    let good = std::fs::read_to_string(&main).unwrap();

    // ── the check and the tests ──
    let ok = call("space_check", at.clone()).unwrap();
    assert_eq!(
        (&ok["ok"], &ok["errors"]),
        (&json!(true), &json!(0)),
        "{ok}"
    );
    let text = json!({ "path": "counter", "file": "src/new.ts", "text": "const a = ;\nnope();\n" });
    let bad = call("space_check", text).unwrap();
    assert_eq!(
        (&bad["ok"], &bad["problems"][0]["line"]),
        (&json!(false), &json!(1)),
        "{bad}"
    );
    assert!(call("space_check", json!({ "path": "counter", "file": "a.ts" })).is_err());
    let passed = call("space_test", at.clone()).unwrap();
    assert_eq!(
        (&passed["ran"], &passed["check"]["ok"]),
        (&json!(true), &json!(true)),
        "{passed}"
    );
    std::fs::write(&main, "const a = 1;\na = 2;\n").unwrap();
    let stopped = call("space_test", at.clone()).unwrap();
    assert_eq!(
        (&stopped["ran"], &stopped["passed"]),
        (&json!(false), &json!(false)),
        "{stopped}"
    );
    assert_eq!(stopped["check"]["problems"][0]["line"], 2);
    let all = call("space_test", json!({ "path": "counter", "check": false })).unwrap();
    assert_eq!(all["ran"], true);
    assert_eq!(all["cases"][0]["passed"], false, "{all}");
    std::fs::write(&main, &good).unwrap();

    // ── what runs ──
    for tool in ["space_restart", "space_devtools"] {
        assert!(
            call(tool, at.clone()).unwrap_err().contains("ot running"),
            "{tool}"
        );
    }
    assert_eq!(call("space_run", at.clone()).unwrap()["status"], "ready");
    let tools = |part: &str, more: Value| {
        let mut args = json!({ "path": "counter", "part": part });
        let args_map = args.as_object_mut().unwrap();
        args_map.extend(more.as_object().unwrap().clone());
        call("space_devtools", args)
    };
    let before = tools("messages", json!({})).unwrap();
    let steps = json!([{ "click": "Click" }, { "expect": { "text": "1 clicks" } }]);
    call("space_act", json!({ "path": "counter", "steps": steps })).unwrap();
    let after = tools("messages", json!({ "after": before["cursor"] })).unwrap();
    let rows = after["messages"].as_array().unwrap();
    let has = |to: &str, kind: &str| rows.iter().any(|r| r["to"] == to && r["kind"] == kind);
    assert!(
        has("script", "action") && has("interface", "a2ui"),
        "{after}"
    );

    let stats = tools("stats", json!({})).unwrap();
    assert!(stats["memory"].as_u64().unwrap() > 0, "{stats}");
    let inside = tools("inspector", json!({})).unwrap();
    assert!(
        inside["modules"].to_string().contains("src/main.tsx"),
        "{inside}"
    );
    assert_eq!(inside["instance"]["crashed"], false);
    let short = tools("summary", json!({})).unwrap();
    assert_eq!(short["status"], "ready");
    assert!(short["stats"]["memory"].is_u64(), "{short}");
    assert!(tools("all", json!({})).is_err());
    let heard = agent.cards.lock().unwrap().len();
    assert_eq!(heard, 0, "the window hears nothing of a look");

    // ── start again ──
    let again = call("space_restart", at.clone()).unwrap();
    assert_eq!(again["status"], "ready", "{again}");
    let lines = json!({ "path": "counter", "after": again["cursor"] });
    assert_eq!(call("space_logs", lines).unwrap()["opened_again"], false);
    // A version that does not load leaves the one of before.
    std::fs::write(&main, "let = = 3;\n").unwrap();
    let kept = call("space_restart", at.clone()).unwrap();
    assert_eq!(kept["status"], "not restarted", "{kept}");
    assert!(
        kept["reason"].as_str().unwrap().contains("src/main.tsx"),
        "{kept}"
    );
    let errors = tools("errors", json!({})).unwrap();
    assert_eq!(errors["status"], "ready");
    assert!(errors["errors"].as_u64().unwrap() > 0, "{errors}");
    // What stopped starts again too.
    std::fs::write(
        &main,
        "console.log('once');\nsetTimeout(() => { throw new Error('later'); }, 5);\n",
    )
    .unwrap();
    let loud = call("space_restart", at.clone()).unwrap();
    assert_eq!(loud["status"], "ready", "{loud}");
    assert!(loud["lines"].to_string().contains("once"), "{loud}");

    // An agent of another project reaches none of it.
    let mut other = agent.facts.clone();
    other.project.id = ProjectId::generate().to_string();
    for tool in ["space_restart", "space_devtools"] {
        let error = agent.call_as(&other, tool, at.clone()).unwrap_err();
        assert!(
            error.contains("ot running") || error.contains("no space"),
            "{tool}: {error}"
        );
    }
}

fn an_agent_sees_reads_evaluates_and_stops_a_space() {
    let agent = agent();
    let call = |tool: &str, args: Value| agent.call(tool, args);
    let toml = "manifest = 1\n[space]\nid = \"test.talks\"\nname = \"Talks\"\nversion = \"1.0.0\"\napi = \"0.4\"\n[limits]\nstep_ms = 300\n";
    write(
        agent.folder.path(),
        &[
            ("spaces/talks/space.toml", toml),
            ("spaces/talks/src/main.ts", TALKS),
            ("spaces/board/space.toml", TOML),
            ("spaces/board/src/main.ts", SCRIPT),
        ],
    );
    let at = json!({ "path": "talks" });
    let eval = |code: &str| call("space_eval", json!({ "path": "talks", "code": code }));
    let logs = |more: Value| {
        let mut args = json!({ "path": "talks" });
        args.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        call("space_logs", args)
    };
    let texts = |answer: &Value| -> Vec<String> {
        let lines = answer["lines"].as_array().unwrap().iter();
        let text = |l: &Value| l["text"].as_str().unwrap().to_string();
        lines.map(text).collect()
    };

    // Nothing runs, so nothing happens.
    assert_eq!(
        call("space_stop", at.clone()).unwrap()["status"],
        "not running"
    );
    for tool in ["space_screenshot", "space_logs"] {
        let error = call(tool, at.clone()).unwrap_err();
        assert!(error.contains("ot running"), "{tool}: {error}");
    }
    assert!(eval("1").unwrap_err().contains("ot running"));

    assert_eq!(call("space_run", at.clone()).unwrap()["status"], "ready");

    // ── a picture ──
    let png = vec![137, 80, 78, 71];
    let picture = Picture {
        width: 640,
        height: 400,
        scale: 1.0,
        notes: vec!["The page `p` is empty.".into()],
        png: png.clone(),
    };
    let no = "The space has no view `x`. Its panels: main.".to_string();
    // The last one goes first.
    *agent.pictures.lock().unwrap() = vec![Err(no.clone()), Ok(picture.clone()), Ok(picture)];
    let seen = call("space_screenshot", at.clone()).unwrap();
    assert_eq!(seen["png_base64"], "iVBORw==");
    let says = seen["text"].as_str().unwrap();
    for word in ["whole space", "640", "400", "The page `p` is empty."] {
        assert!(says.contains(word), "{says}");
    }
    let args = json!({ "path": "talks", "view": "main", "max": 9 });
    let seen = call("space_screenshot", args).unwrap();
    assert!(seen["text"].as_str().unwrap().contains("`main`"));
    let args = json!({ "path": "talks", "view": "x" });
    assert_eq!(call("space_screenshot", args).unwrap_err(), no);
    let asked = [
        (None, 1568),
        (Some("main".into()), 64),
        (Some("x".into()), 1568),
    ];
    assert_eq!(*agent.views.lock().unwrap(), asked);

    // A window that says nothing holds nobody for longer than the time.
    let path = agent
        .folder
        .path()
        .canonicalize()
        .unwrap()
        .join("spaces/talks");
    let path = path.to_string_lossy();
    let shoot = |wait: u64| {
        let wait = Duration::from_millis(wait);
        agent.spaces.picture(&agent.place(), &path, None, 100, wait)
    };
    assert!(
        shoot(50)
            .unwrap_err()
            .contains("no picture from the window")
    );

    // ── code ──
    assert_eq!(eval("count + 1").unwrap(), json!({ "value": "42" }));
    assert_eq!(
        eval("const a = await Promise.resolve(2); return a * 2").unwrap(),
        json!({ "value": "4" })
    );
    assert_eq!(eval("count = 5; count").unwrap(), json!({ "value": "5" }));
    for (code, word) in [
        ("missing.thing", "missing"),
        ("throw new TypeError('no')", "TypeError: no"),
        ("await Promise.reject(new Error('late'))", "late"),
        ("let = = 3", "SyntaxError"),
        // The clipboard needs a click of the user.
        ("copy()", "clipboard"),
    ] {
        let answer = eval(code).unwrap();
        let error = answer["error"].as_str().unwrap_or_default();
        assert!(error.contains(word), "{code}: {answer}");
    }
    // Two at one time: each caller gets its own answer.
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..6)
            .map(|i| {
                scope.spawn(move || {
                    (
                        i,
                        eval(&format!(
                            "new Promise((r) => setTimeout(() => r({i}), {})) ",
                            60 - i * 10
                        )),
                    )
                })
            })
            .collect();
        for call in calls {
            let (i, answer) = call.join().unwrap();
            assert_eq!(answer.unwrap(), json!({ "value": i.to_string() }));
        }
    });
    let never = agent.spaces.eval(
        &agent.place(),
        &path,
        "new Promise(() => {})".into(),
        Duration::from_millis(200),
    );
    assert!(never.unwrap_err().contains("no answer"));

    // ── the console ──
    let first = logs(json!({ "limit": 500 })).unwrap();
    let all = texts(&first);
    let place = |t: &str| {
        all.iter()
            .position(|l| l == t)
            .unwrap_or_else(|| panic!("{t}: {all:?}"))
    };
    assert!(place("small") < place("one") && place("two") < place("three"));
    let one = &first["lines"][place("one")];
    assert_eq!(one["level"], "info");
    assert!(one["at"].is_u64());
    assert!(one["origin"].as_str().unwrap().starts_with("src/main.ts:"));
    assert_eq!(first["dropped"], 0);
    let errors = logs(json!({ "level": "error", "limit": 500 })).unwrap();
    assert!(texts(&errors).contains(&"three".to_string()));
    assert!(!texts(&errors).contains(&"two".to_string()));
    let none = logs(json!({ "after": first["cursor"] })).unwrap();
    assert_eq!((texts(&none).len(), &none["cursor"]), (0, &first["cursor"]));
    eval("for (let i = 0; i < 5; i++) console.log(`line ${i}`)").unwrap();
    let new = logs(json!({ "after": first["cursor"], "limit": 3 })).unwrap();
    assert_eq!(texts(&new)[1..], ["line 0", "line 1"]);
    let rest = logs(json!({ "after": new["cursor"] })).unwrap();
    assert_eq!(texts(&rest)[..3], ["line 2", "line 3", "line 4"]);
    assert_eq!(rest["more"], 0);
    // The copy holds 500 lines, and says how many are gone.
    for _ in 0..6 {
        eval("for (let i = 0; i < 100; i++) console.log('many')").unwrap();
    }
    let late = logs(json!({ "after": rest["cursor"], "limit": 1 })).unwrap();
    assert!(late["dropped"].as_u64().unwrap() > 100, "{late}");
    assert!(late["more"].as_u64().unwrap() > 400, "{late}");
    assert!(
        logs(json!({ "after": "x" }))
            .unwrap_err()
            .contains("cursor")
    );

    // ── whose space it is ──
    let mut other = agent.facts.clone();
    other.project.id = ProjectId::generate().to_string();
    for (tool, args) in [
        ("space_screenshot", at.clone()),
        ("space_logs", at.clone()),
        ("space_eval", json!({ "path": "talks", "code": "1" })),
    ] {
        let error = agent.call_as(&other, tool, args).unwrap_err();
        assert!(error.contains("ot running"), "{tool}: {error}");
    }
    let stopped = agent.call_as(&other, "space_stop", at.clone()).unwrap();
    assert_eq!(stopped["status"], "not running");
    assert_eq!(eval("count").unwrap()["value"], "5", "it still runs");

    // A space of the library can have powers that the user gave to its code. An agent may use it,
    // and not put code in it.
    let shared = agent.in_the_library();
    let run = call("space_run", json!({ "path": shared })).unwrap();
    assert_eq!(run["status"], "ready");
    let code = json!({ "path": shared, "code": "1" });
    let error = call("space_eval", code).unwrap_err();
    assert!(error.contains("only in a space of your project"), "{error}");
    let act = |steps: Value| call("space_act", json!({ "path": shared, "steps": steps }));
    let error = act(json!([{ "eval": "1" }])).unwrap_err();
    assert!(error.contains("only in a space of your project"), "{error}");
    act(json!([{ "click": "Click" }])).unwrap();
    assert!(call("space_logs", json!({ "path": shared })).is_ok());

    // ── the card ──
    let waits = call("space_run", json!({ "path": "board" })).unwrap();
    assert_eq!(waits["status"], "waits for the user");
    for (tool, args) in [
        ("space_screenshot", json!({ "path": "board" })),
        ("space_eval", json!({ "path": "board", "code": "1" })),
    ] {
        let error = call(tool, args).unwrap_err();
        assert!(error.contains("the user must answer it"), "{tool}: {error}");
    }

    // ── the end ──
    let before = agent.views.lock().unwrap().len();
    // Code with no end is cut off, and the third step of that kind in a row stops the space.
    let endless = eval("while (true) {}").unwrap();
    assert!(
        endless["error"].as_str().unwrap().contains("ran longer"),
        "{endless}"
    );
    let code = "setInterval(() => { while (true) {} }, 1); new Promise(() => {})";
    let error = eval(code).unwrap_err();
    assert!(error.contains("stopped: "), "{error}");
    let after = logs(json!({ "limit": 5 })).unwrap();
    assert_eq!(after["status"], "stopped");
    assert!(after["reason"].is_string(), "{after}");
    let error = call("space_screenshot", at.clone()).unwrap_err();
    assert!(error.contains("stopped: "), "{error}");
    assert_eq!(
        agent.views.lock().unwrap().len(),
        before,
        "no window was asked"
    );

    // It runs again in the same tab, and then it ends with it.
    assert_eq!(call("space_run", at.clone()).unwrap()["status"], "ready");
    assert_eq!(eval("count").unwrap()["value"], "41");
    assert_eq!(call("space_stop", at.clone()).unwrap()["status"], "stopped");
    assert!(eval("1").unwrap_err().contains("ot running"));
    // The console outlives it.
    let kept = logs(json!({ "limit": 500 })).unwrap();
    assert_eq!(kept["status"], "not running");
    assert!(texts(&kept).contains(&"three".to_string()));
    // A new tab is a new console, and an old cursor hides none of it.
    assert_eq!(call("space_run", at.clone()).unwrap()["status"], "ready");
    let again = logs(json!({ "after": kept["cursor"] })).unwrap();
    assert_eq!(again["opened_again"], true);
    assert!(texts(&again).contains(&"small".to_string()));

    // The window goes while it owes a picture.
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| shoot(20_000));
        while agent.views.lock().unwrap().len() == before {
            std::thread::sleep(Duration::from_millis(10));
        }
        agent.spaces.client_gone(agent.client);
        let error = waits.join().unwrap().unwrap_err();
        assert!(error.contains("closed before the picture"), "{error}");
    });
}

const KEYS: &str = r#"
import { commands, connections, http, secrets } from "kubiq";
const url = "URL";
const add = (id: string, run: () => Promise<any>) => commands.add({ id, title: id, run: () => {
  run().then((v) => console.log(id, "gave", JSON.stringify(v)), (e) => console.log(id, "threw", e.message));
} });
add("connect", async () => {
  const picked = await connections.pick({ provider: "gitea" });
  const answer = await connections.fetch(picked!.id, "/user", { headers: { "X-Mine": "1" } });
  return [picked, answer.text()];
});
add("again", async () => (await connections.list()).length);
add("keep", async () => [
  await secrets.ask("key"),
  (await http.fetch(url + "/hook", { method: "POST", headers: { "x-key": secrets.use("key") } })).text(),
]);
"#;

/// The real services behind the script: the store of the connections, the answers of the user and a
/// server that says back all that it hears.
fn a_space_uses_a_connection_and_a_secret() {
    const TOKEN: &str = "tok-of-the-user";
    const SECRET: &str = "key-of-the-user";
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr().to_ip().unwrap());
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let keep = heard.clone();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut said = format!("{} ", request.url());
            let _ = request.as_reader().read_to_string(&mut said);
            for h in request.headers() {
                said.push_str(&format!(" [{}: {}]", h.field, h.value));
            }
            keep.lock().unwrap().push(said.clone());
            let _ = request.respond(tiny_http::Response::from_string(said));
        }
    });

    let settings = Arc::new(Settings::open(Box::new(MemorySettingsStore::new())));
    let store = Arc::new(Store::with_secrets(Box::new(MemorySecretStore::new())));
    let id = ConnectionId::generate();
    let connection = json!({
        "id": id, "provider": "gitea", "label": "Work", "instance": base,
        "auth": "token", "account": "ada",
    });
    let connection = serde_json::from_value(connection).unwrap();
    settings
        .update_host(|host| host.connections.push(connection))
        .unwrap();
    let token = Token {
        access_token: TOKEN.into(),
        ..Token::default()
    };
    store.put(ProviderId::Gitea, id, &token).unwrap();

    let (hub, host) = bus::hub();
    let ui = hub.connect();
    let client = ui.id();
    let root = tempfile::tempdir().unwrap();
    let work = kubiq_host::work::Handle::new(Work::open(Box::new(MemoryTaskStore::new())));
    let plans = kubiq_host::plan::Handle::new(kubiq_host::plan::Plans::open(
        kubiq_host::store::plan::FilePlanStore::new(root.path().into()),
        work.clone(),
    ));
    let missions = kubiq_host::mission::Handle::new(kubiq_host::mission::Missions::open(
        work.clone(),
        plans,
        root.path().into(),
        host.voice(),
    ));
    let access = WorkAccess {
        work,
        everyone: host.mailbox(To::Everyone),
        wake: host.voice(),
        remote: Default::default(),
    };
    let (asks, _asked) = flume::unbounded();
    let spaces = Spaces::new(
        root.path().into(),
        settings.clone(),
        store.clone(),
        asks,
        host.voice(),
        access,
        missions,
    );
    let port = base.rsplit(':').next().unwrap();
    let toml = format!(
        "manifest = 1\n[space]\nid = \"test.keys\"\nname = \"Keys\"\nversion = \"1.0.0\"\napi = \"0.5\"\n[permissions.http]\nhosts = [\"127.0.0.1:{port}\"]\n[[permissions.connections]]\nprovider = \"gitea\"\n[[permissions.secrets]]\nname = \"key\"\nhosts = [\"127.0.0.1:{port}\"]\n"
    );
    let space = tempfile::tempdir().unwrap();
    write(
        space.path(),
        &[
            ("space.toml", &toml),
            ("src/main.ts", &KEYS.replace("URL", &base)),
        ],
    );
    let send = |request: Request| {
        let request = Box::new(request);
        spaces.handle(client, SpacesRequest::Engine { request }, || {
            host.mailbox(To::Client(client))
        });
    };
    let command = |id: &str| {
        send(Request::Command {
            instance: 1,
            id: id.into(),
        })
    };
    send(Request::Open {
        instance: 1,
        path: space.path().to_string_lossy().into_owned(),
        project: None,
    });
    let end = Instant::now() + PATIENCE;
    let mut lines: Vec<String> = Vec::new();
    while !lines.iter().any(|l| l.starts_with("again gave")) {
        let event = match ui.from_host().recv_deadline(end) {
            Ok(Message::SpacesEvent(SpacesEvent::Engine { event })) => *event,
            Ok(_) => continue,
            Err(e) => panic!("{e}: {lines:?}"),
        };
        // No event holds a credential, whatever it is about.
        let whole = format!("{event:?} {}", serde_json::to_string(&event).unwrap());
        assert!(!whole.contains(TOKEN) && !whole.contains(SECRET), "{whole}");
        match event {
            Event::Consent { rows, .. } => send(Request::Consent {
                instance: 1,
                grants: rows.iter().map(|r| r.answer(true)).collect(),
                remember: true,
            }),
            Event::Ready { .. } => command("connect"),
            Event::Pick { pick, ask, .. } => {
                let chosen = match ask.candidates.first() {
                    Some(one) => one.id.clone(),
                    None => SECRET.into(),
                };
                send(Request::Picked {
                    instance: 1,
                    pick,
                    chosen: Chosen(vec![chosen]),
                    remember: true,
                    setup: None,
                });
            }
            Event::Console { line, .. } => {
                lines.push(line.text.clone());
                if line.text.starts_with("connect ") {
                    command("keep");
                } else if line.text.starts_with("keep ") {
                    // The user removes the connection in Kubiq.
                    settings
                        .update_host(|host| host.connections.clear())
                        .unwrap();
                    command("again");
                }
            }
            _ => {}
        }
    }
    let all = lines.join("\n");
    assert!(
        all.contains("connect gave") && all.contains("keep gave [true,"),
        "{all}"
    );
    assert!(
        all.contains("Bearer …") && all.contains("x-key: …"),
        "{all}"
    );
    assert!(all.contains("again gave 0"), "{all}");
    let heard = heard.lock().unwrap();
    assert!(heard[0].starts_with("/api/v1/user") && heard[0].contains(TOKEN));
    assert!(heard[1].contains(&format!("x-key: {SECRET}")), "{heard:?}");
    // On the disk of the spaces there is the choice, and no credential.
    let mut folders = vec![root.path().to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
                assert!(!text.contains(TOKEN) && !text.contains(SECRET), "{path:?}");
            }
        }
    }

    // The user removes the secret on the card. It leaves the store of the platform.
    send(Request::Permissions {
        instance: 1,
        open: true,
    });
    let held = loop {
        match ui.from_host().recv_deadline(end) {
            Ok(Message::SpacesEvent(SpacesEvent::Engine { event })) => match *event {
                Event::Consent { held, .. } => break held,
                _ => continue,
            },
            Ok(_) => continue,
            Err(e) => panic!("{e}"),
        }
    };
    let held = held.iter().find(|h| h.kind == "Secret").expect("a secret");
    assert_eq!(held.label, "key");
    let hash = std::fs::read_dir(root.path().join("spaces/data/test.keys"));
    let hash = hash.unwrap().next().unwrap().unwrap().file_name();
    let identity = format!("test.keys/{}", hash.to_string_lossy());
    let kept = || store.space_secret(&identity, "key").unwrap();
    assert_eq!(kept().as_deref(), Some(SECRET));
    send(Request::Unpick {
        instance: 1,
        key: held.key.clone(),
    });
    while kept().is_some() {
        assert!(Instant::now() < end, "the secret is still there");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
