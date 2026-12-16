//! A project's tests: its configuration, its tree and its runs (the test family, `kubiq-tests`).
//!
//! The model and the adapters are `kubiq-test`'s, a pure leaf. This module is the process half,
//! on the shape of `crate::watch`: the coordinator hands a request to [`Tests::submit`], which
//! answers on a thread of its own, and every run is a thread of its own. The coordinator's reader
//! is never the one waiting.
//!
//! - **The configuration** is `tests.toml` in the project's data directory (`.kubiq/` for a
//!   project-managed project, `D173`). [`Tests::save_config`] writes it and records its
//!   per-machine fingerprint in one operation (`D230`). A run, and a discovery, refuse a
//!   configuration this machine does not trust.
//! - **A run** is one suite's command, planned by the suite's adapter, started through the login
//!   shell in the suite's root folder ([`run`]). Its report file is under
//!   `<config root>/projects/<id>/local/tests/runs/<run id>/`. When the process ends the report
//!   is parsed with `kubiq_test::parse`, and the result is the suite's last run, kept in memory
//!   and in `last-run.json` beside the runs.
//! - **One run per (project, suite)** at a time. A request with the same selector as a queued or
//!   running one attaches to it; any other request queues behind it.
//! - **Stale**: a suite whose discovery or report parse failed, or which found no tests.
//!
//! Every run is told to every window (`RunStarted`, `RunEvents`, `RunFinished`), so a run an agent
//! starts through `kubiq-tests` is attributed to it and seen by the person, and the reverse.

pub mod run;
pub mod store;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kubiq_cells::process::Group;
use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::{ProjectId, TestRunId};
use kubiq_proto::messages::Message;
use kubiq_proto::projects::{TrustItem, TrustKind};
use kubiq_proto::tests::{
    ConfigView, Counts, DetectionView, RunInfo, RunState, RunTarget, Selector, Status, TestConfig,
    TestItem, TestOrigin, TestResult, TestSuite, TestsEvent, TestsRequest,
};
use kubiq_test::adapter::{Adapter, PlanContext, Registry};
use kubiq_test::{Detection, Invocation, ReportSource};

/// The id the test configuration has in the trust store (`TrustKind::Tests`).
pub const TRUST_ID: &str = "tests";

/// The longest a listing command may take.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(300);
/// Output lines a run keeps for a reader who asks later.
const OUTPUT_KEEP: usize = 5_000;
/// How often a running run's output goes out as one batch.
const FLUSH: Duration = Duration::from_millis(250);
/// Ended runs kept in memory. The last run of each suite is also on disk.
const KEEP_ENDED: usize = 64;

const NO_CONFIG: &str =
    "This project has no test configuration. Project discovery writes one (tests.toml).";
const UNTRUSTED: &str = "This project's test configuration is not approved on this machine. It \
     was changed outside Kubiq's project discovery: a person approves it in Kubiq before it runs.";

/// One suite's tree, merged with its last results.
#[derive(Clone, Debug)]
pub struct SuiteTree {
    pub suite: String,
    pub items: Vec<TestItem>,
    pub status: BTreeMap<String, Status>,
    pub stale: Option<String>,
}

/// The test worker. Cheap to clone: the coordinator holds one and `kubiq-tests` another.
#[derive(Clone)]
pub struct Tests {
    inner: Arc<Inner>,
}

struct Inner {
    /// The config root.
    root: PathBuf,
    registry: Registry,
    everyone: Mailbox,
    state: Mutex<State>,
    /// Signalled whenever a run ends, for [`Tests::wait`].
    ended: Condvar,
}

#[derive(Default)]
struct State {
    runs: HashMap<TestRunId, Run>,
    /// Each project's last runs, read from disk on first use.
    last: HashMap<ProjectId, store::LastRuns>,
    /// The last discovery of each suite.
    trees: HashMap<(ProjectId, String), Vec<TestItem>>,
    stale: HashMap<(ProjectId, String), String>,
}

struct Run {
    project: ProjectId,
    info: RunInfo,
    results: Vec<TestResult>,
    output: VecDeque<String>,
    group: Option<Group>,
    cancelled: bool,
    /// What to start, while the run is queued.
    plan: Option<Plan>,
}

