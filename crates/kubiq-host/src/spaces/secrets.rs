//! Where the secrets of the spaces are kept, for the power `secrets`: the secret store of the
//! platform, where the credentials of the connections are too. A call can wait for the keychain, so
//! it runs on the thread of a call and never on the run loop.

use std::sync::Arc;

use kubiq_spaces::secrets as engine;
use kubiq_spaces::services::Caller;

use crate::connectors::store::Store;

/// The reason of the store can hold a path, so the space gets these words alone.
const NO_STORE: &str = "the keychain of this system is not available, or it is locked. Kubiq keeps a secret nowhere else.";

pub struct Vault {
    store: Arc<Store>,
}

impl Vault {
    pub fn new(store: Arc<Store>) -> Vault {
        Vault { store }
    }

    fn put(&self, caller: &Caller, name: &str, value: Option<&str>) -> Result<(), String> {
        let done = self.store.set_space_secret(&caller.identity, name, value);
        done.map_err(|_| NO_STORE.into())
    }
}

impl engine::Vault for Vault {
    fn usable(&self) -> Result<(), String> {
        self.store.usable().map_err(|_| NO_STORE.into())
    }
    fn get(&self, caller: &Caller, name: &str) -> Result<Option<String>, String> {
        let value = self.store.space_secret(&caller.identity, name);
        value.map_err(|_| NO_STORE.into())
    }
    fn set(&self, caller: &Caller, name: &str, value: &str) -> Result<(), String> {
        self.usable()?;
        self.put(caller, name, Some(value))
    }
    fn delete(&self, caller: &Caller, name: &str) -> Result<(), String> {
        self.put(caller, name, None)
    }
}

#[cfg(test)]
mod tests {
    use agent_manager::credentials::MemorySecretStore;
    use kubiq_spaces::secrets::Vault as _;

    use super::*;

    fn caller(identity: &str) -> Caller {
        Caller {
            space: "a.b".into(),
            name: "A".into(),
            identity: identity.into(),
        }
    }

    #[test]
    fn a_value_is_for_one_source_of_code() {
        let vault = Vault::new(Arc::new(Store::with_secrets(Box::new(
            MemorySecretStore::new(),
        ))));
        let (one, two) = (caller("a.b/1"), caller("a.b/2"));
        vault.usable().unwrap();
        vault.set(&one, "key", "value").unwrap();
        assert_eq!(vault.get(&one, "key").unwrap().as_deref(), Some("value"));
        assert_eq!(vault.get(&two, "key").unwrap(), None);
        vault.delete(&two, "key").unwrap();
        assert!(vault.get(&one, "key").unwrap().is_some());
        vault.delete(&one, "key").unwrap();
        assert_eq!(vault.get(&one, "key").unwrap(), None);
    }
}
