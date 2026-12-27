//! Where the secrets of the spaces are kept, for the power `secrets`.

use std::sync::Arc;

use kubiq_spaces::secrets as engine;
use kubiq_spaces::services::Caller;

use super::Shared;

const NOT_BUILT: &str = "secrets is not built yet.";

pub struct Vault {
    _shared: Arc<Shared>,
}

impl Vault {
    pub fn new(shared: Arc<Shared>) -> Vault {
        Vault { _shared: shared }
    }
}

impl engine::Vault for Vault {
    fn get(&self, _: &Caller, _: &str) -> Result<Option<String>, String> {
        Err(NOT_BUILT.into())
    }
    fn set(&self, _: &Caller, _: &str, _: &str) -> Result<(), String> {
        Err(NOT_BUILT.into())
    }
    fn delete(&self, _: &Caller, _: &str) -> Result<(), String> {
        Err(NOT_BUILT.into())
    }
}
