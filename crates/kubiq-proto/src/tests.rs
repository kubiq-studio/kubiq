//! The test family's records: what a window (or an agent, through `kubiq-tests`) asks of a
//! project's tests, and what the host says about them.
//!
//! The model — a suite, a tree node, a result, a selector — is defined once, in `kubiq-test`, and
//! re-exported here (the runbook family's precedent). What is below is the contract's own: the
//! requests, the events and the views the host builds.
//!
//! **A test family message is addressed by its project.** The configuration, the runs and the
//! report files are the host's. The window never starts a process and never reads a report.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::TestRunId;

pub use kubiq_test::{
    Counts, ItemKind, Location, Profile, Selector, Status, TestConfig, TestItem, TestResult,
    TestSuite,
};

/// What a window asks of a project's tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TestsRequest {
    /// The configuration, its trust state on this machine, the stale suites and what detection
    /// proposes. Answered with [`TestsEvent::Config`].
    GetConfig,
    /// The person approved the configuration as it was shown: the host trusts it only if its
    /// content still has `fingerprint` (`D230`). Answered with [`TestsEvent::Config`].
    Approve { fingerprint: String },
    /// The tree of one suite, or of every suite (`None`), merged with the last results. `node`
    /// keeps only that node and what is under it. `discover` runs the suite's listing command
    /// first. Answered with one [`TestsEvent::Tree`] per suite.
    List {
        suite: Option<String>,
        node: Option<String>,
        discover: bool,
    },
    /// Run one suite, or every suite (`None`). Answered with [`TestsEvent::Ran`]. Each run then
    /// reports to every window.
    Run {
        suite: Option<String>,
        target: RunTarget,
        origin: TestOrigin,
    },
    /// Stop a run: its process group is killed. A queued run is dropped.
    Cancel { run: TestRunId },
    /// The results of a run, or of each suite's last run (`None`). `test` keeps only that test.
    /// Answered with one [`TestsEvent::Results`] per run.
    Results {
        run: Option<TestRunId>,
        test: Option<String>,
    },
}

/// What a run targets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunTarget {
    Selector(Selector),
    /// The tests that failed or errored in the suite's last run, resolved by the host into
    /// [`Selector::Ids`]. A suite with none is not run.
    Failed,
}

/// Who started a run. A run an agent starts is shown to every window, attributed to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestOrigin {
    User,
    /// `key` is the agent's MCP identity (its `AgentId`, or a pane's `PaneId`), `name` what the
    /// interface calls it.
    Agent { key: String, name: String },
}

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    /// Waiting for the run of the same suite before it.
    Queued,
    Running,
    /// The report was read. The counts say whether anything failed.
    Finished,
    /// The run could not produce results: the command did not start, or the report was missing
    /// or did not parse. [`RunInfo::error`] says why.
    Failed,
    Cancelled,
}

/// One run, as every window and agent sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunInfo {
    pub run: TestRunId,
    pub suite: String,
    pub selector: Selector,
    pub origin: TestOrigin,
    /// The shell command line the host ran, for the person to read.
    pub command: String,
    pub state: RunState,
    pub counts: Counts,
    /// Milliseconds since the Unix epoch.
    pub started_ms: u64,
    pub finished_ms: Option<u64>,
    /// The process's exit code, once it ended by itself.
    pub exit_code: Option<i32>,
    pub error: Option<String>,
}

/// What one adapter's detection proposes, before any agent runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionView {
    pub suite: TestSuite,
    pub reason: String,
}

/// A project's test configuration as the host reads it on this machine.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigView {
    /// `None` when the project has no configuration yet.
    pub config: Option<TestConfig>,
    /// Whether this machine trusts the configuration as it is (`D230`). A run refuses an
    /// untrusted one.
    pub trusted: bool,
    /// The configuration's fingerprint, which [`TestsRequest::Approve`] sends back.
    pub fingerprint: Option<String>,
    /// Why a suite is stale, by suite name: a discovery or a parse failure, or zero tests.
    pub stale: BTreeMap<String, String>,
    pub detections: Vec<DetectionView>,
    /// The runs that are queued or running.
    pub active: Vec<RunInfo>,
    /// Why the configuration could not be read.
    pub error: Option<String>,
}

/// What the host says about a project's tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TestsEvent {
    /// The configuration view. To the asker.
    Config(ConfigView),
    /// One suite's tree, merged with its last results. To the asker.
    Tree {
        suite: String,
        items: Vec<TestItem>,
        /// The last status of each test id that has one.
        status: BTreeMap<String, Status>,
        /// Why the suite is stale, if it is.
        stale: Option<String>,
    },
    /// What a [`TestsRequest::Run`] started (or attached to). To the asker.
    Ran {
        runs: Vec<TestRunId>,
        error: Option<String>,
    },
    /// A run was accepted, queued or started. To every window.
    RunStarted(RunInfo),
    /// A batch of a running run's output lines, and the results known so far. To every window.
    RunEvents {
        run: TestRunId,
        output: Vec<String>,
        results: Vec<TestResult>,
    },
    /// A run ended. To every window.
    RunFinished(RunInfo),
    /// One run's results, failures first. To the asker.
    Results {
        info: RunInfo,
        results: Vec<TestResult>,
    },
    /// A request was refused: the sentence to show. To the asker.
    Refused { reason: String },
}
