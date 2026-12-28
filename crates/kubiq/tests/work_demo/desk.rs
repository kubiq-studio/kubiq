//! A window on a project with project providers, with the host end in the hand of the test.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use chrono::Utc;
use gpui::{AppContext as _, Entity, TestAppContext, WindowHandle};
use kubiq::app::{AppState, BusHub};
use kubiq::state::{RailMode, WindowRegistry};
use kubiq_proto::bus::{self, FromClient, To};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{ProjectHealth, ProjectRecord, ProjectSnapshot};
use kubiq_proto::providers::{ProvidersEvent, ProvidersRequest, Work};

use super::work_demo::Demo;

/// Long enough for a message to cross a channel in the same process.
const PATIENCE: Duration = Duration::from_millis(500);

/// A window on one project, with the host end kept so a test can both answer it and read what the
/// window said. Mirrors `new_pane`'s fixture.
pub struct Fixture {
    pub state: Entity<AppState>,
    window: WindowHandle<gpui_component::Root>,
    host: bus::HostEnd,
}

impl Fixture {
    pub fn open(cx: &mut TestAppContext) -> Self {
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
            gpui_component::Root::new(state, window, cx)
        });
        cx.run_until_parked();

        let state = held
            .borrow_mut()
            .take()
            .expect("the window built its state");
        Self {
            state,
            window,
            host,
        }
    }

    /// Run `f` against the window's own state, with a `Window` in hand.
    pub fn with<R>(
        &self,
        cx: &mut TestAppContext,
        f: impl FnOnce(&mut AppState, &mut gpui::Window, &mut gpui::Context<AppState>) -> R,
    ) -> R {
        let out = self
            .window
            .update(cx, |_, window, cx| {
                self.state.update(cx, |state, cx| f(state, window, cx))
            })
            .expect("the window is open");
        cx.run_until_parked();
        out
    }

    /// Everything the window has said so far, in order.
    pub fn said(&self) -> Vec<Message> {
        let mut said = Vec::new();
        while let Ok(event) = self.host.recv_timeout(PATIENCE) {
            if let FromClient::Said { message, .. } = event {
                said.push(message);
            }
        }
        said
    }
}

fn a_project() -> ProjectSnapshot {
    ProjectSnapshot {
        record: ProjectRecord {
            id: ProjectId::generate(),
            name: "kubiq".to_string(),
            path: "/tmp/kubiq".to_string(),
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
        workarea: "/tmp/kubiq-workarea".to_string(),
    }
}

impl Fixture {
    pub fn hear(&self, cx: &mut TestAppContext, message: Message) {
        self.host.send(To::Everyone, message);
        cx.executor().advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }

    pub fn project(&self, cx: &TestAppContext) -> ProjectId {
        self.state
            .read_with(cx, |state, _| state.providers.project)
            .expect("the window follows its project")
    }

    /// An event of the project on screen.
    pub fn event(&self, cx: &mut TestAppContext, event: ProvidersEvent) {
        let project_id = self.project(cx);
        self.hear(
            cx,
            Message::ProvidersEvent {
                project_id,
                event: Box::new(event),
            },
        );
    }

    /// Whether an element with this debug selector is on screen.
    pub fn drawn(&self, cx: &TestAppContext, selector: &'static str) -> bool {
        gpui::VisualTestContext::from_window(self.window.into(), cx)
            .debug_bounds(selector)
            .is_some()
    }

    /// Click the middle of the element with this debug selector.
    #[allow(dead_code)]
    pub fn click(&self, cx: &mut TestAppContext, selector: &'static str) {
        let mut cx = gpui::VisualTestContext::from_window(self.window.into(), cx);
        let bounds = cx.debug_bounds(selector).expect("the element is drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    /// The provider requests said since the last look.
    pub fn requests(&self) -> Vec<ProvidersRequest> {
        self.said()
            .into_iter()
            .filter_map(|message| match message {
                Message::Providers { request, .. } => Some(*request),
                _ => None,
            })
            .collect()
    }

    /// A window in the Tasks mode of a project with the providers of `demo`.
    pub fn at_work(cx: &mut TestAppContext, demo: &Demo) -> Self {
        let fx = Self::open(cx);
        fx.event(
            cx,
            ProvidersEvent::Config {
                rows: demo.rows.clone(),
                work: Work::default(),
                infos: demo.infos.clone(),
            },
        );
        fx.with(cx, |state, _, cx| state.set_rail_mode(RailMode::TASKS, cx));
        fx
    }

    pub fn read<R>(&self, cx: &TestAppContext, f: impl FnOnce(&AppState) -> R) -> R {
        self.state.read_with(cx, |state, _| f(state))
    }
}
