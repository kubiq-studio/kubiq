//! The adapter seam: one test tool, as code. The base set is [`crate::adapters::base`]. An edition
//! or a spike adds one through `kubiq_app::Contributions::test_adapters`.

use std::sync::Arc;

use crate::{Detection, Invocation, ProjectProbe, Selector, TestItem, TestSuite};

/// What an adapter reads from the host when it plans a command.
#[derive(Clone, Debug, Default)]
pub struct PlanContext {
    /// The Python interpreter the environment resolver picked for the suite root, if any.
    pub python: Option<String>,
}

/// One test tool.
pub trait Adapter: Send + Sync {
    /// The stable id a [`TestSuite::adapter`] names: `pytest`, `go`, `cargo`, `nextest`, `vitest`,
    /// `jest`.
    fn id(&self) -> &'static str;
    /// The name a person reads: "pytest", "cargo nextest".
    fn label(&self) -> &'static str;
    /// The suites this tool has in the project. Empty when the tool is absent.
    fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection>;
    /// The listing command, run in the suite root. `None` when the tree comes from results only.
    fn discover_command(&self, suite: &TestSuite, ctx: &PlanContext) -> Option<String>;
    /// The tree from the listing command's standard output. Ids are the ones
    /// [`Adapter::run_command`] accepts and the parser gives back.
    fn parse_discovery(&self, suite: &TestSuite, stdout: &str) -> Result<Vec<TestItem>, String>;
    /// The run command for `selector`. `report` is the absolute path of the file the worker reads
    /// after the run when the invocation's source is a file.
    fn run_command(
        &self,
        suite: &TestSuite,
        selector: &Selector,
        report: &str,
        ctx: &PlanContext,
    ) -> Result<Invocation, String>;
}

/// The adapters a host knows, in order. Detection runs them in this order.
#[derive(Clone, Default)]
pub struct Registry {
    adapters: Vec<Arc<dyn Adapter>>,
}

impl Registry {
    /// The base set.
    pub fn with_defaults() -> Registry {
        Registry {
            adapters: crate::adapters::base(),
        }
    }

    /// Add an adapter. One with an id already present replaces it.
    pub fn add(&mut self, adapter: Arc<dyn Adapter>) {
        self.adapters.retain(|a| a.id() != adapter.id());
        self.adapters.push(adapter);
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn Adapter>> {
        self.adapters.iter().find(|a| a.id() == id)
    }

    pub fn all(&self) -> &[Arc<dyn Adapter>] {
        &self.adapters
    }

    /// Every adapter's detection, in registry order.
    pub fn detect(&self, probe: &dyn ProjectProbe) -> Vec<Detection> {
        self.adapters.iter().flat_map(|a| a.detect(probe)).collect()
    }
}
