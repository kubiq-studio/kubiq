//! The outputs of a notebook in a window: a table that sorts and filters, a chart and its tab, and
//! controls that talk to the kernel.

#[cfg(feature = "gpui-fast")]
extern crate gpui_fast as gpui;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::notebook::notebooks;
use kubiq::state::notebook_charts::panel_key;
use kubiq::state::{RailMode, WindowRegistry};
use kubiq::web_export::bridge::{FromWeb, PLOTLY_APP};
use kubiq_notebook::{CellKind, CellView, Output};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::files::{FileContents, FileVersion};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{KernelState, NotebookEvent, NotebookRequest, RunPolicy, WidgetChange};
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use serde_json::{Value, json};

const PATH: &str = "data.ipynb";
const FIGURE: &str = include_str!("../../kubiq-notebook/fixtures/figure.json");
const TABLE: &str = "<table><thead><tr><th></th><th>n</th><th>name</th></tr></thead><tbody>\
    <tr><th>0</th><td>10</td><td>kiwi</td></tr>\
    <tr><th>1</th><td>9</td><td>daddy</td></tr>\
    <tr><th>2</th><td>100</td><td>plum</td></tr></tbody></table>";

struct Fixture<'a> {
    state: Entity<AppState>,
    host: bus::HostEnd,
    project: ProjectId,
    cx: &'a mut VisualTestContext,
}

impl<'a> Fixture<'a> {
    /// A window on a notebook with one cell, which printed `outputs`.
    fn open(cx: &'a mut TestAppContext, outputs: Vec<Vec<(&str, &str)>>) -> Self {
        let snapshot = a_project();
        let project = snapshot.record.id;
        let (hub, host) = bus::hub();
        cx.update(|cx| {
            gpui_component::init(cx);
            kubiq::app::install_key_bindings(cx);
            kubiq::theme::set_mode(kubiq::app::boot_theme(), cx);
            BusHub::install(hub, cx);
            WindowRegistry::install(cx);
            cx.global_mut::<WindowRegistry>().apply(snapshot);
        });
        let held: Rc<RefCell<Option<Entity<AppState>>>> = Rc::default();
        let taken = held.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        let state = held.borrow_mut().take().expect("the window has its state");
        let mut it = Self {
            state,
            host,
            project,
            cx,
        };
        it.cx.simulate_resize(gpui::size(px(1400.), px(1000.)));
        it.state.update_in(it.cx, |state, _, cx| {
            state.set_rail_mode(RailMode::IDE, cx);
            state.select_file(PATH.to_string(), cx);
        });
        it.send(Message::ProjectFileContents {
            project_id: project,
            rel_path: PATH.into(),
            contents: FileContents {
                bytes: b"{}".to_vec(),
                len: 2,
                truncated: false,
                is_binary: false,
                version: Some(FileVersion {
                    len: 2,
                    modified: None,
                }),
            },
        });
        it.frame();
        let bundle = |bundle: Vec<(&str, &str)>| Output::Data {
            bundle: (bundle.into_iter())
                .map(|(mime, text)| (mime.to_string(), text.to_string()))
                .collect(),
            execute_result: false,
            execution_count: None,
        };
        let cell = CellView {
            id: "c1".into(),
            kind: CellKind::Code,
            source: "x".into(),
            execution_count: Some(1),
            outputs: outputs.into_iter().map(bundle).collect(),
            stale: false,
        };
        it.say(NotebookEvent::Snapshot {
            rev: 1,
            cells: vec![cell],
            dirty: false,
            can_undo: false,
            can_redo: false,
            kernel: KernelState::Idle,
            kernel_label: None,
            language: Some("python".into()),
            policy: RunPolicy::Ask,
            bound: None,
            auto_notify: false,
            pending_notify: 0,
        });
        it.frame();
        it
    }

    fn send(&mut self, message: Message) {
        self.host.send(To::Everyone, message);
        self.cx.run_until_parked();
    }

    fn say(&mut self, event: NotebookEvent) {
        self.send(Message::NotebookEvent {
            project_id: self.project,
            path: PATH.into(),
            event: Box::new(event),
        });
    }

    fn model(&mut self, id: &str, state: Value) {
        let state = state.to_string();
        self.say(NotebookEvent::Widget {
            widget: id.into(),
            change: WidgetChange::Open { state },
        });
    }

    fn frame(&mut self) {
        for _ in 0..3 {
            self.cx.update(|window, cx| window.draw(cx).clear(cx));
            self.cx.run_until_parked();
        }
    }

    /// Press the middle of the element with this selector, or `part` of the way along it.
    fn press_at(&mut self, selector: &'static str, part: f32) {
        self.frame();
        let bounds = self.cx.debug_bounds(selector);
        let bounds = bounds.unwrap_or_else(|| panic!("{selector} is drawn"));
        let at = point(bounds.left() + bounds.size.width * part, bounds.center().y);
        self.cx.simulate_click(at, Modifiers::none());
        self.frame();
    }

    fn press(&mut self, selector: &'static str) {
        self.press_at(selector, 0.5);
    }