struct Plan {
    cwd: PathBuf,
    invocation: Invocation,
    vars: BTreeMap<String, String>,
    report: PathBuf,
}

fn active(state: RunState) -> bool {
    matches!(state, RunState::Queued | RunState::Running)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|it| it.as_millis() as u64)
        .unwrap_or(0)
}

/// The folder a suite's process starts in.
fn suite_root(root: &Path, suite: &TestSuite) -> PathBuf {
    match suite.root.trim() {
        "" | "." => root.to_path_buf(),
        rel => root.join(rel),
    }
}

/// `items` cut to `node` and everything under it.
fn subtree(items: Vec<TestItem>, node: &str) -> Vec<TestItem> {
    // Grown one level a pass until it stops growing, so a parent cycle cannot hang it.
    let mut inside: HashSet<String> = HashSet::from([node.to_string()]);
    loop {
        let before = inside.len();
        for item in &items {
            if item.parent.as_ref().is_some_and(|it| inside.contains(it)) {
                inside.insert(item.id.clone());
            }
        }
        if inside.len() == before {
            break;
        }
    }
    items
        .into_iter()
        .filter(|item| inside.contains(&item.id))
        .collect()
}

/// Failures and errors first, the rest in report order.
fn failures_first(results: &mut [TestResult]) {
    results.sort_by_key(|result| !matches!(result.status, Status::Failed | Status::Errored));
}

