//! Agents' figures, from the bus to the card: where a figure stands in a transcript, what an
//! update of one does, what the window answers when the host asks it to draw, and the questions a
//! figure puts into the composer.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, WindowHandle, px, size};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::conversation::{ConvBlock, Conversation};
use kubiq::state::figures::{Export, Home, Menu, MenuAct, Picture, Shared};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::conversation::{
    ConvContent, ConvUpdate, Subagent, ToolCallPatch, ToolCallRecord, ToolKind, ToolStatus,
};
use kubiq_proto::figure::{
    Drawn, FigureBlock, FigureId, FigureRecord, FigureRenderAsk, FigureRendered, FigureState,
    Format, NodeMeta, PREVIEW_MAX_DIMENSION,
};
use kubiq_proto::ids::{BrowserReqId, ProjectId, SessionId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::work::{Activity, AgentId, WorkAgent, WorkSession};
use serde_json::json;

struct Fixture {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    host: bus::HostEnd,
    project: ProjectId,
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
            project,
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

    fn read<T>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Conversation) -> T) -> T {
        self.state.read_with(cx, |state, cx| {
            read(state.conversation(self.agent, cx).unwrap())
        })
    }

    /// The transcript on screen, one word for each block.
    fn seen(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.read(cx, |conversation| {
            conversation
                .visible_blocks()
                .iter()
                .map(|ix| word(&conversation.blocks[*ix]))
                .collect()
        })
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

fn word(block: &ConvBlock) -> String {
    match block {
        ConvBlock::User { text, .. } => format!("user {text}"),
        ConvBlock::Agent { body, .. } => format!("says {body}"),
        ConvBlock::Tool { call, .. } => format!("call {}", call.id),
        ConvBlock::Figure(block) => format!("figure {}", block.figure.title),
        ConvBlock::Canvas(record) => format!("canvas {}", record.title),
        ConvBlock::Thought { .. } => "thought".into(),
        ConvBlock::Compacted => "compacted".into(),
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

fn delegate(id: &str) -> Subagent {
    Subagent {
        id: id.into(),
        kind: Some("reviewer".into()),
        model: None,
        thinking: None,
    }
}

fn call(id: &str, kind: ToolKind, subagent: Option<Subagent>) -> ConvUpdate {
    ConvUpdate::ToolCall(ToolCallRecord {
        id: id.into(),
        title: id.into(),
        kind,
        status: ToolStatus::Completed,
        content: Vec::new(),
        locations: Vec::new(),
        subagent,
    })
}

fn says(text: &str, message: &str) -> ConvUpdate {
    ConvUpdate::AgentChunk {
        content: ConvContent::Text(text.into()),
        message_id: Some(message.into()),
        subagent: None,
        at: None,
    }
}

fn graph() -> Drawn {
    let source = json!({
        "nodes": {
            "ui": {"label": "Interface", "path": "crates/kubiq"},
            "host": {"label": "Coordinator", "note": "One run loop."}
        },
        "edges": ["ui -> host"],
        "steps": ["ui", "host"]
    });
    kubiq_figure::draw(Format::Graph, &source, &Default::default()).expect("the graph draws")
}

fn figure(title: &str, state: FigureState, revisions: Vec<Drawn>) -> FigureRecord {
    FigureRecord {
        id: FigureId::generate(),
        title: title.into(),
        state,
        revisions,
        brief: None,
        model: None,
        dropped: 0,
        saves: 0,
    }
}

/// A figure with one revision, as the window holds it.
fn alone(drawn: Drawn) -> Shared {
    figure("T", FigureState::Ready, vec![drawn]).into()
}

/// Ask for a picture as a frame does, and give what came out.
fn read(fixture: &Fixture, held: &Shared, cx: &mut TestAppContext) -> Picture {
    let ask = held.clone();
    fixture.act(cx, move |state, _, cx| {
        state.figure_picture(&ask, 0);
        cx.notify()
    });
    let state = &fixture.state;
    state.read_with(cx, |state, _| state.figure_picture_peek(held, 0))
}

fn placed(figure: &FigureRecord, call: Option<&str>, by: Option<Subagent>) -> ConvUpdate {
    ConvUpdate::Figure(Box::new(FigureBlock {
        figure: figure.clone(),
        tool_call: call.map(str::to_string),
        subagent: by,
    }))
}

/// A figure stands after its own call, in order, and the calls after it still take their updates.
#[gpui::test]
fn a_figure_stands_after_its_call_and_moves_no_index(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.update(call("draw", ToolKind::Other, None), cx);
    fixture.update(call("read", ToolKind::Read, None), cx);
    fixture.update(says("Do", "m1"), cx);
    let first = figure("one", FigureState::Ready, vec![graph()]);
    let second = figure("two", FigureState::Drawing, Vec::new());
    fixture.update(placed(&first, Some("draw"), None), cx);
    fixture.update(placed(&second, Some("draw"), None), cx);
    fixture.update(says("ne", "m1"), cx);
    fixture.update(
        ConvUpdate::ToolCallUpdate(ToolCallPatch {
            id: "read".into(),
            status: Some(ToolStatus::Completed),
            ..Default::default()
        }),
        cx,
    );
    let expected = [
        "call draw",
        "figure one",
        "figure two",
        "call read",
        "says Done",
    ];
    assert_eq!(fixture.seen(cx), expected);
    let status = fixture.read(cx, |conversation| {
        let at = conversation.tool_block_index("read").unwrap();
        match &conversation.blocks[at] {
            ConvBlock::Tool { call, .. } => call.status,
            other => panic!("the index points at {}", word(other)),
        }
    });
    assert_eq!(status, ToolStatus::Completed);
}

/// The same id replaces the figure where it stands. `FigureChanged` does so too, with no sequence.
#[gpui::test]
fn the_same_id_replaces_the_figure_in_place(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut held = figure("one", FigureState::Drawing, Vec::new());
    fixture.update(placed(&held, None, None), cx);
    fixture.update(says("After.", "m1"), cx);
    held.title = "one, again".into();
    held.revisions = vec![graph()];
    held.state = FigureState::Ready;
    fixture.update(placed(&held, None, None), cx);
    assert_eq!(fixture.seen(cx), ["figure one, again", "says After."]);

    // The conversation's own stream read the figure before the change, and it arrives after it.
    let older = held.clone();
    held.revisions.push(graph());
    held.saves = 1;
    fixture.send(
        Message::FigureChanged {
            agent_id: fixture.agent,
            figure: Box::new(held.clone()),
        },
        cx,
    );
    fixture.update(placed(&older, None, None), cx);
    fixture.send(
        Message::FigureChanged {
            agent_id: fixture.agent,
            figure: Box::new(older),
        },
        cx,
    );
    let revisions = fixture.read(cx, |conversation| {
        conversation
            .figure(&held.id)
            .unwrap()
            .figure
            .revisions
            .len()
    });
    assert_eq!(revisions, 2);
}

/// A subagent's figure shows in its own transcript, and in the main one at the call that spawned
/// it, where the reader looks.
#[gpui::test]
fn a_subagent_figure_shows_in_both_transcripts(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    fixture.update(call("task", ToolKind::Delegate, None), cx);
    fixture.update(call("inner", ToolKind::Other, Some(delegate("task"))), cx);
    fixture.update(says("Meanwhile.", "m1"), cx);
    let held = figure("theirs", FigureState::Ready, vec![graph()]);
    fixture.update(placed(&held, Some("inner"), Some(delegate("task"))), cx);
    assert_eq!(
        fixture.seen(cx),
        ["call task", "figure theirs", "says Meanwhile."]
    );
    let agent = fixture.agent;
    fixture.act(cx, |state, _, cx| {
        state.view_conversation_agent(agent, Some("task".into()), cx)
    });
    assert_eq!(fixture.seen(cx), ["call inner", "figure theirs"]);
}

/// The example in the help of a format.
fn example(format: Format) -> Drawn {
    let help = kubiq_figure::help(format);
    let (_, rest) = help.split_once("## Example").expect("an example");
    let (_, rest) = rest.split_once("```").expect("a fence");
    let (language, rest) = rest.split_once('\n').unwrap();
    let source = rest.split("```").next().unwrap();
    let source = match language {
        "json" => serde_json::from_str(source).expect("the example is JSON"),
        _ => serde_json::Value::String(source.into()),
    };
    kubiq_figure::draw(format, &source, &Default::default()).expect("the example draws")
}

/// The window draws the help example of each format that is not a node diagram of its own, in the
/// card, the dialog and the tab.
#[gpui::test]
fn blocks_and_drawings_show_in_the_card_the_dialog_and_the_tab(cx: &mut TestAppContext) {
    for format in [
        Format::Blocks,
        Format::Excalidraw,
        Format::Drawio,
        Format::Archify,
    ] {
        let fixture = Fixture::open(cx);
        let agent = fixture.agent;
        fixture.act(cx, |state, _, cx| {
            state.set_rail_mode(RailMode::AGENTS, cx);
            state.reveal_agent(agent, cx);
        });
        let held = figure(format.id(), FigureState::Ready, vec![example(format)]);
        fixture.update(placed(&held, None, None), cx);
        let selector: &'static str =
            Box::leak(format!("figure-picture-{}", held.id).into_boxed_str());
        let mut window = VisualTestContext::from_window(fixture.window.into(), cx);
        window.simulate_resize(size(px(1200.), px(1000.)));
        window.run_until_parked();
        let picture = window.debug_bounds(selector).expect("the picture is drawn");
        assert!(
            picture.size.height > px(40.) && picture.size.height <= px(420.),
            "{format:?}: {picture:?}"
        );
        let record = held.clone();
        fixture.act(cx, move |state, _, cx| {
            state.open_figure(Home::Agent(agent), record, 0, None, cx)
        });
        fixture.state.read_with(cx, |state, _| {
            assert!(state.figure_dialog().is_some(), "{format:?}: no dialog")
        });
        fixture.act(cx, |state, _, cx| state.close_image_zoom(cx));
        fixture.send(
            Message::FigureShow {
                project_id: fixture.project,
                figure: Box::new(held),
            },
            cx,
        );
    }
}

/// A figure shorter than its source is long: the card stops at its height limit and says so.
#[gpui::test]
fn long_blocks_are_cut_at_the_height_of_a_card(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let rows: Vec<_> = (0..60)
        .map(|n| json!({"name": format!("Row {n}")}))
        .collect();
    let source = json!({
        "components": [
            {"id": "root", "component": "List", "children": {"path": "/rows", "componentId": "row"}},
            {"id": "row", "component": "Text", "text": {"path": "name"}}
        ],
        "dataModel": {"rows": rows}
    });
    let drawn = kubiq_figure::draw(Format::Blocks, &source, &Default::default()).unwrap();
    let held = figure("rows", FigureState::Ready, vec![drawn]);
    fixture.update(placed(&held, None, None), cx);
    let agent = fixture.agent;
    fixture.act(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.reveal_agent(agent, cx);
    });
    let selector: &'static str = Box::leak(format!("figure-picture-{}", held.id).into_boxed_str());
    let mut window = VisualTestContext::from_window(fixture.window.into(), cx);
    window.simulate_resize(size(px(1200.), px(1000.)));
    window.run_until_parked();
    let picture = window.debug_bounds(selector).expect("the picture is drawn");
    assert_eq!(picture.size.height, px(420.));
    fixture.state.read_with(cx, |state, _| {
        assert!(!state.figures.cut.borrow().is_empty());
    });
}

/// The host and the window hold one list of icons.
#[test]
fn each_icon_of_blocks_has_a_glyph() {
    for name in kubiq_figure::blocks::ICONS {
        assert!(kubiq::ui::a2ui::icon_for(name).is_some(), "{name}");
    }
}

/// A figure of an old or a hostile host gets the same checks in the window.
#[gpui::test]
fn the_window_refuses_blocks_that_act(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let source = r#"{"components": [{"id": "root", "component": "Button", "child": "t", "action": {"event": {"name": "go"}}}, {"id": "t", "component": "Text", "text": "Go"}]}"#;
    let held = alone(Drawn::source_only(Format::Blocks, source.into()));
    let picture = read(&fixture, &held, cx);
    assert!(matches!(picture, Picture::Refused(_)));
}

/// Colours that pass during a drag are never drawn, and an open modal takes the last ones.
#[gpui::test]
fn a_colour_drag_draws_once_and_the_open_modal_follows(cx: &mut TestAppContext) {
    use kubiq::app::DiagramEntry;
    use kubiq::state::ImageZoom;
    use kubiq::state::diagrams::COLOURS_REST;
    use kubiq::theme::{AccentId, ThemeId};

    const SOURCE: &str = "flowchart LR\n  A --> B";
    let fixture = Fixture::open(cx);
    cx.executor().allow_parking();
    let ready = |cx: &mut TestAppContext| {
        for _ in 0..200 {
            fixture.act(cx, |state, _, cx| {
                state.diagram(SOURCE);
                cx.notify()
            });
            let entry = fixture
                .state
                .read_with(cx, |state, _| state.diagram_peek(SOURCE));
            if let Some(DiagramEntry::Ready(picture)) = entry {
                return picture;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no picture");
    };
    let dark = ready(cx);
    let picture = dark.clone();
    fixture.act(cx, move |state, _, cx| {
        state.open_image_zoom(ImageZoom::diagram(SOURCE, &picture), cx)
    });
    let shown = |cx: &mut TestAppContext| {
        fixture.state.read_with(cx, |state, _| {
            let zoom = state.workbench.image_zoom.as_ref().expect("the modal");
            zoom.as_image().expect("an image").id()
        })
    };

    // Many colours, each on screen for less than the rest time.
    for accent in AccentId::all().skip(1).take(3) {
        fixture.act(cx, move |state, _, cx| state.set_accent(Some(accent), cx));
        cx.executor().advance_clock(COLOURS_REST / 2);
        cx.run_until_parked();
        assert_eq!(shown(cx), dark.image.id(), "it drew a colour that passes");
    }
    fixture.act(cx, |state, _, cx| state.set_palette(ThemeId::LIGHT, cx));
    cx.executor().advance_clock(COLOURS_REST * 2);
    for _ in 0..200 {
        cx.run_until_parked();
        if shown(cx) != dark.image.id() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let light = ready(cx);
    assert_ne!(light.image.id(), dark.image.id());
    assert_eq!(shown(cx), light.image.id());
}

/// A page is drawn in the tokens of the theme on screen, before and after a change of theme. A page
/// that the check refuses says why, and says it still while the new colours wait.
#[cfg(feature = "html-figures")]
#[gpui::test]
fn an_html_figure_follows_the_theme(cx: &mut TestAppContext) {
    use kubiq::state::diagrams::{COLOURS_REST, DiagramColours};
    use kubiq::theme::ThemeId;

    let fixture = Fixture::open(cx);
    cx.executor().allow_parking();
    let page = "<p style=\"background:var(--bg);border:1px solid var(--accent)\">x</p>";
    let page = alone(Drawn::source_only(Format::Html, page.into()));
    let refused = alone(Drawn::source_only(
        Format::Html,
        "<script>1</script>".into(),
    ));
    let mut before = None;
    for theme in [ThemeId::DARK, ThemeId::LIGHT, ThemeId::DARK] {
        fixture.act(cx, move |state, _, cx| state.set_palette(theme, cx));
        let colours = fixture
            .state
            .read_with(cx, |_, _| DiagramColours::current());
        let first = before.is_none();
        assert_ne!(before.replace(colours.ground), Some(colours.ground));
        let token = |colour: u32| format!("#{colour:06x}");
        let mut waits = 0;
        loop {
            let (page, refused) = (page.clone(), refused.clone());
            let (picture, error) = fixture.state.update(cx, |state, cx| {
                cx.notify();
                (
                    state.figure_picture(&page, 0),
                    state.figure_picture(&refused, 0),
                )
            });
            let current = match &picture {
                Picture::Image(image) => {
                    let svg = String::from_utf8(image.image.bytes.clone()).unwrap();
                    svg.contains(&token(colours.ground)) && svg.contains(&token(colours.accent))
                }
                _ => false,
            };
            let said = matches!(&error, Picture::Refused(reason) if reason.contains("script"));
            assert!(said || first, "the error went away with the theme");
            if current && said {
                break;
            }
            waits += 1;
            assert!(waits < 400, "no picture in the colours of the theme");
            cx.executor().advance_clock(COLOURS_REST);
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

/// Three calls of one kind fold into one row. A figure between them is never in the fold.
#[gpui::test]
fn a_figure_is_drawn_and_never_folds(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    for id in ["a", "b", "c"] {
        fixture.update(call(id, ToolKind::Read, None), cx);
    }
    let held = figure("between", FigureState::Ready, vec![graph()]);
    fixture.update(placed(&held, Some("c"), None), cx);
    for id in ["d", "e", "f"] {
        fixture.update(call(id, ToolKind::Read, None), cx);
    }
    let agent = fixture.agent;
    fixture.act(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.reveal_agent(agent, cx);
    });
    let mut window = VisualTestContext::from_window(fixture.window.into(), cx);
    window.simulate_resize(size(px(1200.), px(1000.)));
    window.run_until_parked();
    let selector: &'static str = Box::leak(format!("figure-{}", held.id).into_boxed_str());
    let picture: &'static str = Box::leak(format!("figure-picture-{}", held.id).into_boxed_str());
    let card = window.debug_bounds(selector).expect("the card is drawn");
    let picture = window.debug_bounds(picture).expect("the picture is drawn");
    assert!(picture.size.height > px(40.) && picture.size.height <= px(420.));
    assert!(picture.size.width <= card.size.width);
    for run in ["tool-group-a-3-calls", "tool-group-d-3-calls"] {
        assert!(window.debug_bounds(run).is_some(), "{run} is not folded");
    }

    // A click on the empty ground opens the dialog on the latest revision.
    window.simulate_click(
        picture.origin + gpui::point(px(3.), px(3.)),
        Default::default(),
    );
    fixture.state.read_with(cx, |state, _| {
        let dialog = state.figure_dialog().expect("the dialog is up");
        assert_eq!((&dialog.record.id, dialog.revision), (&held.id, 0));
    });
}

/// The dialog lights one step at a time, and *Ask about this* sends nothing.
#[gpui::test]
fn the_dialog_steps_and_asks(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let held = figure("the flow", FigureState::Ready, vec![graph()]);
    fixture.update(placed(&held, None, None), cx);
    let agent = fixture.agent;
    fixture.act(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.reveal_agent(agent, cx);
    });
    let record = held.clone();
    fixture.act(cx, move |state, _, cx| {
        state.open_figure(Home::Agent(agent), record, 0, Some("host".into()), cx);
        state.step_figure(true, cx);
    });
    fixture.act(cx, |state, window, cx| {
        assert_eq!(state.figure_dialog().unwrap().step, Some(0));
        state.ask_about_figure(window, cx);
    });
    let draft = fixture.read(cx, |conversation| conversation.draft.clone());
    assert!(draft.contains(held.id.as_str()), "{draft}");
    assert!(draft.contains("\"Coordinator\" (host)"), "{draft}");
    fixture
        .state
        .read_with(cx, |state, _| assert!(state.figure_dialog().is_none()));
    let sent = fixture.hears(cx, |message| {
        matches!(message, Message::PromptAgent { .. }).then_some(())
    });
    assert!(sent.is_empty(), "the question went out on its own");
}

/// *Save to project* asks for a path and writes there, and never over a file that exists.
#[gpui::test]
fn a_source_is_saved_at_the_path_the_user_confirms(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let agent = fixture.agent;
    let drawn = Drawn::source_only(Format::Mermaid, "flowchart LR".into());
    fixture.act(cx, move |state, window, cx| {
        let menu = Menu {
            act: MenuAct::Save,
            at: (0., 0.),
            title: "The flow".into(),
            home: Home::Agent(agent),
            drawn: drawn.into(),
            pictured: false,
        };
        state.open_figure_menu(menu, cx);
        state.pick_figure_menu(Export::Source, window, cx);
        state.confirm_file_dialog(window, cx);
    });
    let written = fixture.hears(cx, |message| match message {
        Message::WriteProjectFile {
            rel_path,
            bytes,
            overwrite,
            ..
        } => Some((rel_path, bytes, overwrite)),
        _ => None,
    });
    let expected = ("the-flow.mmd".to_string(), b"flowchart LR".to_vec(), false);
    assert_eq!(written, [expected]);
}

fn render(
    fixture: &Fixture,
    drawn: Drawn,
    cx: &mut TestAppContext,
) -> Result<FigureRendered, String> {
    let asked = BrowserReqId::generate();
    fixture.send(
        Message::FigureRender {
            project_id: fixture.project,
            req_id: asked,
            ask: Box::new(FigureRenderAsk {
                title: "T".into(),
                drawn,
                picture: true,
            }),
        },
        cx,
    );
    let mut answers = fixture.hears(cx, |message| match message {
        Message::FigureRendered { req_id, result, .. } => {
            assert_eq!(req_id, asked);
            Some(result)
        }
        _ => None,
    });
    assert_eq!(answers.len(), 1, "one answer for one ask");
    answers.remove(0).map(|rendered| *rendered)
}

/// The host asks the window to draw what only the window can. Each ask has one answer.
#[gpui::test]
fn a_render_ask_is_answered_once(cx: &mut TestAppContext) {
    use base64::Engine as _;

    let fixture = Fixture::open(cx);
    cx.executor().allow_parking();
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 3000 600"><rect width="3000" height="600" fill="#888"/></svg>"##;
    for drawn in [
        Drawn::source_only(Format::Mermaid, "flowchart LR\n  A --> B".into()),
        Drawn::source_only(Format::Svg, svg.into()),
        example(Format::Excalidraw),
        example(Format::Drawio),
        example(Format::Html),
        graph(),
    ] {
        let format = drawn.format;
        let rendered = render(&fixture, drawn, cx).expect("it draws");
        assert!(rendered.width > 0.0 && rendered.height > 0.0, "{format:?}");
        let png = base64::engine::general_purpose::STANDARD
            .decode(rendered.png_base64.expect("the picture was asked for"))
            .unwrap();
        let picture = image::load_from_memory(&png).unwrap();
        let longest = picture.width().max(picture.height());
        assert!(
            longest <= PREVIEW_MAX_DIMENSION + 1,
            "{format:?}: {longest}"
        );
    }
    for (format, source) in [
        (Format::Mermaid, "flowchart LR\n  A[Open --> B"),
        (Format::Svg, "<svg><script/></svg>"),
        (Format::Blocks, "{}"),
        (Format::Drawio, "<mxGraphModel>"),
        (Format::Html, "<p onclick='x()'>hello</p>"),
    ] {
        let refused = render(&fixture, Drawn::source_only(format, source.into()), cx);
        assert!(!refused.unwrap_err().is_empty(), "{format:?}");
    }
}

/// An agent in a terminal pane has no transcript, so its figure opens a tab.
#[gpui::test]
fn a_shown_figure_opens_a_tab(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut drawn = graph();
    drawn.nodes.insert("extra".into(), NodeMeta::default());
    let mut held = figure("from a pane", FigureState::Ready, vec![drawn]);
    for title in ["from a pane", "from a pane, again"] {
        held.title = title.into();
        fixture.send(
            Message::FigureShow {
                project_id: fixture.project,
                figure: Box::new(held.clone()),
            },
            cx,
        );
        let window = VisualTestContext::from_window(fixture.window.into(), cx);
        window.run_until_parked();
        fixture.state.read_with(cx, |state, cx| {
            let (_, shown) = &state.figures.shown[&held.id];
            assert_eq!(shown.title, title);
            let kind = kubiq::state::PanelKind::Extension(kubiq::app::figures::tab_key(&held.id));
            assert!(state.kind_on_screen(&kind, cx), "the tab is not on screen");
        });
    }
}

/// The window reads a source when a card draws it, and not before. Past the limit the oldest picture
/// goes, with the pixels that GPUI held for it.
#[gpui::test]
fn the_oldest_picture_goes_with_its_pixels(cx: &mut TestAppContext) {
    use kubiq::state::pictures::COUNT_MAX;

    let fixture = Fixture::open(cx);
    let svg = |n: usize| {
        let source = format!(
            r#"<svg viewBox="0 0 90 {}"><path d="M0 0h9"/></svg>"#,
            n + 1
        );
        Drawn::source_only(Format::Svg, source)
    };
    let mut held = figure("drawn", FigureState::Ready, vec![svg(0)]);
    let old: Shared = held.clone().into();
    fixture.update(placed(&held, None, None), cx);
    let peek = |cx: &mut TestAppContext| {
        let state = &fixture.state;
        state.read_with(cx, |state, _| state.figure_picture_peek(&old, 0))
    };
    assert!(matches!(peek(cx), Picture::Pending), "no card drew it");

    let agent = fixture.agent;
    fixture.act(cx, |state, _, cx| {
        state.set_rail_mode(RailMode::AGENTS, cx);
        state.reveal_agent(agent, cx);
    });
    let window = VisualTestContext::from_window(fixture.window.into(), cx);
    window.run_until_parked();
    let Picture::Image(picture) = peek(cx) else {
        panic!("the card drew no picture");
    };
    let has = |cx: &mut TestAppContext| {
        cx.read(|cx| gpui::ImageSource::Image(picture.image.clone()).is_asset_cached(cx))
    };
    assert!(has(cx), "GPUI holds the pixels of a picture on screen");

    // Another revision takes its place on the card, and other pictures fill the cache.
    held.revisions = vec![svg(1)];
    fixture.update(placed(&held, None, None), cx);
    fixture.act(cx, |state, _, cx| {
        for n in 0..COUNT_MAX + 2 {
            state.figure_picture(&alone(svg(n + 2)), 0);
        }
        cx.notify()
    });
    for _ in 0..3 {
        fixture.act(cx, |_, _, cx| cx.notify());
    }
    assert!(matches!(peek(cx), Picture::Pending), "the oldest one stays");
    assert!(!has(cx), "GPUI still holds its pixels");
    let current: Shared = held.into();
    fixture.state.read_with(cx, |state, _| {
        let picture = state.figure_picture_peek(&current, 0);
        assert!(matches!(picture, Picture::Image(_)), "it is on screen");
    });
}

/// A click before the picture is read opens the dialog when it is, and not after a close.
#[gpui::test]
fn the_dialog_opens_when_its_picture_is_read(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    cx.executor().allow_parking();
    let home = Home::Agent(fixture.agent);
    let svg = |size: u32| {
        let source = format!(r#"<svg viewBox="0 0 {size} 40"><rect width="9" height="9"/></svg>"#);
        figure("svg", FigureState::Ready, vec![Drawn::source_only(Format::Svg, source)])
    };
    for (size, close) in [(80, false), (90, true)] {
        let record = svg(size);
        fixture.state.update(cx, |state, cx| {
            state.close_image_zoom(cx);
            state.open_figure(home, record, 0, None, cx);
            assert!(state.figure_dialog().is_none(), "nothing has read it yet");
            if close {
                state.close_image_zoom(cx);
            }
        });
        for _ in 0..5 {
            fixture.act(cx, |_, _, cx| cx.notify());
        }
        fixture.state.read_with(cx, |state, _| {
            assert_eq!(state.figure_dialog().is_some(), !close);
        });
    }
}

/// A fork of an agent has figures with the same ids. Its redraw is not the dialog's.
#[gpui::test]
fn a_fork_does_not_change_the_open_dialog(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    let mut held = figure("the flow", FigureState::Ready, vec![graph()]);
    fixture.update(placed(&held, None, None), cx);
    let record = held.clone();
    let (agent, other) = (fixture.agent, AgentId::generate());
    held.title = "changed".into();
    held.revisions = vec![graph(), graph()];
    held.dropped = 1;
    for (home, title, revision) in [(other, "the flow", 1), (agent, "changed", 1)] {
        let record = record.clone();
        fixture.act(cx, move |state, _, cx| {
            state.open_figure(Home::Agent(home), record, 0, None, cx)
        });
        fixture.update(placed(&held, None, None), cx);
        fixture.state.read_with(cx, |state, _| {
            let dialog = state.figure_dialog().expect("the dialog stays open");
            assert_eq!(dialog.record.title, title);
            assert_eq!(dialog.record.number(dialog.revision), revision);
        });
    }
}

/// The time of one frame of a long transcript that does not change. Most of its pictures are not on
/// screen, so they must cost almost nothing. The bound is loose, because it is for a debug build.
#[gpui::test]
fn a_long_transcript_with_many_pictures_builds_a_frame_quickly(cx: &mut TestAppContext) {
    let fixture = Fixture::open(cx);
    cx.executor().allow_parking();
    let svg = |n: usize| {
        let shapes: String = (0..150)
            .map(|x| format!(r##"<rect x="{x}" y="{n}" width="9" height="9" fill="#888"/>"##))
            .collect();
        let source = format!(r#"<svg viewBox="0 0 600 300">{shapes}</svg>"#);
        let mut drawn = Drawn::source_only(Format::Svg, source);
        (drawn.width, drawn.height) = (600.0, 300.0);
        drawn
    };
    let agent = fixture.agent;
    let frame = |cx: &mut TestAppContext| {
        let started = std::time::Instant::now();
        fixture.act(cx, |state, _, cx| {
            state.set_rail_mode(RailMode::AGENTS, cx);
            state.reveal_agent(agent, cx);
        });
        started.elapsed()
    };
    let middle = |cx: &mut TestAppContext| {
        let mut times: Vec<Duration> = (0..15).map(|_| frame(cx)).collect();
        times.sort();
        times[7]
    };
    frame(cx);
    let empty = middle(cx);
    for n in 0..200 {
        if n % 4 == 0 {
            let text = format!("Text.\n\n```mermaid\nflowchart LR\n  a{n} --> b\n```\n");
            fixture.update(says(&text, &format!("m{n}")), cx);
        }
        let revisions = (0..5).map(|r| match n % 4 {
            0 => graph(),
            1 => Drawn::source_only(Format::Mermaid, format!("flowchart LR\n  a{n} --> b{r}")),
            _ => svg(n * 5 + r),
        });
        let held = figure("one of many", FigureState::Ready, revisions.collect());
        fixture.update(placed(&held, None, None), cx);
    }
    let first = frame(cx);
    for _ in 0..5 {
        frame(cx);
    }
    let long = middle(cx);
    println!("empty {empty:?}, first frames {first:?}, one frame {long:?}");
    assert!(long < Duration::from_millis(400), "{long:?}");
}
