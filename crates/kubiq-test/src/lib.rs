//! The test engine — the model of a project's tests, one adapter per test tool, and the closed set
//! of parsers that read each tool's standard report.
//!
//! A pure leaf: no Kubiq crate, no GPUI, no process. The host's test worker
//! (`crates/kubiq-host/src/tests/`) spawns what an adapter plans and feeds the output back to the
//! adapter's parser. The interface reads the same types through `kubiq_proto::tests`.
//!
//! - [`TestConfig`] / [`TestSuite`] — a project's suites, as project discovery saves them.
//! - [`TestItem`] / [`TestResult`] — a node of the tree, and one test's outcome in a run.
//! - [`Selector`] — what a run targets, as data. The adapter turns it into flags.
//! - [`adapter::Adapter`] — one test tool: detection, discovery, selection, the run command.
//! - [`parse`] — JUnit XML, test2json, jest JSON, libtest text.
//! - [`tree`] — discovery merged with results.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub mod adapter;
pub mod adapters;
pub mod parse;
pub mod shell;
pub mod tree;

/// The schema version [`TestConfig::version`] carries today.
pub const CONFIG_VERSION: u32 = 1;

/// A project's test configuration: its suites. Project discovery writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestConfig {
    #[serde(default = "config_version")]
    pub version: u32,
    #[serde(default)]
    pub suites: Vec<TestSuite>,
}

fn config_version() -> u32 {
    CONFIG_VERSION
}

/// One set of tests in a project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSuite {
    /// Unique in the configuration. The first segment of every test id of the suite's tree.
    pub name: String,
    /// The adapter's id: `pytest`, `go`, `cargo`, `nextest`, `vitest`, `jest`.
    pub adapter: String,
    /// The folder the process starts in, relative to the project root. `""` or `"."` is the root.
    #[serde(default)]
    pub root: String,
    /// Adapter parameters: `module`, `profile`, `args` (extra arguments), `package_manager`.
    #[serde(default)]
    pub params: BTreeMap<String, String>,
    /// Variables added to the process environment. Never secrets.
    #[serde(default)]
    pub vars: BTreeMap<String, String>,
}

/// The level of a node in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    Suite,
    Module,
    File,
    Test,
    Case,
}

/// A file position. `file` is relative to the suite root when the tool gives it so.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub file: String,
    pub line: Option<u32>,
}

/// One node of the tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestItem {
    /// The test id the adapter owns. Opaque to the rest of Kubiq. Unique in a suite.
    pub id: String,
    pub label: String,
    pub kind: ItemKind,
    /// The parent node's id. `None` for a top-level node under the suite.
    pub parent: Option<String>,
    pub location: Option<Location>,
}

/// How one test ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Status {
    Passed,
    Failed,
    Skipped,
    /// The test could not run (a setup error, a crash), as distinct from an assertion failure.
    Errored,
}

/// One test's outcome in a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// The same id the adapter's discovery gives the test.
    pub id: String,
    pub label: String,
    pub status: Status,
    pub duration_ms: Option<u64>,
    pub message: Option<String>,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub location: Option<Location>,
    pub stack: Option<String>,
    pub output: Option<String>,
}

/// Pass, fail, skip and error counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub errored: u32,
}

impl Counts {
    pub fn of(results: &[TestResult]) -> Counts {
        let mut c = Counts::default();
        for r in results {
            match r.status {
                Status::Passed => c.passed += 1,
                Status::Failed => c.failed += 1,
                Status::Skipped => c.skipped += 1,
                Status::Errored => c.errored += 1,
            }
        }
        c
    }

    pub fn total(&self) -> u32 {
        self.passed + self.failed + self.skipped + self.errored
    }
}

/// What a run of one suite targets. "Failed" is resolved to [`Selector::Ids`] by the worker from
/// the last run, so an adapter never reads a tool's own failure cache.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selector {
    All,
    /// Tree node ids: tests, files, modules. The adapter maps each kind to its flags.
    Ids(Vec<String>),
}

/// Run, Debug or Coverage. Phase 0 runs [`Profile::Run`] only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    #[default]
    Run,
    Debug,
    Coverage,
}

/// The closed set of report formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportFormat {
    JunitXml,
    Test2Json,
    JestJson,
    LibtestText,
}

/// Where the report comes from after the process ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReportSource {
    /// The file at the `{report}` path the worker gave the adapter.
    File,
    /// The process's standard output (test2json, libtest text).
    Stdout,
}

/// A command the worker runs through the shell, in the suite's root folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// One shell command line, already quoted with [`shell::quote`].
    pub command: String,
    pub format: ReportFormat,
    pub source: ReportSource,
}

/// Read-only access to the project's files, relative to the project root. The host implements it
/// over the file system. The tests implement it over a map.
pub trait ProjectProbe {
    fn exists(&self, rel: &str) -> bool;
    fn read(&self, rel: &str) -> Option<String>;
    /// The file names (not paths) directly in folder `rel`. Empty when it is no folder.
    fn list(&self, rel: &str) -> Vec<String>;
}

/// A suite an adapter's detection proposes, before any agent runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    pub suite: TestSuite,
    /// Why: "pytest.ini at the root".
    pub reason: String,
}
