//! Agents' canvases, from the bus to the tab: the card and its records, what an open tab asks of the
//! host, what each frame of the untrusted page becomes, and what happens when something is missing.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::WindowRegistry;
use kubiq::state::canvas::{Tab, panel_key};
use kubiq::state::conversation::ConvBlock;
use kubiq::web_export::bridge::FromCanvas;
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::canvas::{
    Anchor, CanvasComment, CanvasDoc, CanvasEvent, CanvasId, CanvasRecord, CanvasRequest, CanvasState,
    EVENT_BYTES_MAX, Looked, Pack, RevisionInfo, Snapshot, TEXT_BYTES_MAX,
};
use kubiq_proto::conversation::ConvUpdate;
use kubiq_proto::ids::{ProjectId, SessionId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};
use serde_json::{Value, json};

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    agent: AgentId,
    seq: RefCell<u64>,
}

impl Fixture {
    fn open(cx: &mut TestAppContext) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });
        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held.borrow_mut().take().expect("the window has its state");
        let agent = an_agent();
        let fixture = Self {
            state,
            window,
            host,
            agent: agent.id,
            seq: RefCell::new(0),
        };
        let session = WorkSession {
            id: agent.session,
            name: "the project".into(),
            branch: String::new(),
            worktree: false,
        };
        fixture.send(
            Message::ConversationStarted {
                project_id: project,
                agent: Box::new(agent),
                session,
                accepts_input: true,
            },
            cx,
        );
        fixture
    }

    fn send(&self, message: Message, cx: &mut TestAppContext) {
        self.host.send(To::Everyone, message);
        cx.run_until_parked();
    }

    fn update(&self, update: ConvUpdate, cx: &mut TestAppContext) {
        *self.seq.borrow_mut() += 1;
        let seq = *self.seq.borrow();
        self.send(
            Message::ConversationUpdate {
                agent_id: self.agent,
                seq,
                update: Box::new(update),
                raw: None,
            },
            cx,
        );
    }

    /// What the window said that `pick` takes, waiting for the first one.
    fn hears<T>(&self, cx: &mut TestAppContext, pick: impl Fn(Message) -> Option<T>) -> Vec<T> {
        let mut heard = Vec::new();
        for _ in 0..200 {
            cx.run_until_parked();
            while let Ok(event) = self.host.recv_timeout(Duration::from_millis(5)) {
                if let FromClient::Said { message, .. } = event
                    && let Some(found) = pick(message)
                {
                    heard.push(found);
                }
            }
            if !heard.is_empty() {
                break;
            }
        }
        heard
    }

    fn event(&self, id: &CanvasId, event: CanvasEvent, cx: &mut TestAppContext) {
        self.send(
            Message::CanvasEvent {
                agent_id: self.agent,
                canvas_id: id.clone(),
                event: Box::new(event),
            },
            cx,
        );
    }

    /// Every request about a canvas that waits on the bus now.
    fn requests(&self, cx: &mut TestAppContext) -> Vec<CanvasRequest> {
        cx.run_until_parked();
        let mut heard = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event
                && let Message::Canvas { request, .. } = message
            {
                heard.push(*request);
            }
        }
        heard
    }

    /// The card of the canvas is in the transcript, and its tab is open.
    fn opened(cx: &mut TestAppContext) -> (Self, CanvasRecord, String) {
        let fixture = Self::open(cx);
        let record = a_record(3, 2);
        fixture.update(ConvUpdate::Canvas(Box::new(record.clone())), cx);
        let (agent, id) = (fixture.agent, record.id.clone());
        fixture.act(cx, |state, _, cx| state.open_canvas(agent, &id, cx));
        let key = panel_key(agent, &record.id);
        (fixture, record, key)
    }

    /// The tab has its document, its packs and a chrome that is ready.
    fn live(cx: &mut TestAppContext) -> (Self, CanvasRecord, String) {
        let (fixture, record, key) = Self::opened(cx);
        fixture.event(&record.id, CanvasEvent::Doc(Box::new(a_doc(2, &[]))), cx);
        fixture.pack(Pack::Core, cx);
        fixture.frame(&key, FromCanvas::Ready, cx);
        fixture.requests(cx);
        (fixture, record, key)
    }

    fn pack(&self, pack: Pack, cx: &mut TestAppContext) {
        let path = an_archive().display().to_string();
        self.send(
            Message::WebBundleReady {
                app: pack.app().to_string(),
                version: "1".into(),
                path,
            },
            cx,
        );
    }

    fn frame(&self, key: &str, frame: FromCanvas, cx: &mut TestAppContext) {
        self.act(cx, |state, _, cx| state.canvas_frame(key, frame, cx));
    }

    fn tab<T>(&self, key: &str, cx: &mut TestAppContext, read: impl FnOnce(&Tab) -> T) -> T {
        self.state
            .read_with(cx, |state, _| read(&state.canvases.tabs[key]))
    }

    /// What the window queued for the chrome, read over the same address that the chrome reads.
    fn sent(&self, key: &str, cx: &mut TestAppContext) -> Vec<Value> {
        let url = self.tab(key, cx, |tab| tab.session.as_ref().unwrap().url.clone());
        let body = ureq::get(format!("{url}bridge"))
            .call()
            .expect("the bridge answers")
            .body_mut()
            .read_to_string()
            .unwrap();
        serde_json::from_str(&body).unwrap()
    }

    fn act(
        &self,
        cx: &mut TestAppContext,
        act: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>),
    ) {
        let state = self.state.clone();
        self.window
            .update(cx, |_, window, cx| {
                state.update(cx, |state, cx| act(state, window, cx))
            })
            .unwrap();
        cx.run_until_parked();
    }
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: "kubiq".into(),
            path: "/tmp/kubiq".into(),
            colour: 0,
            custom_colour: None,
            storage: Default::default(),
            temporary: false,
            system: false,
            created_at: Utc::now(),
            last_opened_at: None,
            search_excludes: Vec::new(),
            hidden: Vec::new(),
            index: None,
            mission_term: None,
            tools: Vec::new(),
            managed_repos: Vec::new(),
            lanes: Vec::new(),
            runs_on: None,
            initials: String::new(),
            definitions_use_global: true,
            tools_terminal_env: true,
            tools_shell: None,
            definitions_allowed: Vec::new(),
            harness_agents: Default::default(),
            workspaces: Vec::new(),
        },
        health: ProjectHealth::Ok,
        open_panes: 0,
        ephemeral: false,
        workarea: "/tmp/kubiq-workarea".into(),
    }
}