    /// The rows that the grid shows, by the clipboard.
    fn rows(&mut self) -> Vec<String> {
        self.press("nb-table-copy");
        let item = self.cx.read_from_clipboard().expect("something is copied");
        let text = item.text().expect("it is text");
        text.lines().skip(1).map(str::to_string).collect()
    }

    /// Every request about the notebook that waits on the bus now.
    fn requests(&mut self) -> Vec<NotebookRequest> {
        self.cx.run_until_parked();
        let mut heard = Vec::new();
        while let Ok(event) = self.host.recv_timeout(Duration::from_millis(20)) {
            if let FromClient::Said { message, .. } = event
                && let Message::Notebook { request, .. } = message
            {
                heard.push(request);
            }
        }
        heard
    }
}

fn updates(requests: Vec<NotebookRequest>) -> Vec<(String, Value)> {
    let update = |request| match request {
        NotebookRequest::WidgetUpdate { widget, state } => {
            Some((widget, serde_json::from_str(&state).unwrap()))
        }
        _ => None,
    };
    requests.into_iter().filter_map(update).collect()
}

fn view(id: &str) -> String {
    json!({ "model_id": id, "version_major": 2 }).to_string()
}

const WIDGET: &str = "application/vnd.jupyter.widget-view+json";

#[gpui::test]
fn a_table_sorts_and_filters_and_its_letters_are_not_commands(cx: &mut TestAppContext) {
    let mut fx = Fixture::open(cx, vec![vec![("text/html", TABLE), ("text/plain", "df")]]);
    let first = ["0\t10\tkiwi", "1\t9\tdaddy", "2\t100\tplum"];
    assert_eq!(fx.rows(), first);
    fx.press("nb-table-th-1");
    assert_eq!(
        fx.rows(),
        [first[1], first[0], first[2]],
        "numbers, not text"
    );
    fx.press("nb-table-th-1");
    assert_eq!(fx.rows(), [first[2], first[0], first[1]]);

    // `d d` deletes a cell in command mode. In the filter it is two letters.
    fx.requests();
    fx.press("nb-table-filter");
    fx.cx.simulate_keystrokes("d a d d");
    fx.frame();
    assert_eq!(fx.rows(), [first[1]]);
    let heard = fx.requests();
    let edit = |r: &NotebookRequest| matches!(r, NotebookRequest::Edit { .. });
    assert!(!heard.iter().any(edit), "{heard:?}");
}

/// A large output is read once for each content. A frame compares the number of the content and
/// does not look at the output, so a text put in behind that number is not seen.
#[gpui::test]
fn a_frame_does_not_read_an_output_again(cx: &mut TestAppContext) {
    let mut fx = Fixture::open(cx, vec![vec![("text/html", TABLE)]]);
    let first = fx.rows();
    let key = (fx.project, PATH.to_string());
    let other = TABLE.replace("kiwi", "melon");
    let change = |fx: &mut Fixture, rev: u64| {
        let (key, other) = (key.clone(), other.clone());
        fx.cx.update(|_, cx| {
            let tab = notebooks(cx).tabs.get_mut(&key).unwrap();
            let held = Rc::make_mut(&mut tab.cells[0]);
            held.rev += rev;
            held.view.outputs = vec![Output::Data {
                bundle: vec![("text/html".into(), other)],
                execute_result: false,
                execution_count: None,
            }];
            tab.generation += 1;
        });
        fx.frame();
    };
    change(&mut fx, 0);
    assert_eq!(fx.rows(), first, "the same content, so nothing is read");
    change(&mut fx, 1);
    assert_eq!(fx.rows()[0], "0\t10\tmelon");
}

/// A button's handler reads the other controls: the last value typed or moved goes before the
/// click, also when it waits for its turn.
#[gpui::test]
fn the_last_value_goes_before_the_click(cx: &mut TestAppContext) {
    let go = view("go");
    let mut fx = Fixture::open(cx, vec![vec![(WIDGET, go.as_str())]]);
    fx.model(
        "go",
        json!({"_model_name": "ButtonModel", "description": "Go"}),
    );
    fx.model("text", json!({"_model_name": "TextModel", "value": ""}));
    fx.requests();
    let key = (fx.project, PATH.to_string());
    fx.state.update_in(fx.cx, |state, _, cx| {
        for text in ["a", "ab"] {
            let change = json!({ "value": text }).as_object().unwrap().clone();
            state.set_widget(&key, "text", change, cx);
        }
        state.press_widget(&key, "go", json!({ "event": "click" }), cx);
    });
    let heard = fx.requests();
    let update = |text: &str| NotebookRequest::WidgetUpdate {
        widget: "text".into(),
        state: json!({ "value": text }).to_string(),
    };
    let click = NotebookRequest::WidgetMessage {
        widget: "go".into(),
        content: json!({ "event": "click" }).to_string(),
    };
    assert_eq!(heard, [update("a"), update("ab"), click]);
}

