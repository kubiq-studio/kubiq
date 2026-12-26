//! The spaces, end to end: a window on the real coordinator, and an agent on the tools of
//! `kubiq-spaces`. Each running space has a real worker process.
//!
//! A worker is this program again, so the target has a `main` of its own (`harness = false`).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kubiq_host::config::{ConfigRoot, RootSource};
use kubiq_host::coordinator;
use kubiq_host::mcp::{AgentFacts, ProjectFacts, WorkAccess, spaces_reach};
use kubiq_host::projects::Projects;
use kubiq_host::settings::Settings;
use kubiq_host::spaces::{Place, Spaces, SpacesAsk};
use kubiq_host::store::memory::{
    MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
};
use kubiq_host::work::Work;
use kubiq_proto::bus::{self, Client, Hub, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::settings::{HostSettings, SettingsLayer};
use kubiq_proto::spaces::{
    Event, Look, Request, SpaceScope, SpacesEvent, SpacesRequest, WorkOp, WorkReply,
};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(20);

fn main() {
    kubiq_host::spaces::main_if_worker();
    let tests: [(&str, fn()); 3] = [
        (
            "a_window_runs_a_space_of_its_project",
            a_window_runs_a_space_of_its_project,
        ),
        (
            "the_settings_end_a_space_and_a_scope",
            the_settings_end_a_space_and_a_scope,
        ),
        (
            "an_agent_makes_tests_and_uses_a_space",
            an_agent_makes_tests_and_uses_a_space,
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
        coordinator::start(
            host,
            config,
            projects,
            Work::open(Box::new(MemoryTaskStore::new())),
            Settings::open(Box::new(MemorySettingsStore::new())),
            kubiq_host::tasksrc::Registry::with_defaults(),
            kubiq_host::runners::Registry::with_defaults(),
            pending,
            kubiq_host::drone_modes::DroneModes::new(None, Default::default()),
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

    fn send(&self, request: Request) {
        let request = Box::new(request);
        self.ui
            .send(Message::Spaces(SpacesRequest::Engine { request }));
    }

    /// Find the space of the project as the library does, and open it.
    fn start(&self) {
        self.ui.send(Message::Spaces(SpacesRequest::Look {
            look: Look {
                project: Some(self.project),
                agents: Vec::new(),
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
        assert!(board.scopes.contains(&SpaceScope::Proc));
        self.send(Request::Open {
            instance: 1,
            path: board.path.clone(),
            project: Some(self.project.to_string()),
        });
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

/// The tools, over a window that this test plays: it opens what the agent asks for.
fn an_agent_makes_tests_and_uses_a_space() {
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
    };
    let window = spaces.clone();
    let mailbox = host.mailbox(To::Client(client));
    // What the window has open, and whether it shows the agent.
    let shows = Arc::new(Mutex::new(true));
    let shown = shows.clone();
    std::thread::spawn(move || {
        let mut open: Vec<String> = Vec::new();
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
                SpacesAsk::Show { path, answer, .. } => {
                    let shows = *shown.lock().unwrap();
                    if shows && !open.contains(&path) {
                        open.push(path.clone());
                        let request = Box::new(Request::Open {
                            instance: open.len() as u64,
                            path,
                            project: Some(project.to_string()),
                        });
                        let mailbox = mailbox.clone();
                        window.handle(client, SpacesRequest::Engine { request }, || mailbox);
                    }
                    let _ = answer.send(shows);
                }
            }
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
    let server = spaces_reach(spaces.clone());
    let call = |tool: &str, args: Value| (server.call)(tool, &args, &facts);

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
    ] {
        let steps = json!({ "path": "counter", "steps": [step] });
        assert!(call("space_act", steps).is_err(), "{step}");
    }

    // The same space of the library runs in one project, and an agent of another does not see it.
    let new = WorkOp::New {
        name: "Shared".into(),
        template: "a2ui".into(),
        place: kubiq_proto::spaces::Place::Library,
    };
    let WorkReply::Space { space, .. } = spaces.work(None, new).unwrap() else {
        panic!("a space");
    };
    let shared = json!({ "path": space.path });
    assert_eq!(
        call("space_run", shared.clone()).unwrap()["status"],
        "ready"
    );
    assert!(call("space_state", shared.clone()).is_ok());
    let mut other = facts.clone();
    other.project.id = ProjectId::generate().to_string();
    let unseen = (server.call)("space_state", &shared, &other);
    assert!(unseen.unwrap_err().contains("does not run"));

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
            .contains("waits for the user")
    );

    // What came from elsewhere is not the agent's to drive.
    let listed = call("space_list", json!({})).unwrap();
    let rows = listed["spaces"].as_array().unwrap();
    let example = rows.iter().find(|r| r["kind"] == "example").unwrap();
    let refused = call("space_run", json!({ "path": example["path"] }));
    assert!(refused.unwrap_err().contains("not of your project"));

    *shows.lock().unwrap() = false;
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
