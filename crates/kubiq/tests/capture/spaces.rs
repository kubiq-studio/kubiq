//! The mode of spaces: the list, a space that runs with its panels and tools in the docks, the same
//! space in the IDE, the list of the running ones and the publish dialog.

use kubiq_proto::files::EntryKind;
use kubiq_proto::spaces::{Picture, SpacesEvent, SpacesRequest};
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::proto::{Event, Layout, Panel, Region, Request, Source};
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
            view.dev.show(kubiq::ui::spaces::dev::Tool::Inspector);
            view.dev.aspect = kubiq::ui::spaces::dev::Aspect::Messages;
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

    fx.mode(RailMode::SPACES);
    update(&mut fx, |s, window, cx| {
        let shell = s.spaces_shell(window, cx);
        shell.update(cx, |shell, cx| {
            shell.go(kubiq::ui::spaces::shell::Place::Running, cx);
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