#[gpui::test]
fn a_chart_opens_its_tab_and_sends_data_alone(cx: &mut TestAppContext) {
    let html = "<div><script>window.x = 1; Plotly.newPlot(\"a\", [{\"type\":\"bar\",\"y\":[1]}], \
        {\"title\":{\"text\":\"Mine\"}}, {\"plotlyServerURL\":\"https://example.com\"})</script></div>";
    let mut fx = Fixture::open(
        cx,
        vec![
            vec![("application/vnd.plotly.v1+json", FIGURE)],
            vec![("text/html", html)],
        ],
    );
    assert!(fx.cx.debug_bounds("nb-chart-c1-0").is_some());
    assert!(fx.cx.debug_bounds("nb-chart-c1-1").is_some());

    let key = (fx.project, PATH.to_string());
    let panel = panel_key(&key, "c1", 1);
    fx.press("nb-chart-c1-1-open");
    assert!(
        fx.cx.debug_bounds("chart-tab").is_some(),
        "the tab is on screen"
    );
    let figure = fx.state.read_with(fx.cx, |state, _| {
        let chart = &state.charts.tabs[&panel];
        assert!(chart.session.is_none(), "there is no library yet");
        chart.figure.json.clone()
    });
    assert!(!figure.contains("example.com") && !figure.contains("window.x"));

    // The library is not there: the tab says so, and a retry asks again.
    fx.send(Message::WebBundleFailed {
        app: PLOTLY_APP.into(),
        error: "No network.".into(),
    });
    fx.frame();
    fx.state
        .update_in(fx.cx, |state, _, cx| state.retry_chart(&panel, cx));
    let mut asked = 0;
    while let Ok(event) = fx.host.recv_timeout(Duration::from_millis(20)) {
        if let FromClient::Said { message, .. } = event
            && let Message::EnsureWebBundle { app } = message
        {
            assert_eq!(app, PLOTLY_APP);
            asked += 1;
        }
    }
    assert_eq!(asked, 2);

    // A page that fails leaves the sentence in the tab. The page cannot save or change anything.
    fx.state.update_in(fx.cx, |state, _, cx| {
        let document = "x".to_string();
        state.chart_frame(&panel, FromWeb::Save { document }, cx);
        let message = "It broke.".to_string();
        state.chart_frame(&panel, FromWeb::Error { message }, cx);
        assert_eq!(
            state.charts.tabs[&panel].failed.as_deref(),
            Some("It broke.")
        );
        let key = "w".to_string();
        state.chart_frame(&panel, FromWeb::Shortcut { key }, cx);
        assert!(state.charts.tabs.is_empty(), "the chord closes the tab");
    });
}

#[gpui::test]
fn controls_send_what_the_person_did(cx: &mut TestAppContext) {
    let box_view = view("box");
    let gone = view("gone");
    let mut fx = Fixture::open(
        cx,
        vec![
            vec![(WIDGET, box_view.as_str()), ("text/plain", "VBox()")],
            vec![(WIDGET, gone.as_str()), ("text/plain", "IntSlider()")],
        ],
    );
    fx.model(
        "go",
        json!({"_model_name": "ButtonModel", "description": "Go"}),
    );
    fx.model(
        "check",
        json!({"_model_name": "CheckboxModel", "value": false, "description": "On"}),
    );
    fx.model(
        "slide",
        json!({"_model_name": "IntSliderModel", "min": 0, "max": 10, "step": 1, "value": 0}),
    );
    fx.model("text", json!({"_model_name": "TextModel", "value": ""}));
    // The box holds itself too, which must not hang the window.
    fx.model(
        "box",
        json!({"_model_name": "VBoxModel", "children": [
            "IPY_MODEL_go", "IPY_MODEL_check", "IPY_MODEL_slide", "IPY_MODEL_text", "IPY_MODEL_box"
        ]}),
    );
    fx.requests();

    fx.press_at("nb-control-go", 0.02);
    let heard = fx.requests();
    let click = NotebookRequest::WidgetMessage {
        widget: "go".into(),
        content: json!({ "event": "click" }).to_string(),
    };
    assert!(heard.contains(&click), "{heard:?}");

    fx.press_at("nb-control-check", 0.01);
    assert_eq!(
        updates(fx.requests()),
        [("check".into(), json!({"value": true}))]
    );

    fx.press_at("nb-control-slide", 0.1);
    let moved = updates(fx.requests());
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert!(moved[0].1["value"].as_i64().unwrap() > 0, "{moved:?}");

    fx.press_at("nb-control-text", 0.1);
    fx.cx.simulate_keystrokes("d d enter");
    fx.cx.executor().advance_clock(Duration::from_millis(200));
    let heard = fx.requests();
    let edit = |r: &NotebookRequest| matches!(r, NotebookRequest::Edit { .. });
    assert!(!heard.iter().any(edit), "the letters are text: {heard:?}");
    let submit = NotebookRequest::WidgetMessage {
        widget: "text".into(),
        content: json!({ "event": "submit" }).to_string(),
    };
    assert!(heard.contains(&submit), "{heard:?}");
    let typed = updates(heard);
    assert!(
        typed.iter().any(|(_, change)| change["value"] == "d"),
        "{typed:?}"
    );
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