fn an_agent() -> WorkAgent {
    WorkAgent {
        id: AgentId::generate(),
        session: SessionId::generate(),
        task: None,
        parent: None,
        name: "Claude Code".into(),
        summary: None,
        title: None,
        definition: None,
        activity: Activity::Ended,
        branch: "main".into(),
        tokens: 0.0,
        harness: "Claude Code".into(),
        account: "work".into(),
        model: String::new(),
        context_pct: 0,
        persistent: false,
        accept_all: false,
        restorable: false,
        debug_dump: None,
        run_dir: None,
        config_dir: None,
        control: Default::default(),
        thread: Vec::new(),
    }
}

fn a_record(revisions: u64, current: u64) -> CanvasRecord {
    CanvasRecord {
        id: CanvasId::generate(),
        title: "How the bus works".into(),
        state: CanvasState::Idle,
        status: "The flow is complete".into(),
        revisions: (1..=revisions)
            .map(|number| RevisionInfo {
                number,
                at: 0,
                note: String::new(),
            })
            .collect(),
        current,
        packs: Vec::new(),
        waiting: 0,
        model: None,
        saves: 5,
    }
}

fn a_doc(revision: u64, packs: &[Pack]) -> CanvasDoc {
    CanvasDoc {
        revision,
        files: [("index.html".to_string(), format!("<p>{revision}</p>"))].into(),
        data: json!({"n": revision}),
        packs: packs.to_vec(),
    }
}

