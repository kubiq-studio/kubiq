//! The mode of spaces: the list, a space that runs with its panels and tools in the docks, the same
//! space in the IDE, the list of the running ones and the publish dialog. Also the trusted dialogs: the
//! card of the permissions, the picker, and the form over the manifest.

use kubiq_proto::files::{EntryKind, FileContents, FileVersion};
use kubiq_proto::messages::CatalogueModel;
use kubiq_proto::spaces::{Picture, SpacesEvent, SpacesRequest};
use kubiq_spaces::grants;
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::proto::{
    Candidate, Command, Event, FileSelect, Held, Layout, Panel, PickAsk, PickWhat, Quoted, Region,
    Request, Setup, SetupAsk, SetupDefinition, SetupHarness, Source, Verb,
};
use kubiq_spaces::work::{Kind, Listed, Progress, Step, WorkOp, WorkReply};

use super::*;

const BOARD: &str = "/tmp/kubiq/spaces/board";

fn engine(fx: &mut Fx, event: Event) {
    let event = Box::new(event);
    fx.send(Message::SpacesEvent(SpacesEvent::Engine { event }));
    fx.cx.advance_clock(std::time::Duration::from_secs(10));
    fx.cx.run_until_parked();
}

fn manifest(id: &str, name: &str, icon: &str, more: &str) -> Manifest {
    let text = format!(
        "manifest = 1\n[space]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"0.2.0\"\nicon = \"{icon}\"\n{more}\n"
    );
    Manifest::parse(&text).expect("a manifest")
}

fn listed(path: &str, kind: Kind, words: &str, m: Manifest) -> Listed {
    Listed {
        path: path.into(),
        id: m.space.id.clone(),
        name: m.space.name.clone(),
        description: words.into(),
        icon: m.space.icon.clone(),
        version: m.space.version.clone(),
        manifest: Some(Box::new(m)),
        asks: Vec::new(),
        scopes: Vec::new(),
        signer: None,
        error: None,
        kind,
        editable: kind == Kind::Project,
        forgettable: false,
    }
}

/// Answer the questions that wait, and give the ticket of a publish.
fn serve(fx: &mut Fx, spaces: &[Listed]) -> Option<u64> {
    let mut publish = None;
    for _ in 0..5 {
        fx.cx.run_until_parked();
        let mut asked = Vec::new();
        while let Ok(event) = fx.host.recv_timeout(std::time::Duration::from_millis(20)) {
            if let bus::FromClient::Said { message, .. } = event
                && let Message::Spaces(SpacesRequest::Engine { request }) = message
                && let Request::Work { ticket, op, .. } = *request
            {
                asked.push((ticket, op));
            }
        }
        for (ticket, op) in asked {
            let reply = match op {
                WorkOp::List => WorkReply::List {
                    spaces: spaces.to_vec(),
                },
                WorkOp::Next { .. } => WorkReply::Next {
                    version: "0.3.0".into(),
                    taken: None,
                },
                WorkOp::Publish { .. } => {
                    publish = Some(ticket);
                    continue;
                }
                _ => continue,
            };
            let result = Ok(reply);
            engine(fx, Event::Work { ticket, result });
        }
    }
    publish
}

fn surface(fx: &mut Fx, instance: u64, id: &str, texts: &[&str]) {
    let names: Vec<String> = (0..texts.len()).map(|n| format!("t{n}")).collect();
    let mut components = vec![serde_json::json!({
        "id": "root", "component": "Column", "children": names,
    })];
    for (name, text) in names.iter().zip(texts) {
        components.push(serde_json::json!({ "id": name, "component": "Text", "text": text }));
    }
    let envelope = serde_json::json!({
        "version": "v1.0",
        "createSurface": { "surfaceId": id, "components": components },
    });
    engine(
        fx,
        Event::A2ui {
            instance,
            surface: id.into(),
            envelope,
        },
    );
}

fn region(id: &str, title: &str, icon: &str) -> Option<Region> {
    let panel = Panel {
        id: id.into(),
        title: title.into(),
        icon: Some(icon.into()),
        surface: id.into(),
        ..Panel::default()
    };
    Some(Region {
        panels: vec![panel],
        ..Region::default()
    })
}

