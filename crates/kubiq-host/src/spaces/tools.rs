//! The tools of the MCP servers of Kubiq, for the power `tools` of a space.

use std::sync::Arc;

use kubiq_spaces::powers::CallError;
use kubiq_spaces::services::Caller;
use kubiq_spaces::tools::{Tool, ToolHost};
use serde_json::Value;

use super::Shared;

pub struct Tools {
    _shared: Arc<Shared>,
}

impl Tools {
    pub fn new(shared: Arc<Shared>) -> Tools {
        Tools { _shared: shared }
    }
}

impl ToolHost for Tools {
    fn describe(&self, _: &str, _: &str) -> Option<Tool> {
        None
    }
    fn call(
        &self,
        _: &Caller,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: &Value,
    ) -> Result<Value, CallError> {
        Err(CallError::fail("tools.call is not built yet."))
    }
}
