//! What this machine says about an environment, in `local/api-values.toml`: its own values, the
//! protected mark, the certificate choices, and the origins that each secret may reach.
//!
//! Nothing here is shared, so a pull request cannot allow an origin or remove a mark.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kubiq_proto::ids::ApiSourceId;
use serde::{Deserialize, Serialize};

use super::store::{API_VERSION, read, write};
use crate::store::StoreError;

/// One environment of one source, by name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvValues {
    pub source: ApiSourceId,
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verify_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_file: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, String>,
    /// By the name of a secret that has its value in **this** environment.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub origins: BTreeMap<String, BTreeSet<String>>,
}

impl EnvValues {
    pub fn new(source: ApiSourceId, name: &str) -> Self {
        Self {
            source,
            name: name.to_string(),
            protected: false,
            verify_off: false,
            ca_file: None,
            values: BTreeMap::new(),
            origins: BTreeMap::new(),
        }
    }

    pub fn allows(&self, secret: &str, origin: &str) -> bool {
        self.origins
            .get(secret)
            .is_some_and(|allowed| allowed.contains(origin))
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Values {
    version: u32,
    #[serde(default, rename = "environment", skip_serializing_if = "Vec::is_empty")]
    environments: Vec<EnvValues>,
}

impl Values {
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        Ok(read::<Self>(path)?.unwrap_or_default())
    }

    /// Change the file through `change`. A file that cannot be read is not written.
    pub fn edit(path: &Path, change: impl FnOnce(&mut Self)) -> Result<(), StoreError> {
        let mut held = Self::load(path)?;
        change(&mut held);
        held.version = API_VERSION;
        held.environments
            .retain(|env| *env != EnvValues::new(env.source, &env.name));
        write(path, &held)
    }

    /// What is held, or the defaults.
    pub fn of(&self, source: ApiSourceId, name: &str) -> EnvValues {
        self.environments
            .iter()
            .find(|env| env.source == source && env.name == name)
            .cloned()
            .unwrap_or_else(|| EnvValues::new(source, name))
    }

    pub fn entry(&mut self, source: ApiSourceId, name: &str) -> &mut EnvValues {
        let at = self
            .environments
            .iter()
            .position(|env| env.source == source && env.name == name)
            .unwrap_or_else(|| {
                self.environments.push(EnvValues::new(source, name));
                self.environments.len() - 1
            });
        &mut self.environments[at]
    }

    pub fn remove(&mut self, source: ApiSourceId, name: &str) {
        self.environments
            .retain(|env| env.source != source || env.name != name);
    }
}