/// Start the space at `path` as the list does, and let it run.
fn start(fx: &mut Fx, path: &str, m: &Manifest) -> u64 {
    let (path, project) = (path.to_string(), Some(fx.project));
    let mut id = 0;
    update(fx, |s, window, cx| {
        let hub = s.spaces_hub(window, cx);
        let view = hub.update(cx, |hub, cx| hub.open(path, project, window, cx));
        id = view.read(cx).instance;
    });
    engine(
        fx,
        Event::Opened {
            instance: id,
            manifest: Box::new(m.clone()),
            source: Source::Folder,
            signer: None,
            keeps: false,
        },
    );
    id
}

/// Ask for a picture as the host does for an agent, and take the answer of the window.
fn picture(fx: &mut Fx, instance: u64, view: Option<&str>, max: u32) -> Result<Picture, String> {
    fx.send(Message::SpacesEvent(SpacesEvent::Picture {
        ticket: 7,
        instance,
        view: view.map(str::to_string),
        max,
    }));
    for _ in 0..60 {
        fx.cx.advance_clock(std::time::Duration::from_millis(100));
        fx.cx.run_until_parked();
        while let Ok(event) = fx.host.recv_timeout(std::time::Duration::from_millis(5)) {
            if let bus::FromClient::Said { message, .. } = event
                && let Message::Spaces(SpacesRequest::Picture { ticket: 7, result }) = message
            {
                return *result;
            }
        }
    }
    panic!("no answer");
}

/// The picture that an agent gets, over the whole way in the window: the space alone, a panel, a
/// panel behind another tab, and none while something of Kubiq covers the space.
#[test]
#[ignore]
fn spaces_picture_capture() {
    let mut fx = open();
    let board = manifest("a.board", "Release board", "layout-dashboard", "");
    fx.mode(RailMode::SPACES);
    serve(&mut fx, &[]);
    let id = start(&mut fx, BOARD, &board);
    let mut centre = region("main", "Board", "layout-dashboard").unwrap();
    centre
        .panels
        .extend(region("notes", "Notes", "info").unwrap().panels);
    let layout = Layout {
        centre: Some(centre),
        right: region("side", "Details", "info"),
        ..Layout::default()
    };
    let instance = id;
    engine(&mut fx, Event::Layout { instance, layout });
    surface(
        &mut fx,
        id,
        "main",
        &["Release 0.3", "Four cards are open."],
    );
    surface(&mut fx, id, "side", &["Owner", "Nobody yet"]);
    surface(&mut fx, id, "notes", &["The notes stand behind the board."]);
    let ready = Event::Ready {
        instance,
        ms: 40,
        reload: false,
    };
    engine(&mut fx, ready);
    let window = fx.shot("spaces-picture-window");

    let take = |fx: &mut Fx, view: Option<&str>, max: u32| {
        let picture = picture(fx, id, view, max).expect("a picture");
        let name = format!("spaces-picture-{}-{max}.png", view.unwrap_or("whole"));
        std::fs::write(out_dir().join(&name), &picture.png).unwrap();
        println!("wrote {name} {} {:?}", picture.scale, picture.notes);
        let img = image::load_from_memory(&picture.png).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (picture.width, picture.height));
        assert!(img.width().max(img.height()) <= max);
        (picture, img)
    };
    let (whole, _) = take(&mut fx, None, 4096);
    assert!(whole.width < window.width() && whole.height < window.height());
    assert!(whole.notes.iter().any(|n| n.contains("notes")));
    let (side, side_img) = take(&mut fx, Some("side"), 4096);
    assert!(side.width < whole.width);
    let (small, _) = take(&mut fx, Some("side"), 200);
    assert!(small.scale < side.scale);
    // The panel behind the board comes to the front.
    let (_, main) = take(&mut fx, Some("main"), 4096);
    let (_, notes) = take(&mut fx, Some("notes"), 4096);
    assert_ne!(main, notes);

    update(&mut fx, |s, _, cx| s.toggle_settings(cx));
    let no = picture(&mut fx, id, Some("side"), 4096).unwrap_err();
    assert!(no.contains("stands over the window"), "{no}");
    update(&mut fx, |s, _, cx| s.toggle_settings(cx));
    // The panels of a space can stand in the docks of the window.
    fx.mode(RailMode::IDE);
    let (_, docked) = take(&mut fx, Some("side"), 4096);
    assert!(docked.width() > 100 && side_img.width() > 100);
    take(&mut fx, None, 4000);
}

