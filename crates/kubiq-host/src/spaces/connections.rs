//! The connections of the user, for the power `connections` of a space.

use std::sync::Arc;

use kubiq_spaces::connections::{self as engine, Connection, Incoming, Outgoing};
use kubiq_spaces::powers::CallError;

use super::Shared;

pub struct Connections {
    _shared: Arc<Shared>,
}

impl Connections {
    pub fn new(shared: Arc<Shared>) -> Connections {
        Connections { _shared: shared }
    }
}

impl engine::Connections for Connections {
    fn list(&self) -> Result<Vec<Connection>, String> {
        Ok(Vec::new())
    }
    fn fetch(&self, _: &str, _: Outgoing) -> Result<Incoming, CallError> {
        Err(CallError::fail("connections.fetch is not built yet."))
    }
}
