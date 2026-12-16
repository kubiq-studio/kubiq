//! The test family on the window's side: asking a project's tests, applying what the host says,
//! and the explorer's own gestures (`state::tests`, `ui::tests`).

use gpui::{Context, Window};
use kubiq_proto::ids::{ProjectId, TestRunId};
use kubiq_proto::messages::Message;
use kubiq_proto::tests::{RunTarget, Selector, TestOrigin, TestsEvent, TestsRequest};

use super::AppState;
use crate::state::PanelKind;
use crate::state::tests::{NodeKey, ProjectTests};
use crate::ui::dock;

impl AppState {
    /// Ask the host something about a project's tests.
    pub fn tests_send(&self, project_id: ProjectId, request: TestsRequest) {
        self.bus.send(Message::Tests {
            project_id,
            request,
        });
    }

    /// Ask for the configuration, every tree and the last results. Once per project unless
    /// `again`: a panel draw calls it, and the answers keep the state current after that.
    pub fn tests_load(&self, project_id: ProjectId, again: bool) {
        if !again && !self.tests.asked.borrow_mut().insert(project_id) {
            return;
        }
        self.tests_send(project_id, TestsRequest::GetConfig);
        self.tests_send(
            project_id,
            TestsRequest::List {
                suite: None,
                node: None,
                discover: false,
            },
        );
        self.tests_send(
            project_id,
            TestsRequest::Results {
                run: None,
                test: None,
            },
        );
    }

    /// The project on screen's tests, if the window holds any.
    pub fn tests_here(&self, cx: &gpui::App) -> Option<(ProjectId, &ProjectTests)> {
        let project = self.project(cx)?;
        Some((project, self.tests.projects.get(&project)?))
    }

    fn tests_mut(&mut self, cx: &gpui::App) -> Option<(ProjectId, &mut ProjectTests)> {
        let project = self.project(cx)?;
        Some((project, self.tests.projects.entry(project).or_default()))
    }

    /// Bring the test explorer on screen.
    pub fn reveal_tests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_kind(PanelKind::Tests, window, cx);
        if let Some(project) = self.project(cx) {
            self.tests_load(project, true);
        }
    }

    /// Bring a panel of a one-per-window kind on screen: its region back, its tab to the front.
    pub(super) fn reveal_kind(
        &mut self,
        kind: PanelKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_presentation();
        let panel = self.panel(kind.clone(), cx);
        dock::reveal(&self.dock.clone(), &panel, kind.home(), window, cx);
        cx.notify();
    }

    /// Run one suite, or every suite (`None`), on `target`.
    pub fn tests_run(&mut self, suite: Option<String>, target: RunTarget, cx: &mut Context<Self>) {
        let Some((project, tests)) = self.tests_mut(cx) else {
            return;
        };
        tests.notice = None;
        self.tests_send(
            project,
            TestsRequest::Run {
                suite,
                target,
                origin: TestOrigin::User,
            },
        );
        cx.notify();
    }

    /// Run one node: a suite root runs the suite, any other node runs its id.
    pub fn tests_run_node(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        let (suite, id) = key;
        let selector = if id.is_empty() {
            Selector::All
        } else {
            Selector::Ids(vec![id])
        };
        self.tests_run(Some(suite), RunTarget::Selector(selector), cx);
    }

    /// Run the ticked nodes: one run per suite.
    pub fn tests_run_checked(&mut self, cx: &mut Context<Self>) {
        let Some((_, tests)) = self.tests_here(cx) else {
            return;
        };
        for (suite, selector) in tests.checked_selection() {
            self.tests_run(Some(suite), RunTarget::Selector(selector), cx);
        }
    }

    /// Stop every active run of the project on screen.
    pub fn tests_cancel(&mut self, cx: &mut Context<Self>) {
        let Some((project, tests)) = self.tests_here(cx) else {
            return;
        };
        let runs: Vec<TestRunId> = tests.active().map(|run| run.run).collect();
        for run in runs {
            self.tests_send(project, TestsRequest::Cancel { run });
        }
    }

    /// Trust the configuration as it was shown.
    pub fn tests_approve(&mut self, cx: &mut Context<Self>) {
        let Some((project, tests)) = self.tests_here(cx) else {
            return;
        };
        let Some(fingerprint) = tests
            .config
            .as_ref()
            .and_then(|view| view.fingerprint.clone())
        else {
            return;
        };
        self.tests_send(project, TestsRequest::Approve { fingerprint });
    }

    /// Open or close one node.
    pub fn tests_toggle_fold(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        if let Some((_, tests)) = self.tests_mut(cx)
            && !tests.folded.remove(&key)
        {
            tests.folded.insert(key);
        }
        cx.notify();
    }

    /// Tick or untick one node for a selection run.
    pub fn tests_toggle_check(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        if let Some((_, tests)) = self.tests_mut(cx)
            && !tests.checked.remove(&key)
        {
            tests.checked.insert(key);
        }
        cx.notify();
    }

    /// Select one node: the results panel shows it. A test whose detail the window does not hold
    /// is asked for.
    pub fn tests_select(&mut self, key: NodeKey, cx: &mut Context<Self>) {
        let Some((project, tests)) = self.tests_mut(cx) else {
            return;
        };
        let ask = !key.1.is_empty() && !tests.results.contains_key(&key);
        let test = !key.1.is_empty();
        tests.selected = Some(key.clone());
        // A test picked is a result to read: the results panel comes up beside the explorer.
        if test {
            self.pending_panels
                .push(super::PanelEdit::Reveal(PanelKind::TestResults));
        }
        if ask {
            self.tests_send(
                project,
                TestsRequest::Results {
                    run: None,
                    test: Some(key.1),
                },
            );
        }
        cx.notify();
    }

    /// Show only the failed tests, or every test.
    pub fn tests_toggle_only_failed(&mut self, cx: &mut Context<Self>) {
        self.tests.only_failed = !self.tests.only_failed;
        cx.notify();
    }

    /// The test family. Answers with the message when it is not this family's.
    pub(super) fn receive_tests(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        let Message::TestsEvent { project_id, event } = message else {
            return Some(message);
        };
        let tests = self.tests.projects.entry(project_id).or_default();
        let mut reload = false;
        match *event {
            TestsEvent::Config(view) => tests.config = Some(view),
            TestsEvent::Tree {
                suite,
                items,
                status,
                stale,
            } => {
                let tree = tests.trees.entry(suite).or_default();
                tree.items = items;
                tree.status = status;
                tree.stale = stale;
            }
            TestsEvent::Ran { error, .. } => tests.notice = error,
            TestsEvent::RunStarted(info) => tests.run_started(info),
            TestsEvent::RunEvents {
                run,
                output,
                results,
            } => tests.run_events(run, output, results),
            TestsEvent::RunFinished(info) => {
                let run = info.run;
                if let Some(error) = &info.error {
                    tests.notice = Some(error.clone());
                }
                tests.upsert(info);
                // The full results, and the trees with the new statuses.
                self.tests_send(
                    project_id,
                    TestsRequest::Results {
                        run: Some(run),
                        test: None,
                    },
                );
                reload = true;
            }
            TestsEvent::Results { info, results } => {
                let suite = info.suite.clone();
                tests.upsert(info);
                tests.apply_results(&suite, results);
            }
            TestsEvent::Refused { reason } => tests.notice = Some(reason),
        }
        if reload {
            self.tests_send(project_id, TestsRequest::GetConfig);
        }
        cx.notify();
        None
    }
}