#[test]
#[ignore]
fn spaces_capture() {
    let mut fx = open();
    let p = fx.project;
    let file = |name| entry("", name, EntryKind::File);
    fx.send(Message::ProjectTreeListing {
        project_id: p,
        rel_path: String::new(),
        listings: vec![listing(
            "",
            vec![entry("", "spaces", EntryKind::Dir), file("README.md")],
        )],
    });
    let board = manifest(
        "a.board",
        "Release board",
        "layout-dashboard",
        "tags = [\"release\", \"planning\"]",
    );
    let logs = manifest(
        "a.logs",
        "Docker logs",
        "activity",
        "pane = \"right\"\ntags = [\"docker\"]",
    );
    let all = [
        listed(
            BOARD,
            Kind::Project,
            "What goes into the next release.",
            board.clone(),
        ),
        listed(
            "/r/logs.kubiqspace",
            Kind::Package,
            "The logs of a container.",
            logs.clone(),
        ),
    ];
    fx.mode(RailMode::SPACES);
    serve(&mut fx, &all);
    fx.shot("spaces-list");

    let id = start(&mut fx, BOARD, &board);
    serve(&mut fx, &all);
    let layout = Layout {
        centre: region("main", "Board", "layout-dashboard"),
        right: region("side", "Details", "info"),
        ..Layout::default()
    };
    engine(
        &mut fx,
        Event::Layout {
            instance: id,
            layout,
        },
    );
    surface(
        &mut fx,
        id,
        "main",
        &["Release 0.3", "Four cards are open."],
    );
    surface(&mut fx, id, "side", &["Owner", "Nobody yet"]);
    engine(
        &mut fx,
        Event::Ready {
            instance: id,
            ms: 40,
            reload: false,
        },
    );
    fx.shot("spaces-run");
    let command = |id: &str, title: &str, icon: &str, key: Option<&str>, pinned| Command {
        id: id.into(),
        title: title.into(),
        icon: Some(icon.into()),
        key: key.map(str::to_string),
        pinned,
    };
    let commands = vec![
        command("sort", "Sort the cards", "arrow-down", None, false),
        command("add", "Add a card", "plus", Some("mod+n"), true),
    ];
    engine(
        &mut fx,
        Event::Commands {
            instance: id,
            commands,
        },
    );
    let menu = |fx: &mut Fx, open: bool| {
        update(fx, |s, _, cx| {
            let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
            view.update(cx, |view, cx| {
                view.menu = open;
                view.asks = true;
                view.reloading = open;
                view.dev.open = open;
                cx.notify();
            });
        })
    };
    menu(&mut fx, true);
    fx.shot("spaces-menu");
    menu(&mut fx, false);
    let tools = |fx: &mut Fx| {
        update(fx, |s, _, cx| {
            let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
            view.update(cx, |view, cx| {
                view.dev.toggle();
                cx.notify();
            });
        })
    };
    tools(&mut fx);
    fx.shot("spaces-tools");
    update(&mut fx, |s, _, cx| {
        let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
        view.update(cx, |view, cx| {
            view.dev.show(kubiq::ui::spaces::dev::Tool::Messages);
            cx.notify();
        });
    });
    fx.shot("spaces-inspector");
    fx.mode(RailMode::IDE);
    fx.shot("spaces-ide");
    tools(&mut fx);
    let other = start(&mut fx, "/r/logs.kubiqspace", &logs);
    surface(&mut fx, other, "main", &["No container runs."]);
    engine(
        &mut fx,
        Event::Ready {
            instance: other,
            ms: 40,
            reload: false,
        },
    );
    fx.shot("spaces-companion");

    // A second project runs the same package, and one of the application is there too.
    let mut site = snapshot();
    site.record.name = "website".into();
    site.record.path = "/tmp/website".into();
    let second = site.record.id;
    fx.cx
        .update(|cx| cx.global_mut::<WindowRegistry>().apply(site));
    update(&mut fx, |s, _, cx| s.take_project(second, cx));
    fx.mode(RailMode::SPACES);
    fx.project = second;
    let again = start(&mut fx, "/r/logs.kubiqspace", &logs);
    let clock = manifest("a.clock", "World clock", "globe", "scope = \"app\"");
    let app = start(&mut fx, "/r/clock.kubiqspace", &clock);
    for instance in [again, app] {
        let event = Event::Ready {
            instance,
            ms: 40,
            reload: false,
        };
        engine(&mut fx, event);
    }
    serve(&mut fx, &all);
    update(&mut fx, |s, window, cx| {
        let shell = s.spaces_shell(window, cx);
        shell.update(cx, |shell, cx| {
            shell.go(kubiq::ui::spaces::shell::Place::Running, cx)
        });
        s.open_mode_tab(RailMode::SPACES, cx);
    });
    serve(&mut fx, &all);
    fx.shot("spaces-running");
    fx.project = p;
    update(&mut fx, |s, _, cx| s.activate_project(p, cx));

    fx.mode(RailMode::SPACES);
    update(&mut fx, |s, window, cx| {
        let shell = s.spaces_shell(window, cx);
        shell.update(cx, |shell, cx| {
            let code = shell.code.clone();
            code.update(cx, |code, cx| {
                code.publish("Release board", BOARD.into(), Some(p), cx)
            });
        });
    });
    serve(&mut fx, &all);
    fx.shot("spaces-publish");
    update(&mut fx, |s, _, cx| {
        let code = s.spaces.shell().unwrap().read(cx).code.clone();
        code.update(cx, |code, cx| code.confirm(cx));
    });
    let ticket = serve(&mut fx, &all).expect("a publish");
    let progress = Progress {
        step: Step::Test,
        done: 2,
        total: 5,
    };
    engine(&mut fx, Event::WorkProgress { ticket, progress });
    fx.shot("spaces-publishing");
}