impl Tests {
    pub fn new(root: PathBuf, registry: Registry, everyone: Mailbox) -> Self {
        Self {
            inner: Arc::new(Inner {
                root,
                registry,
                everyone,
                state: Mutex::new(State::default()),
                ended: Condvar::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn tell(&self, project: ProjectId, event: TestsEvent) {
        self.inner.everyone.send(Message::TestsEvent {
            project_id: project,
            event: Box::new(event),
        });
    }

    fn adapter(&self, suite: &TestSuite) -> Result<Arc<dyn Adapter>, String> {
        self.inner
            .registry
            .get(&suite.adapter)
            .cloned()
            .ok_or_else(|| format!("No test adapter `{}` (suite `{}`).", suite.adapter, suite.name))
    }

    /// Answer a window's request on a thread of its own, to `asker`. `root` is the project's
    /// folder on this machine.
    pub fn submit(&self, asker: Mailbox, project: ProjectId, root: PathBuf, request: TestsRequest) {
        let tests = self.clone();
        let spawned = std::thread::Builder::new()
            .name("kubiq-tests-request".into())
            .spawn(move || {
                for event in tests.answer(project, &root, request) {
                    asker.send(Message::TestsEvent {
                        project_id: project,
                        event: Box::new(event),
                    });
                }
            });
        if let Err(error) = spawned {
            tracing::warn!("tests: the request thread did not start: {error}");
        }
    }

    /// What answers `request`, in order. Blocking: [`Self::submit`] calls it off the coordinator.
    pub fn answer(&self, project: ProjectId, root: &Path, request: TestsRequest) -> Vec<TestsEvent> {
        match request {
            TestsRequest::GetConfig => vec![TestsEvent::Config(self.config_view(project, root))],
            TestsRequest::Approve { fingerprint } => {
                self.approve(project, &fingerprint);
                vec![TestsEvent::Config(self.config_view(project, root))]
            }
            TestsRequest::List {
                suite,
                node,
                discover,
            } => match self.tree(project, root, suite.as_deref(), node.as_deref(), discover) {
                Ok(trees) => trees
                    .into_iter()
                    .map(|tree| TestsEvent::Tree {
                        suite: tree.suite,
                        items: tree.items,
                        status: tree.status,
                        stale: tree.stale,
                    })
                    .collect(),
                Err(reason) => vec![TestsEvent::Refused { reason }],
            },
            TestsRequest::Run {
                suite,
                target,
                origin,
            } => match self.start(project, root, suite.as_deref(), target, origin) {
                Ok(runs) => vec![TestsEvent::Ran { runs, error: None }],
                Err(error) => vec![TestsEvent::Ran {
                    runs: Vec::new(),
                    error: Some(error),
                }],
            },
            TestsRequest::Cancel { run } => {
                if self.cancel(run) {
                    Vec::new()
                } else {
                    vec![TestsEvent::Refused {
                        reason: "That run is not queued or running.".to_string(),
                    }]
                }
            }
            TestsRequest::Results { run, test } => {
                let found = self.results(project, run, test.as_deref());
                if found.is_empty() && run.is_some() {
                    return vec![TestsEvent::Refused {
                        reason: "No such run.".to_string(),
                    }];
                }
                found
                    .into_iter()
                    .map(|(info, results)| TestsEvent::Results { info, results })
                    .collect()
            }
        }
    }

    // ── the configuration ────────────────────────────────────────────────────────────────────

    /// The adapters this host knows, as `(id, label)`, in registry order. Project discovery
    /// validates a suite's `adapter` against them.
    pub fn adapters(&self) -> Vec<(&'static str, &'static str)> {
        self.inner
            .registry
            .all()
            .iter()
            .map(|adapter| (adapter.id(), adapter.label()))
            .collect()
    }

    /// What each adapter's detection proposes for the project at `root`, before any agent runs.
    pub fn detect(&self, root: &Path) -> Vec<Detection> {
        self.inner.registry.detect(&store::FsProbe {
            root: root.to_path_buf(),
        })
    }

    /// The configuration, its trust state, the stale suites, the detections and the active runs.
    pub fn config_view(&self, project: ProjectId, root: &Path) -> ConfigView {
        let mut view = ConfigView::default();
        match store::load(&self.inner.root, project) {
            Ok(Some(config)) => {
                view.trusted = store::trusted(&self.inner.root, project, &config);
                view.fingerprint = Some(store::fingerprint(&config));
                view.config = Some(config);
            }
            Ok(None) => {}
            Err(error) => view.error = Some(error),
        }
        view.detections = self
            .detect(root)
            .into_iter()
            .map(|it| DetectionView {
                suite: it.suite,
                reason: it.reason,
            })
            .collect();
        let state = self.lock();
        view.stale = state
            .stale
            .iter()
            .filter(|((at, _), _)| *at == project)
            .map(|((_, suite), why)| (suite.clone(), why.clone()))
            .collect();
        view.active = state
            .runs
            .values()
            .filter(|run| run.project == project && active(run.info.state))
            .map(|run| run.info.clone())
            .collect();
        view.active.sort_by_key(|info| info.run);
        view
    }

    /// Write the configuration and trust it on this machine in one operation (`D230`). What
    /// project discovery's Save calls: Save is the approval. The cached trees and stale marks of
    /// the project are dropped.
    pub fn save_config(&self, project: ProjectId, config: &TestConfig) -> Result<(), String> {
        store::save(&self.inner.root, project, config)?;
        let mut state = self.lock();
        state.trees.retain(|(at, _), _| *at != project);
        state.stale.retain(|(at, _), _| *at != project);
        Ok(())
    }

    /// The person approved the configuration they were shown: trusted only if what is on disk
    /// still has `fingerprint`.
    pub fn approve(&self, project: ProjectId, fingerprint: &str) {
        crate::trust::approve(
            &self.inner.root,
            project,
            &[TrustItem {
                kind: TrustKind::Tests,
                id: TRUST_ID.to_string(),
                fingerprint: fingerprint.to_string(),
            }],
            None,
        );
    }

    fn trusted_config(&self, project: ProjectId) -> Result<TestConfig, String> {
        let config = store::load(&self.inner.root, project)?.ok_or(NO_CONFIG)?;
        if !store::trusted(&self.inner.root, project, &config) {
            return Err(UNTRUSTED.to_string());
        }
        Ok(config)
    }

    fn pick(config: &TestConfig, suite: Option<&str>) -> Result<Vec<TestSuite>, String> {
        match suite {
            None => Ok(config.suites.clone()),
            Some(name) => config
                .suites
                .iter()
                .find(|it| it.name == name)
                .cloned()
                .map(|it| vec![it])
                .ok_or_else(|| format!("No test suite `{name}` in this project's configuration.")),
        }
    }

    // ── discovery and the tree ───────────────────────────────────────────────────────────────

    /// Run `suite`'s listing command in the project at `root` and parse it. Blocking, and no
    /// trust check: this is project discovery's Try, a person's act on a draft that is not saved
    /// yet. `Ok(None)` when the adapter has no listing command (its tree comes from results).
    pub fn try_discovery(&self, root: &Path, suite: &TestSuite) -> Result<Option<Vec<TestItem>>, String> {
        let adapter = self.adapter(suite)?;
        let Some(command) = adapter.discover_command(suite, &PlanContext::default()) else {
            return Ok(None);
        };
        let captured =
            run::capture(&suite_root(root, suite), &command, &suite.vars, DISCOVERY_TIMEOUT)?;
        adapter
            .parse_discovery(suite, &captured.stdout)
            .map(Some)
            .map_err(|error| {
                let tail = run::tail(&captured.stderr, 20);
                format!("The listing of `{}` did not parse: {error}\n{tail}", suite.name)
                    .trim_end()
                    .to_string()
            })
    }

    /// The tree of one suite or of all, merged with each suite's last results. `discover` runs
    /// the listing commands first, which needs a trusted configuration.
    pub fn tree(
        &self,
        project: ProjectId,
        root: &Path,
        suite: Option<&str>,
        node: Option<&str>,
        discover: bool,
    ) -> Result<Vec<SuiteTree>, String> {
        let config = if discover {
            self.trusted_config(project)?
        } else {
            store::load(&self.inner.root, project)?.ok_or(NO_CONFIG)?
        };
        let mut trees = Vec::new();
        for suite in Self::pick(&config, suite)? {
            let key = (project, suite.name.clone());
            if discover {
                let found = self.try_discovery(root, &suite);
                let mut state = self.lock();
                match found {
                    Ok(Some(items)) => {
                        if items.is_empty() {
                            state
                                .stale
                                .insert(key.clone(), "The listing found no tests.".to_string());
                        } else {
                            state.stale.remove(&key);
                        }
                        state.trees.insert(key.clone(), items);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        state.stale.insert(key.clone(), error);
                    }
                }
            }
            let (items, results, stale) = {
                let mut state = self.lock();
                let results = self
                    .last_of(&mut state, project)
                    .suites
                    .get(&suite.name)
                    .map(|last| last.results.clone())
                    .unwrap_or_default();
                (
                    state.trees.get(&key).cloned().unwrap_or_default(),
                    results,
                    state.stale.get(&key).cloned(),
                )
            };
            let mut merged = kubiq_test::tree::merge(&items, &results);
            if let Some(node) = node {
                merged = subtree(merged, node);
            }
            trees.push(SuiteTree {
                suite: suite.name.clone(),
                items: merged,
                status: results.iter().map(|it| (it.id.clone(), it.status)).collect(),
                stale,
            });
        }
        Ok(trees)
    }

    fn last_of<'a>(&self, state: &'a mut State, project: ProjectId) -> &'a mut store::LastRuns {
        state
            .last
            .entry(project)
            .or_insert_with(|| store::load_last(&self.inner.root, project))
    }

    // ── runs ─────────────────────────────────────────────────────────────────────────────────

    /// Start one suite, or every suite (`None`), against `target`. A suite already running the
    /// same selector is attached to; one running another selector queues this one. Answers the
    /// run of each suite.
    pub fn start(
        &self,
        project: ProjectId,
        root: &Path,
        suite: Option<&str>,
        target: RunTarget,
        origin: TestOrigin,
    ) -> Result<Vec<TestRunId>, String> {
        let config = self.trusted_config(project)?;
        let mut runs = Vec::new();
        let mut announce = Vec::new();
        let mut launch = Vec::new();
        for suite in Self::pick(&config, suite)? {
            let selector = match &target {
                RunTarget::Selector(selector) => selector.clone(),
                RunTarget::Failed => {
                    let mut state = self.lock();
                    let ids: Vec<String> = self
                        .last_of(&mut state, project)
                        .suites
                        .get(&suite.name)
                        .into_iter()
                        .flat_map(|last| &last.results)
                        .filter(|it| matches!(it.status, Status::Failed | Status::Errored))
                        .map(|it| it.id.clone())
                        .collect();
                    if ids.is_empty() {
                        continue;
                    }
                    Selector::Ids(ids)
                }
            };
            let adapter = self.adapter(&suite)?;
            let mut state = self.lock();
            if let Some(same) = state.runs.values().find(|run| {
                run.project == project
                    && run.info.suite == suite.name
                    && run.info.selector == selector
                    && active(run.info.state)
            }) {
                runs.push(same.info.run);
                continue;
            }
            let id = TestRunId::generate();
            let report = store::local_dir(&self.inner.root, project)
                .join("runs")
                .join(id.to_string())
                .join("report");
            let invocation = adapter.run_command(
                &suite,
                &selector,
                &report.to_string_lossy(),
                &PlanContext::default(),
            )?;
            let busy = state.runs.values().any(|run| {
                run.project == project && run.info.suite == suite.name && active(run.info.state)
            });
            let info = RunInfo {
                run: id,
                suite: suite.name.clone(),
                selector,
                origin: origin.clone(),
                command: invocation.command.clone(),
                state: RunState::Queued,
                counts: Counts::default(),
                started_ms: now_ms(),
                finished_ms: None,
                exit_code: None,
                error: None,
            };
            state.runs.insert(
                id,
                Run {
                    project,
                    info: info.clone(),
                    results: Vec::new(),
                    output: VecDeque::new(),
                    group: None,
                    cancelled: false,
                    plan: Some(Plan {
                        cwd: suite_root(root, &suite),
                        invocation,
                        vars: suite.vars.clone(),
                        report,
                    }),
                },
            );
            runs.push(id);
            if busy {
                announce.push(info);
            } else {
                launch.push(id);
            }
        }
        for info in announce {
            self.tell(project, TestsEvent::RunStarted(info));
        }
        for id in launch {
            self.launch(id);
        }
        if runs.is_empty() {
            return Err(match target {
                RunTarget::Failed => "Nothing failed in the last run.".to_string(),
                RunTarget::Selector(_) => "This project's configuration has no suites.".to_string(),
            });
        }
        Ok(runs)
    }

    /// Start a queued run on a thread of its own.
    fn launch(&self, id: TestRunId) {
        let (project, plan, info) = {
            let mut state = self.lock();
            let Some(run) = state.runs.get_mut(&id) else {
                return;
            };
            let Some(plan) = run.plan.take() else {
                return;
            };
            run.info.state = RunState::Running;
            run.info.started_ms = now_ms();
            (run.project, plan, run.info.clone())
        };
        self.tell(project, TestsEvent::RunStarted(info));
        let tests = self.clone();
        let spawned = std::thread::Builder::new()
            .name("kubiq-tests-run".into())
            .spawn(move || tests.execute(project, id, plan));
        if let Err(error) = spawned {
            self.finish(id, Err(format!("The run thread did not start: {error}")), None);
        }
    }

    fn execute(&self, project: ProjectId, id: TestRunId, plan: Plan) {
        if let Some(folder) = plan.report.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let command = &plan.invocation.command;
        let (mut child, group) = match run::spawn(&plan.cwd, command, &plan.vars) {
            Ok(spawned) => spawned,
            Err(error) => {
                return self.finish(id, Err(format!("`{command}` did not start: {error}")), None);
            }
        };
        {
            let mut state = self.lock();
            if let Some(run) = state.runs.get_mut(&id) {
                if run.cancelled {
                    let _ = group.kill_tree();
                }
                run.group = Some(group);
            }
        }
        let (send, lines) = flume::unbounded();
        run::pump(&mut child, send);
        let from_stdout = plan.invocation.source == ReportSource::Stdout;
        let mut stdout = String::new();
        let mut batch = Vec::new();
        let mut flushed = Instant::now();
        loop {
            match lines.recv_timeout(FLUSH) {
                Ok((stream, line)) => {
                    if from_stdout && stream == run::Stream::Out {
                        stdout.push_str(&line);
                        stdout.push('\n');
                    }
                    batch.push(line);
                }
                Err(flume::RecvTimeoutError::Timeout) => {}
                Err(flume::RecvTimeoutError::Disconnected) => break,
            }
            if !batch.is_empty() && flushed.elapsed() >= FLUSH {
                self.flush(project, id, &mut batch);
                flushed = Instant::now();
            }
        }
        self.flush(project, id, &mut batch);
        let code = child.wait().ok().and_then(|status| status.code());
        let text = match plan.invocation.source {
            ReportSource::Stdout => Ok(stdout),
            ReportSource::File => std::fs::read_to_string(&plan.report)
                .map_err(|error| format!("The run wrote no report ({error}).")),
        };
        let parsed = text.and_then(|text| {
            kubiq_test::parse::parse(plan.invocation.format, &text)
                .map_err(|error| format!("The report did not parse: {error}"))
        });
        self.finish(id, parsed, code);
    }

    fn flush(&self, project: ProjectId, id: TestRunId, batch: &mut Vec<String>) {
        if batch.is_empty() {
            return;
        }
        let output = std::mem::take(batch);
        {
            let mut state = self.lock();
            if let Some(run) = state.runs.get_mut(&id) {
                run.output.extend(output.iter().cloned());
                while run.output.len() > OUTPUT_KEEP {
                    run.output.pop_front();
                }
            }
        }
        self.tell(
            project,
            TestsEvent::RunEvents {
                run: id,
                output,
                results: Vec::new(),
            },
        );
    }

    /// A run ended: record it, tell every window, start the next queued run of the suite.
    fn finish(&self, id: TestRunId, parsed: Result<Vec<TestResult>, String>, code: Option<i32>) {
        let (project, info, results, last, next) = {
            let mut state = self.lock();
            let Some(run) = state.runs.get_mut(&id) else {
                return;
            };
            run.group = None;
            run.info.finished_ms = Some(now_ms());
            run.info.exit_code = code;
            let project = run.project;
            let key = (project, run.info.suite.clone());
            let all = run.info.selector == Selector::All;
            let mut stale = None;
            if run.cancelled {
                run.info.state = RunState::Cancelled;
                if let Ok(results) = parsed {
                    run.info.counts = Counts::of(&results);
                    run.results = results;
                }
            } else {
                match parsed {
                    Ok(results) => {
                        run.info.state = RunState::Finished;
                        run.info.counts = Counts::of(&results);
                        if all {
                            stale = Some(results.is_empty().then(|| "The run found no tests.".to_string()));
                        }
                        run.results = results;
                    }
                    Err(error) => {
                        let tail = run::tail(
                            &run.output.iter().cloned().collect::<Vec<_>>().join("\n"),
                            20,
                        );
                        let code = code.map(|it| format!(" The command exited with {it}.")).unwrap_or_default();
                        run.info.state = RunState::Failed;
                        run.info.error = Some(format!("{error}{code}\n{tail}").trim_end().to_string());
                        stale = Some(Some(error));
                    }
                }
            }
            let info = run.info.clone();
            let results = run.results.clone();
            match stale {
                Some(Some(why)) => {
                    state.stale.insert(key.clone(), why);
                }
                Some(None) => {
                    state.stale.remove(&key);
                }
                None => {}
            }
            let last = (info.state == RunState::Finished).then(|| {
                let last = self.last_of(&mut state, project);
                last.suites.insert(
                    info.suite.clone(),
                    store::LastRun {
                        info: info.clone(),
                        results: results.clone(),
                    },
                );
                last.clone()
            });
            let next = state
                .runs
                .values()
                .filter(|run| {
                    run.project == project
                        && run.info.suite == info.suite
                        && run.info.state == RunState::Queued
                })
                .map(|run| run.info.run)
                .min();
            Self::prune(&mut state);
            (project, info, results, last, next)
        };
        if let Some(last) = last {
            store::store_last(&self.inner.root, project, &last);
        }
        if !results.is_empty() {
            self.tell(
                project,
                TestsEvent::RunEvents {
                    run: id,
                    output: Vec::new(),
                    results,
                },
            );
        }
        self.tell(project, TestsEvent::RunFinished(info));
        self.inner.ended.notify_all();
        if let Some(next) = next {
            self.launch(next);
        }
    }

    /// Forget the oldest ended runs past [`KEEP_ENDED`].
    fn prune(state: &mut State) {
        let mut ended: Vec<TestRunId> = state
            .runs
            .values()
            .filter(|run| !active(run.info.state))
            .map(|run| run.info.run)
            .collect();
        if ended.len() <= KEEP_ENDED {
            return;
        }
        ended.sort();
        for id in &ended[..ended.len() - KEEP_ENDED] {
            state.runs.remove(id);
        }
    }

    /// Stop a run: a queued one is dropped, a running one has its process group killed. `false`
    /// when it is neither.
    pub fn cancel(&self, id: TestRunId) -> bool {
        let ended = {
            let mut state = self.lock();
            let Some(run) = state.runs.get_mut(&id) else {
                return false;
            };
            match run.info.state {
                RunState::Queued => {
                    run.cancelled = true;
                    run.plan = None;
                    run.info.state = RunState::Cancelled;
                    run.info.finished_ms = Some(now_ms());
                    Some((run.project, run.info.clone()))
                }
                RunState::Running => {
                    run.cancelled = true;
                    if let Some(group) = &run.group
                        && let Err(error) = group.kill_tree()
                    {
                        tracing::warn!("tests: run {id} could not be killed: {error}");
                    }
                    None
                }
                _ => return false,
            }
        };
        if let Some((project, info)) = ended {
            self.tell(project, TestsEvent::RunFinished(info));
            self.inner.ended.notify_all();
        }
        true
    }

    /// One run's state, if it is known.
    pub fn info(&self, id: TestRunId) -> Option<RunInfo> {
        self.lock().runs.get(&id).map(|run| run.info.clone())
    }

    /// The last `max` output lines of a run in memory.
    pub fn output(&self, id: TestRunId, max: usize) -> Vec<String> {
        self.lock()
            .runs
            .get(&id)
            .map(|run| {
                let skip = run.output.len().saturating_sub(max);
                run.output.iter().skip(skip).cloned().collect()
            })
            .unwrap_or_default()
    }

    /// A run's results, or each suite's last run (`None`), failures first. `test` keeps the
    /// results whose id is it or starts with it (a node).
    pub fn results(
        &self,
        project: ProjectId,
        run: Option<TestRunId>,
        test: Option<&str>,
    ) -> Vec<(RunInfo, Vec<TestResult>)> {
        let mut found: Vec<(RunInfo, Vec<TestResult>)> = {
            let mut state = self.lock();
            match run {
                Some(id) => match state.runs.get(&id).filter(|it| it.project == project) {
                    Some(run) => vec![(run.info.clone(), run.results.clone())],
                    None => self
                        .last_of(&mut state, project)
                        .suites
                        .values()
                        .filter(|last| last.info.run == id)
                        .map(|last| (last.info.clone(), last.results.clone()))
                        .collect(),
                },
                None => self
                    .last_of(&mut state, project)
                    .suites
                    .values()
                    .map(|last| (last.info.clone(), last.results.clone()))
                    .collect(),
            }
        };
        for (_, results) in &mut found {
            if let Some(test) = test {
                results.retain(|it| it.id.starts_with(test));
            }
            failures_first(results);
        }
        found
    }

    /// Wait until every run of `runs` has ended, at most `timeout`. `true` when they all have.
    pub fn wait(&self, runs: &[TestRunId], timeout: Duration) -> bool {
        let until = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            let done = runs.iter().all(|id| {
                state
                    .runs
                    .get(id)
                    .is_none_or(|run| !active(run.info.state))
            });
            if done {
                return true;
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            state = self
                .inner
                .ended
                .wait_timeout(state, left)
                .map(|(guard, _)| guard)
                .unwrap_or_else(|e| e.into_inner().0);
        }
    }
}

#[cfg(test)]
mod unit;
