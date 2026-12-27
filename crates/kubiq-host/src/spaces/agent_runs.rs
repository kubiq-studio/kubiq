//! The agents that a space starts and writes to, for the power `agents`.

use std::sync::Arc;
use std::time::Duration;

use kubiq_spaces::agent_runs::{AgentHost, News, Start};
use kubiq_spaces::powers::CallError;
use kubiq_spaces::services::Caller;

use super::Shared;

pub struct Agents {
    _shared: Arc<Shared>,
}

impl Agents {
    pub fn new(shared: Arc<Shared>) -> Agents {
        Agents { _shared: shared }
    }
}

fn not_built<T>() -> Result<T, CallError> {
    Err(CallError::fail("agents is not built yet."))
}

impl AgentHost for Agents {
    fn start(&self, _: &Caller, _: &Start) -> Result<String, CallError> {
        not_built()
    }
    fn send(&self, _: &Caller, _: &str, _: &str, _: &str) -> Result<(), CallError> {
        not_built()
    }
    fn cancel(&self, _: &Caller, _: &str, _: &str) -> Result<(), CallError> {
        not_built()
    }
    fn stop(&self, _: &Caller, _: &str) -> Result<(), CallError> {
        not_built()
    }
    fn next(&self, _: &str, _: u64, _: Duration) -> Result<News, CallError> {
        not_built()
    }
}