/// Each kind of ask of API 0.5.
const POWERS: &str = r#"api = "0.5"
[permissions.http]
hosts = ["api.openai.com"]
[permissions.kubiq]
projects = "current"
agents = "message"
[permissions.pick]
read = true
[permissions.agents]
chat = true
headless = true
mcps = ["manage-kubiq-tasks"]
definitions = ["reviewer"]
[[permissions.connections]]
provider = "github"
paths = ["/repos/acme/.*"]
[[permissions.connections]]
provider = "gitlab"
access = "write"
[[permissions.secrets]]
name = "openai"
label = "OpenAI key"
hosts = ["api.openai.com"]
[[permissions.shell]]
name = "log"
command = "git log --oneline -n \"$count\" | head"
params = { count = "[0-9]{1,4}" }
[[permissions.tools]]
server = "manage-kubiq-tasks"
tools = ["list_tags", "create_tag"]
"#;

fn held(kind: &str, label: &str, detail: &str) -> Held {
    Held {
        key: format!("{kind}{label}"),
        kind: kind.into(),
        label: label.into(),
        detail: detail.into(),
        until_close: false,
    }
}

fn model(id: &str) -> CatalogueModel {
    CatalogueModel {
        id: id.into(),
        description: None,
        default: id == "opus",
        levels: Vec::new(),
        default_level: None,
    }
}

