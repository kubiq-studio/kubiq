//! The notebook from the key to the kernel and back: the real window state, the real host and a
//! real Jupyter kernel. Ignored by default — it needs a Python with `ipykernel`, `ipywidgets`,
//! `pandas` and `plotly`:
//!
//! ```text
//! KUBIQ_TEST_PYTHON=/path/to/venv/bin/python cargo test -p kubiq-app --test notebook_kernel -- --ignored
//! ```

#![cfg(feature = "gpui-pre")]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use gpui_component::Root;
use kubiq::app::{AppState, BusHub};
use kubiq::state::notebook::{Key, Tab, notebooks};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_host::config::{ConfigRoot, RootSource};
use kubiq_host::coordinator;
use kubiq_host::projects::Projects;
use kubiq_host::settings::Settings;
use kubiq_host::store::memory::{
    MemoryPreferenceStore, MemoryProjectStore, MemorySettingsStore, MemoryTaskStore,
};
use kubiq_host::work::Work;
use kubiq_proto::bus;
use kubiq_proto::messages::Message;
use kubiq_proto::notebook::{KernelChoice, KernelState, NotebookRequest, Output, RunState};

const PATH: &str = "a.ipynb";
const SOURCES: [&str; 5] = [
    "print('before')",
    "import time\ntime.sleep(60)",
    "import pandas as pd\npd.DataFrame({'a': [1, 2], 'b': [3, 4]})",
    "import plotly.graph_objects as go, plotly.io as pio\npio.renderers.default = 'plotly_mimetype'\ngo.Figure(go.Bar(y=[1, 2]))",
    "from ipywidgets import interact\n@interact(x=(0, 10))\ndef f(x=3):\n    print('square', x * x)",
];

fn notebook() -> String {
    let cells: Vec<String> = SOURCES
        .iter()
        .enumerate()
        .map(|(i, source)| {
            format!(
                r#"{{"cell_type":"code","id":"c{i}","metadata":{{}},"execution_count":null,"outputs":[],"source":{source:?}}}"#
            )
        })
        .collect();
    format!(
        r#"{{"cells":[{}],"metadata":{{}},"nbformat":4,"nbformat_minor":5}}"#,
        cells.join(",")
    )
}

struct Bench {
    state: Entity<AppState>,
    window: WindowHandle<Root>,
    key: Key,
    file: PathBuf,
    _folders: [tempfile::TempDir; 2],
}

impl Bench {
    fn open(cx: &mut TestAppContext) -> Bench {
        cx.executor().allow_parking();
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
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join(PATH);
        std::fs::write(&file, notebook()).unwrap();
        let ui = hub.connect();
        ui.send(Message::AddProject {
            path: folder.path().to_string_lossy().into_owned(),
            name: Some("Alpha".into()),
            colour: None,
            custom_colour: None,
            storage: Default::default(),
            runs_on: None,
            temporary: false,
        });
        let end = Instant::now() + Duration::from_secs(20);
        let snapshot = loop {
            match ui.from_host().recv_deadline(end).expect("the project") {
                Message::ProjectAdded { project } => break project,
                _ => continue,
            }
        };
        let project = snapshot.record.id;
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
        let window = cx.add_window(move |window, cx| {
            let state = cx.new(|cx| AppState::for_project(Some(project), 'A', window, cx));
            *taken.borrow_mut() = Some(state.clone());
            Root::new(state, window, cx)
        });
        cx.run_until_parked();
        let state = held.borrow_mut().take().expect("the window's state");
        window
            .update(cx, |_, window, cx| {
                window.activate_window();
                state.update(cx, |state, cx| {
                    state.set_rail_mode(RailMode::IDE, cx);
                    state.select_file(PATH.to_string(), cx)
                });
            })
            .unwrap();
        let bench = Bench {
            state,
            window,
            key: (project, PATH.into()),
            file,
            _folders: [root, folder],
        };
        bench.until("the notebook", cx, |tab| tab.loaded);
        bench
    }