/// A bundle with no files in it.
fn an_archive() -> PathBuf {
    // Written one time: the tests run side by side, and a second write empties the file first.
    static PATH: std::sync::LazyLock<PathBuf> = std::sync::LazyLock::new(|| {
        let path = std::env::temp_dir().join(format!("kubiq-canvas-pack-{}", std::process::id()));
        let mut bytes = b"[]".to_vec();
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(b"KUBQBND1");
        std::fs::write(&path, bytes).unwrap();
        path
    });
    PATH.clone()
}

#[gpui::test]
fn a_card_takes_newer_records_only(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut record = a_record(1, 1);
    // A record with no card yet changes nothing. The card brings the newest one.
    fixture.event(
        &record.id,
        CanvasEvent::Changed(Box::new(record.clone())),
        cx,
    );
    let titles = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, cx| {
            let held = state.conversation(fixture.agent, cx).unwrap();
            held.blocks
                .iter()
                .filter_map(|block| match block {
                    ConvBlock::Canvas(record) => Some(record.title.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    assert!(titles(cx).is_empty());

    fixture.update(ConvUpdate::Canvas(Box::new(record.clone())), cx);
    (record.saves, record.title) = (7, "newer".into());
    fixture.event(
        &record.id,
        CanvasEvent::Changed(Box::new(record.clone())),
        cx,
    );
    (record.saves, record.title) = (6, "older".into());
    fixture.event(
        &record.id,
        CanvasEvent::Changed(Box::new(record.clone())),
        cx,
    );
    fixture.update(ConvUpdate::Canvas(Box::new(record)), cx);
    assert_eq!(titles(cx), ["newer"]);
}

#[gpui::test]
fn an_open_tab_watches_and_a_closed_one_leaves(cx: &mut TestAppContext) {
    let (fixture, _, key) = Fixture::opened(cx);
    assert_eq!(fixture.requests(cx), [CanvasRequest::Watch]);
    // One frame more asks nothing more.
    fixture.act(cx, |_, _, cx| cx.notify());
    assert_eq!(fixture.requests(cx), []);

    // The host forgets who watches when it stops the canvases.
    let agent_id = fixture.agent;
    fixture.send(Message::ConversationUnloaded { agent_id }, cx);
    assert_eq!(fixture.requests(cx), [CanvasRequest::Watch]);

    fixture.act(cx, |state, _, cx| {
        state.canvas_frame(&key, FromCanvas::Shortcut { key: "w".into() }, cx)
    });
    assert_eq!(fixture.requests(cx), [CanvasRequest::Leave]);
    fixture.state.read_with(cx, |state, _| {
        assert!(state.canvases.tabs.is_empty());
    });
}

#[gpui::test]
fn a_deleted_conversation_closes_its_canvases(cx: &mut TestAppContext) {
    let (fixture, ..) = Fixture::live(cx);
    let agent_id = fixture.agent;
    fixture.send(Message::ConversationDeleted { agent_id }, cx);
    fixture.state.read_with(cx, |state, _| {
        assert!(state.canvases.tabs.is_empty());
    });
}

/// The host answers `Watch` only while the setting is on, so the tab asks again when it goes on.
#[gpui::test]
fn the_setting_is_off_and_turning_it_on_watches_again(cx: &mut TestAppContext) {
    let (fixture, ..) = Fixture::opened(cx);
    fixture.requests(cx);
    fixture.act(cx, |state, _, cx| {
        assert!(!state.workbench.settings.host.canvas);
        state.toggle_canvas(cx);
    });
    assert_eq!(fixture.requests(cx), [CanvasRequest::Watch]);
}

#[gpui::test]
fn the_document_waits_for_its_packs_and_the_chrome(cx: &mut TestAppContext) {
    let (fixture, record, key) = Fixture::opened(cx);
    fixture.hears(cx, |message| {
        matches!(message, Message::Canvas { .. }).then_some(())
    });
    let doc = a_doc(2, &[Pack::Charts]);
    fixture.event(&record.id, CanvasEvent::Doc(Box::new(doc)), cx);
    let asked = |cx: &mut TestAppContext| {
        fixture.hears(cx, |message| match message {
            Message::EnsureWebBundle { app } => Some(app),
            _ => None,
        })
    };
    assert_eq!(asked(cx), ["canvas-core", "canvas-charts"]);
    fixture.pack(Pack::Core, cx);
    assert!(fixture.tab(&key, cx, |tab| tab.session.is_none()));
    fixture.pack(Pack::Charts, cx);
    assert!(fixture.tab(&key, cx, |tab| tab.session.is_some() && !tab.live()));
    // This build has no embedded browser on Linux, so the page opens in the external one.
    if !kubiq::ui::web_view::SUPPORTED {
        let url = fixture.tab(&key, cx, |tab| tab.session.as_ref().unwrap().url.clone());
        assert_eq!(cx.opened_url(), Some(url));
    }

    fixture.frame(&key, FromCanvas::Ready, cx);
    let sent = fixture.sent(&key, cx);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "open");
    assert_eq!(sent[0]["doc"]["revision"], 2);

    // A revision with one more pack waits for it. The same document again does nothing.
    let next = a_doc(3, &[Pack::Charts, Pack::ThreeD]);
    fixture.event(&record.id, CanvasEvent::Doc(Box::new(next.clone())), cx);
    assert_eq!(asked(cx), ["canvas-3d"]);
    // A comment in that time reaches the chrome with the document.
    let comment = CanvasComment {
        number: 1,
        anchor: Anchor::default(),
        thread: Vec::new(),
        resolved: false,
    };
    fixture.event(&record.id, CanvasEvent::Comments(vec![comment]), cx);
    fixture.pack(Pack::ThreeD, cx);
    fixture.event(&record.id, CanvasEvent::Doc(Box::new(next)), cx);
    let data = json!({"n": 9});
    let event = CanvasEvent::Data { revision: 3, data };
    fixture.event(&record.id, event, cx);
    let sent = fixture.sent(&key, cx);
    let kinds: Vec<_> = sent.iter().map(|frame| frame["type"].clone()).collect();
    assert_eq!(kinds, ["doc", "comments", "data"]);
    assert_eq!(sent[1]["comments"][0]["number"], 1);

    // The browser loaded the chrome again. It gets everything again, with the new data.
    fixture.frame(&key, FromCanvas::Ready, cx);
    let sent = fixture.sent(&key, cx);
    assert_eq!(sent[0]["type"], "open");
    assert_eq!(sent[0]["doc"]["data"]["n"], 9);
}

#[gpui::test]
fn a_pack_that_fails_leaves_the_tab_and_reload_tries_again(cx: &mut TestAppContext) {
    let (fixture, record, key) = Fixture::opened(cx);
    fixture.event(&record.id, CanvasEvent::Doc(Box::new(a_doc(2, &[]))), cx);
    let app = Pack::Core.app().to_string();
    let error = "No network.".to_string();
    fixture.send(Message::WebBundleFailed { app, error }, cx);
    assert!(fixture.tab(&key, cx, |tab| tab.session.is_none()));
    let asks = |message| matches!(message, Message::EnsureWebBundle { .. }).then_some(());
    fixture.hears(cx, asks);
    fixture.act(cx, |state, _, cx| state.reload_canvas(&key, cx));
    assert_eq!(fixture.hears(cx, asks).len(), 1);

    // An archive that cannot be read is a failure of the tab, and it says so.
    let app = Pack::Core.app().to_string();
    fixture.send(
        Message::WebBundleReady {
            app,
            version: "1".into(),
            path: "/nowhere".into(),
        },
        cx,
    );
    assert!(fixture.tab(&key, cx, |tab| tab.failed.is_some()
        && tab.session.is_none()));
}

#[gpui::test]
fn the_frames_of_the_page_keep_to_the_limits(cx: &mut TestAppContext) {
    let (fixture, _, key) = Fixture::live(cx);
    let event = |value: Value| FromCanvas::Event {
        revision: 2,
        name: "pick".into(),
        value,
    };
    fixture.frame(&key, event("x".repeat(EVENT_BYTES_MAX + 1).into()), cx);
    let text = "x".repeat(TEXT_BYTES_MAX + 1);
    fixture.frame(&key, FromCanvas::Reply { number: 1, text }, cx);
    // Nobody pressed Pin, and nobody asked for a look.
    let snapshot = Snapshot::Svg("<svg/>".into());
    fixture.frame(&key, FromCanvas::Snapshot { snapshot }, cx);
    let looked = Looked::default();
    fixture.frame(&key, FromCanvas::Looked { look: 4, looked }, cx);
    assert_eq!(fixture.requests(cx), []);
    assert!(fixture.tab(&key, cx, |tab| tab.notice.is_some()));

    fixture.frame(&key, event(json!({"id": 1})), cx);
    let anchor = Anchor {
        text: "y".repeat(5_000),
        ..Anchor::default()
    };
    let text = " Larger ".to_string();
    fixture.frame(&key, FromCanvas::Comment { anchor, text }, cx);
    let heard = fixture.requests(cx);
    assert!(matches!(&heard[0], CanvasRequest::PageEvent { name, .. } if name == "pick"));
    assert!(matches!(&heard[1], CanvasRequest::Comment { anchor, text }
        if anchor.text.len() == 200 && text == "Larger"));
    assert_eq!(heard.len(), 2);
}

#[gpui::test]
fn only_the_user_pins(cx: &mut TestAppContext) {
    let (fixture, _, key) = Fixture::live(cx);
    let snapshot = Snapshot::Svg("<svg/>".into());
    fixture.act(cx, |state, _, cx| state.pin_canvas(&key, cx));
    let frame = FromCanvas::Snapshot {
        snapshot: snapshot.clone(),
    };
    fixture.frame(&key, frame.clone(), cx);
    // The second picture has no click behind it.
    fixture.frame(&key, frame.clone(), cx);
    assert_eq!(fixture.requests(cx), [CanvasRequest::Pin { snapshot }]);

    // An error of the page does not cancel the click, and it says who wrote it.
    fixture.act(cx, |state, _, cx| state.pin_canvas(&key, cx));
    let message = "Sign in again".to_string();
    fixture.frame(&key, FromCanvas::Error { message, page: true }, cx);
    fixture.state.read_with(cx, |state, _| {
        let (_, text) = state.canvases.tabs[&key].notice.clone().unwrap();
        assert_eq!(text, "The page reports: Sign in again");
    });
    fixture.frame(&key, frame.clone(), cx);
    assert_eq!(fixture.requests(cx).len(), 1);

    // A picture that comes too late is not the user's any more.
    fixture.act(cx, |state, _, cx| state.pin_canvas(&key, cx));
    cx.executor().advance_clock(Duration::from_secs(11));
    fixture.frame(&key, frame, cx);
    assert_eq!(fixture.requests(cx), []);
}

#[gpui::test]
fn a_look_always_gets_one_answer(cx: &mut TestAppContext) {
    // No tab.
    let fixture = Fixture::open(cx);
    let record = a_record(1, 1);
    fixture.update(ConvUpdate::Canvas(Box::new(record.clone())), cx);
    fixture.event(&record.id, CanvasEvent::Look { look: 1 }, cx);
    let answers = |fixture: &Fixture, cx: &mut TestAppContext| -> Vec<(u64, bool)> {
        let heard = fixture.requests(cx).into_iter();
        heard
            .filter_map(|request| match request {
                CanvasRequest::Looked { look, result } => Some((look, result.is_ok())),
                _ => None,
            })
            .collect()
    };
    assert_eq!(answers(&fixture, cx), [(1, false)]);

    // A tab with no page.
    let (agent, id) = (fixture.agent, record.id.clone());
    fixture.act(cx, |state, _, cx| state.open_canvas(agent, &id, cx));
    fixture.event(&record.id, CanvasEvent::Look { look: 2 }, cx);
    assert_eq!(answers(&fixture, cx), [(2, false)]);

    // A live page answers, or time runs out before the 15 seconds of the host.
    fixture.event(&id, CanvasEvent::Doc(Box::new(a_doc(1, &[]))), cx);
    fixture.pack(Pack::Core, cx);
    let key = panel_key(agent, &id);
    fixture.frame(&key, FromCanvas::Ready, cx);
    fixture.event(&id, CanvasEvent::Look { look: 3 }, cx);
    assert_eq!(answers(&fixture, cx), []);
    let looked = Looked::default();
    fixture.frame(&key, FromCanvas::Looked { look: 3, looked }, cx);
    assert_eq!(answers(&fixture, cx), [(3, true)]);
    fixture.event(&id, CanvasEvent::Look { look: 4 }, cx);
    cx.executor().advance_clock(Duration::from_millis(14_500));
    assert_eq!(answers(&fixture, cx), [(4, false)]);

    // A page that hangs.
    fixture.event(&id, CanvasEvent::Look { look: 5 }, cx);
    fixture.frame(&key, FromCanvas::Hung, cx);
    fixture.event(&id, CanvasEvent::Look { look: 6 }, cx);
    assert_eq!(answers(&fixture, cx), [(5, false), (6, false)]);
}

#[gpui::test]
fn a_page_that_hangs_gets_a_new_session(cx: &mut TestAppContext) {
    let (fixture, _, key) = Fixture::live(cx);
    let token = |cx: &mut TestAppContext| {
        fixture.tab(&key, cx, |tab| tab.session.as_ref().unwrap().token.clone())
    };
    let first = token(cx);
    fixture.frame(&key, FromCanvas::Hung, cx);
    fixture.frame(&key, FromCanvas::Awake, cx);
    fixture.act(cx, |state, _, cx| state.reload_canvas(&key, cx));
    assert_eq!(token(cx), first);
    fixture.frame(&key, FromCanvas::Hung, cx);
    fixture.act(cx, |state, _, cx| state.reload_canvas(&key, cx));
    assert_ne!(token(cx), first);
    assert!(!fixture.tab(&key, cx, |tab| tab.hung));
}

#[gpui::test]
fn the_toolbar_and_the_prompt_line_ask_the_host(cx: &mut TestAppContext) {
    let (fixture, _, key) = Fixture::live(cx);
    let input = fixture.tab(&key, cx, |tab| tab.prompt.as_ref().unwrap().input.clone());
    fixture.act(cx, |state, window, cx| {
        state.step_canvas(&key, -1);
        state.step_canvas(&key, 1);
        // An empty line asks nothing.
        state.send_canvas_prompt(&key, window, cx);
        input.update(cx, |input, cx| input.set_value(" Bigger ", window, cx));
        state.send_canvas_prompt(&key, window, cx);
        state.canvas_action(&key, CanvasRequest::Save, cx);
        assert_eq!(input.read(cx).value(), "");
    });
    let text = "Bigger".to_string();
    assert_eq!(
        fixture.requests(cx),
        [
            CanvasRequest::ShowRevision { number: 1 },
            CanvasRequest::ShowRevision { number: 3 },
            CanvasRequest::Prompt { text },
            CanvasRequest::Save,
        ]
    );
}