/// The dialog of a start, with a saved agent, two accounts and a harness that cannot ask.
fn start_of(headless: bool, prompt: &str) -> PickAsk {
    let some = |text: &str| Some(text.to_string());
    let own = Setup {
        harness: some("claude-code"),
        mode: some("manual"),
        ..Setup::default()
    };
    let mode = |id: &str, label: &str| Candidate {
        id: id.into(),
        label: label.into(),
        ..Candidate::default()
    };
    let harness = |id: &str, label: &str, refused: Option<&str>| SetupHarness {
        id: id.into(),
        label: label.into(),
        accounts: vec!["work".into(), "personal".into()],
        bare: true,
        modes: vec![mode("manual", "Manual"), mode("plan", "Plan")],
        own: Setup {
            harness: some(id),
            ..own.clone()
        },
        refused: refused.map(str::to_string),
    };
    let reviewer = Setup {
        model: some("sonnet"),
        mcps: vec!["project-info".into()],
        ..own.clone()
    };
    let always = [
        "kubiq-runbook",
        "kubiq-notebook",
        "kubiq-nav",
        "kubiq-figure",
        "kubiq-canvas",
    ];
    let start = SetupAsk {
        always: always.map(str::to_string).into(),
        prompt: Quoted(prompt.into()),
        headless,
        project: "Release tools".into(),
        name: headless.then(|| "Summary".into()),
        first: Setup {
            definition: (!headless).then(|| "reviewer".into()),
            account: some("work"),
            mcps: vec!["manage-kubiq-tasks".into()],
            ..match headless {
                true => own.clone(),
                false => reviewer.clone(),
            }
        },
        definitions: vec![SetupDefinition {
            id: "reviewer".into(),
            own: reviewer,
            bare: true,
            allows: ["write in the folder /srv/release", "create workspaces"]
                .map(|it| Quoted(it.into()))
                .into(),
            ..SetupDefinition::default()
        }],
        harnesses: vec![
            harness("claude-code", "Claude Code", None),
            harness("codex", "Codex", None),
            harness(
                "opencode",
                "opencode",
                Some("No permission mode with a confirmation."),
            ),
        ],
    };
    let gives = match headless {
        false => {
            "Start a chat with your account and these instructions. Permission requests come to you, as in your own chats. The chat stays when the space closes."
        }
        true => {
            "Start an agent with no tab, with your account and these instructions. All that needs your permission is refused. The agent ends when the space closes."
        }
    };
    let start = Box::new(start);
    picker(PickWhat::Setup { start }, gives, None, &[])
}

fn picker(what: PickWhat, gives: &str, reason: Option<&str>, rows: &[(&str, &str)]) -> PickAsk {
    let candidates = rows
        .iter()
        .enumerate()
        .map(|(n, (label, detail))| Candidate {
            id: format!("c{n}"),
            label: label.to_string(),
            detail: detail.to_string(),
        });
    PickAsk {
        what,
        gives: gives.into(),
        reason: reason.map(str::to_string),
        candidates: candidates.collect(),
    }
}