    /// Turn the window over until the notebook is as `done` says.
    #[track_caller]
    fn until(&self, what: &str, cx: &mut TestAppContext, done: impl Fn(&Tab) -> bool) {
        let end = Instant::now() + Duration::from_secs(40);
        loop {
            cx.executor().advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            let (ok, seen) = cx.update(|cx| match notebooks(cx).tabs.get(&self.key) {
                Some(tab) => {
                    let outputs: Vec<_> = tab.cells.iter().map(|c| &c.view.outputs).collect();
                    let seen = format!("{:?} {:?} {outputs:?}", tab.kernel, tab.notice);
                    (done(tab), seen)
                }
                None => (false, "no notebook".into()),
            });
            if ok {
                return;
            }
            assert!(Instant::now() < end, "no {what}: {seen}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&self, request: NotebookRequest, cx: &mut TestAppContext) {
        let key = self.key.clone();
        self.state
            .update(cx, |state, cx| state.notebook_request(&key, request, cx));
    }

    fn keys(&self, keys: &str, cx: &mut TestAppContext) {
        cx.simulate_keystrokes(self.window.into(), keys);
        cx.run_until_parked();
    }

    /// Select a cell and give the list the keyboard.
    fn select(&self, cell: &str, cx: &mut TestAppContext) {
        let at = (self.key.clone(), self.state.entity_id());
        let focus = cx.update(|cx| {
            let view = notebooks(cx).views.get_mut(&at).expect("the viewer drew");
            view.selected = Some(cell.into());
            view.focus.clone().expect("the list's focus")
        });
        self.window
            .update(cx, |_, window, cx| window.focus(&focus, cx))
            .unwrap();
        cx.run_until_parked();
    }
}

fn ended(tab: &Tab, cell: &str, state: RunState) -> bool {
    tab.active.is_empty() && tab.runs.get(cell).is_some_and(|ran| ran.state == state)
}

fn text(outputs: &[Output]) -> String {
    format!("{outputs:?}")
}

fn bundle_has(tab: &Tab, cell: usize, mime: &str) -> bool {
    text(&tab.cells[cell].view.outputs).contains(mime)
}

#[gpui::test]
#[ignore = "needs KUBIQ_TEST_PYTHON with ipykernel, ipywidgets, pandas and plotly"]
fn a_notebook_from_the_key_to_the_kernel(cx: &mut TestAppContext) {
    let Ok(python) = std::env::var("KUBIQ_TEST_PYTHON") else {
        panic!("set KUBIQ_TEST_PYTHON");
    };
    let bench = Bench::open(cx);
    let choice = KernelChoice::Interpreter(python);
    bench.send(NotebookRequest::StartKernel { choice }, cx);
    bench.until("kernel", cx, |tab| tab.kernel == KernelState::Idle);

    // Typed text runs, without a pause between the last letter and the run.
    bench.select("c0", cx);
    bench.keys("enter", cx);
    bench.keys("secondary-a", cx);
    cx.simulate_input(bench.window.into(), "print('typed', 6 * 7)");
    bench.keys("secondary-enter", cx);
    bench.until("typed run", cx, |tab| {
        ended(tab, "c0", RunState::Ok)
            && text(&tab.cells[0].view.outputs).contains("typed 42")
    });
    bench.keys("escape", cx);

    // An interrupt ends the run as stopped, not as an error.
    bench.select("c1", cx);
    bench.keys("secondary-enter", cx);
    bench.until("busy kernel", cx, |tab| {
        tab.kernel == KernelState::Busy && !tab.active.is_empty()
    });
    std::thread::sleep(Duration::from_millis(500));
    bench.keys("i i", cx);
    bench.until("stop", cx, |tab| ended(tab, "c1", RunState::Aborted));

    for cell in ["c2", "c3", "c4"] {
        bench.select(cell, cx);
        bench.keys("secondary-enter", cx);
        bench.until(cell, cx, |tab| ended(tab, cell, RunState::Ok));
    }
    bench.until("table, chart and slider", cx, |tab| {
        bundle_has(tab, 2, "text/html")
            && bundle_has(tab, 3, "application/vnd.plotly.v1+json")
            && bundle_has(tab, 4, "widget-view+json")
            && tab
                .widgets
                .models
                .values()
                .any(|m| text(&m.outputs).contains("square 9"))
    });

    // The slider moves while no cell runs, and the function runs again.
    let slider = cx.update(|cx| {
        let tab = &notebooks(cx).tabs[&bench.key];
        let models = &tab.widgets.models;
        let found = models.iter().find(|(_, m)| {
            m.state.get("_model_name").and_then(|v| v.as_str()) == Some("IntSliderModel")
        });
        found.expect("a slider").0.clone()
    });
    let change = serde_json::json!({ "value": 7 });
    bench.state.update(cx, |state, cx| {
        let change = change.as_object().unwrap().clone();
        state.set_widget(&bench.key, &slider, change, cx)
    });
    bench.until("new square", cx, |tab| {
        let mut models = tab.widgets.models.values();
        models.any(|m| text(&m.outputs).contains("square 49"))
    });

    // A save does not take away what somebody else wrote.
    let outside = notebook().replace("before", "outside");
    std::fs::write(&bench.file, &outside).unwrap();
    bench.keys("secondary-s", cx);
    bench.until("conflict", cx, |tab| tab.conflict);
    assert_eq!(std::fs::read_to_string(&bench.file).unwrap(), outside);
    bench.send(NotebookRequest::Reload, cx);
    bench.until("reload", cx, |tab| {
        !tab.conflict && tab.cells[0].view.source.contains("outside")
    });

    bench.send(NotebookRequest::Shutdown, cx);
    bench.until("end", cx, |tab| tab.kernel == KernelState::Off);
}