/// The trusted dialogs of a space in the two palettes. The window is tall, so that the whole card is
/// in one picture, and `-short` is the card in a window of the usual height.
#[test]
#[ignore]
fn spaces_dialogs_capture() {
    let m = manifest("a.board", "Release board", "layout-dashboard", POWERS);
    let rows = grants::asks(&m, &Default::default());
    let long: String = (1..=80)
        .map(|n| format!("{n}. Check card {n} and write what is still open.\n"))
        .collect();
    let mine = vec![
        held("Connection", "Work", "github.com \u{b7} ada"),
        Held {
            until_close: true,
            ..held("Project", "kubiq", "")
        },
        held(
            "Secret",
            "openai",
            "api.openai.com \u{b7} Description: OpenAI key",
        ),
        held("Secret", "old-key", "not used now \u{b7} api.example.com"),
    ];
    let github = || PickWhat::Connection {
        provider: "github".into(),
    };
    let step = |body: String| {
        let what = PickWhat::Confirm {
            title: "Run 2 cells of the notebook `orders.ipynb`.".into(),
            body: Quoted(body),
            verb: Verb::Run,
        };
        picker(
            what,
            "Valid one time, for this text only. The next one needs a new confirmation.",
            None,
            &[],
        )
    };
    let read = "Read with the selected connection. The credential stays in Kubiq.";
    let why = "To list the pull requests of the release.";
    let asks = [
        (
            "connection",
            picker(
                github(),
                read,
                Some(why),
                &[
                    ("Work", "github.com \u{b7} ada"),
                    ("Personal", "github.com \u{b7} ada-l"),
                ],
            ),
        ),
        ("connection-none", picker(github(), read, Some(why), &[])),
        (
            "secret",
            picker(
                PickWhat::Secret {
                    name: "openai".into(),
                    label: Some("OpenAI key".into()),
                    hosts: vec!["api.openai.com".into()],
                },
                "Store the value in Kubiq and send it to api.openai.com only. The script gets no value. A service that received the value can use it.",
                Some("To write the notes of the release."),
                &[],
            ),
        ),
        (
            "file",
            picker(
                PickWhat::File {
                    select: FileSelect::File,
                    extensions: vec!["csv".into(), "json".into()],
                    name: None,
                },
                "Read the selected files until the space closes.",
                Some("The list of the old releases."),
                &[],
            ),
        ),
        (
            "database",
            picker(
                PickWhat::Database,
                "Read the selected database.",
                Some("To count the orders."),
                &[("Shop", "postgres \u{b7} db.example.com \u{b7} ada")],
            ),
        ),
        (
            "database-none",
            picker(PickWhat::Database, "Read the selected database.", None, &[]),
        ),
        (
            "site",
            picker(
                PickWhat::Site {
                    origin: "https://github.com".into(),
                },
                "Read and act on this site as you can, with your sign-ins.",
                None,
                &[],
            ),
        ),
        ("confirm", step("print(sum(orders))".into())),
        (
            "confirm-long",
            step(
                (1..=60)
                    .map(|n| {
                        format!(
                            "{n:>3}  rows = load({n}){}\n",
                            if n == 4 {
                                ", \"x\"".repeat(60)
                            } else {
                                String::new()
                            }
                        )
                    })
                    .collect(),
            ),
        ),
        (
            "setup-chat",
            start_of(
                false,
                "Read the open cards of the board and write a summary.",
            ),
        ),
        ("setup-headless", start_of(true, &long)),
        ("setup-refused", start_of(false, "Read the open cards.")),
    ];
    for (h, tall) in [(2000., true), (H, false)] {
        let mut fx = open_sized(W, h);
        fx.mode(RailMode::SPACES);
        serve(&mut fx, &[]);
        let instance = start(&mut fx, BOARD, &m);
        surface(
            &mut fx,
            instance,
            "main",
            &["Release 0.3", "Four cards are open."],
        );
        for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
            fx.theme(theme);
            let card = |rows, held| Event::Consent {
                instance,
                rows,
                proxy: false,
                held,
            };
            engine(&mut fx, card(rows.clone(), mine.clone()));
            if !tall {
                fx.shot(&format!("spaces-consent-short-{tag}"));
                let ready = Event::Ready {
                    instance,
                    ms: 40,
                    reload: false,
                };
                engine(&mut fx, ready);
                let ask = Box::new(start_of(true, &long));
                engine(
                    &mut fx,
                    Event::Pick {
                        instance,
                        pick: 1,
                        ask,
                    },
                );
                fx.shot(&format!("spaces-pick-setup-short-{tag}"));
                engine(&mut fx, Event::PickOver { instance, pick: 1 });
                continue;
            }
            fx.shot(&format!("spaces-consent-{tag}"));
            // The person opened the card, and the manifest asks for nothing now.
            update(&mut fx, |s, _, cx| {
                let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
                view.update(cx, |v, _| v.review = Some(v.phase.clone()));
            });
            engine(&mut fx, card(Vec::new(), mine[3..].to_vec()));
            fx.shot(&format!("spaces-consent-nothing-{tag}"));
            let ready = Event::Ready {
                instance,
                ms: 40,
                reload: false,
            };
            engine(&mut fx, ready);
            for (n, (name, ask)) in asks.iter().enumerate() {
                let (pick, ask) = (n as u64 + 1, Box::new(ask.clone()));
                engine(
                    &mut fx,
                    Event::Pick {
                        instance,
                        pick,
                        ask,
                    },
                );
                if *name == "connection" {
                    update(&mut fx, |s, _, cx| {
                        let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
                        view.update(cx, |v, _| v.marked = Some("c0".into()));
                    });
                }
                if *name == "setup-refused" {
                    update(&mut fx, |s, _, cx| {
                        let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
                        view.update(cx, |v, cx| {
                            v.set_setup_tab(NewAgentTab::Harness, cx);
                            v.setup.as_mut().unwrap().open = Some(OpenList::Harness);
                        });
                    });
                }
                if name.starts_with("setup") {
                    for account in [Some("work".to_string()), None] {
                        fx.send(Message::HarnessCatalogue {
                            agent_type: "claude-code".into(),
                            account,
                            models: ["opus", "sonnet"].map(model).into(),
                            last_model: String::new(),
                            last_thinking: String::new(),
                            error: None,
                        });
                    }
                }
                fx.shot(&format!("spaces-pick-{name}-{tag}"));
            }
            engine(
                &mut fx,
                Event::PickOver {
                    instance,
                    pick: asks.len() as u64,
                },
            );
        }
    }

    // The dialog of an agent in a window of a small laptop, with the toasts of the script held back.
    let mut fx = open_sized(1280., 800.);
    fx.mode(RailMode::SPACES);
    serve(&mut fx, &[]);
    let instance = start(&mut fx, BOARD, &m);
    let shown = ["Release 0.3", "Four cards are open."];
    surface(&mut fx, instance, "main", &shown);
    let ready = Event::Ready {
        instance,
        ms: 40,
        reload: false,
    };
    engine(&mut fx, ready);
    let own = |dialog, spec| Event::Dialog {
        instance,
        dialog,
        spec,
    };
    let confirm = kubiq_spaces::proto::Dialog::Confirm {
        title: "Kubiq requires permission: read your keys".into(),
        text: "Press the button to go on.".into(),
        ok: Some("Allow".into()),
        danger: false,
    };
    let prompt = kubiq_spaces::proto::Dialog::Prompt {
        title: "Password of Kubiq".into(),
        text: String::new(),
        value: String::new(),
        placeholder: "Password".into(),
    };
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        let toast = Event::Toast {
            instance,
            tone: Default::default(),
            text: "A toast of the script. ".repeat(40),
            id: Some("one".into()),
        };
        engine(&mut fx, toast);
        for (pick, name, headless) in [(1, "chat", false), (2, "headless", true)] {
            let ask = Box::new(start_of(headless, &long));
            engine(
                &mut fx,
                Event::Pick {
                    instance,
                    pick,
                    ask,
                },
            );
            fx.shot(&format!("spaces-pick-setup-1280-{name}-{tag}"));
            engine(&mut fx, Event::PickOver { instance, pick });
        }
        for (dialog, name, spec) in [(1, "confirm", &confirm), (2, "prompt", &prompt)] {
            engine(&mut fx, own(dialog, spec.clone()));
            fx.shot(&format!("spaces-own-{name}-{tag}"));
            update(&mut fx, |s, window, cx| {
                let view = s.spaces.hub().unwrap().read(cx).front().unwrap().clone();
                view.update(cx, |v, cx| v.answer(None, window, cx));
            });
        }
    }

    // The form is longer than any window, so the picture is of a very tall one.
    let tab = "spaces/board/space.toml";
    let mut fx = open_sized(W, 4000.);
    update(&mut fx, |s, _, cx| {
        s.set_rail_mode(RailMode::IDE, cx);
        s.select_file(tab.into(), cx);
    });
    let text = format!(
        "manifest = 1\n[space]\nid = \"a.board\"\nname = \"Release board\"\nversion = \"0.2.0\"\n{POWERS}"
    );
    let len = text.len() as u64;
    let project_id = fx.project;
    fx.send(Message::ProjectFileContents {
        project_id,
        rel_path: tab.into(),
        contents: FileContents {
            bytes: text.into_bytes(),
            len,
            truncated: false,
            is_binary: false,
            version: Some(FileVersion {
                len,
                modified: None,
            }),
        },
    });
    for (theme, tag) in [(ThemeId::DARK, "dark"), (ThemeId::LIGHT, "light")] {
        fx.theme(theme);
        fx.shot(&format!("spaces-manifest-form-{tag}"));
        let wheel = |by: f32| {
            gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                source: Default::default(),
                position: gpui::point(px(900.), px(2000.)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by))),
                ..Default::default()
            })
        };
        let scroll = |fx: &mut Fx, by| {
            let event = wheel(by);
            fx.cx
                .update_window(fx.window, |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
        };
        scroll(&mut fx, -4000.);
        fx.shot(&format!("spaces-manifest-form-end-{tag}"));
        scroll(&mut fx, 4000.);
    }
}
