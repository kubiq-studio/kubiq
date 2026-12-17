//! The sealed secret parts of object-store connections: an access key pair, a SAS token, a
//! connection string, a client secret.
//!
//! The database family's scheme (`D201`), widened to named parts: one entry per connection in
//! `<config root>/projects/<ulid>/local/data-secrets.toml`, the parts as one JSON object sealed with
//! AES-256-GCM under the **same per-install key** as the database passwords
//! ([`crate::db::secrets`] owns the key and the sealing). The associated data is
//! `kubiq-data:v1:<project id>:<connection id>`, so a ciphertext copied onto another entry fails
//! to open. With the keychain unusable nothing is written, and the parts are held in memory for
//! the run.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_proto::ids::{ProjectId, StoreConnId};
use kubiq_proto::store::SecretState;
use kubiq_store::SecretParts;
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::db::secrets::{self as sealing, Entry, KeySource, SecretsError};
use crate::store::project_dir::ProjectData;

/// The ciphertext file, inside a project's `local/`.
pub const SECRETS_FILE: &str = "data-secrets.toml";

/// The format this Kubiq writes and understands.
pub const SECRETS_VERSION: u32 = 1;

pub fn path(root: &Path, project: ProjectId) -> PathBuf {
    ProjectData::under_config(root, project)
        .local()
        .join(SECRETS_FILE)
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    version: u32,
    #[serde(default, rename = "entry")]
    entries: BTreeMap<String, Entry>,
}

/// The secret parts of every project on this install.
pub struct StoreSecrets {
    root: PathBuf,
    keys: Arc<dyn KeySource>,
    /// Parts held for this run only: the keychain is unusable.
    session: Mutex<HashMap<(ProjectId, StoreConnId), SecretParts>>,
    write: Mutex<()>,
}

impl StoreSecrets {
    pub fn new(root: PathBuf, keys: Arc<dyn KeySource>) -> Self {
        Self {
            root,
            keys,
            session: Mutex::new(HashMap::new()),
            write: Mutex::new(()),
        }
    }

    /// Whether parts are filed for the connection, and whether they open.
    pub fn state(&self, project: ProjectId, id: StoreConnId) -> SecretState {
        if lock(&self.session).contains_key(&(project, id)) {
            return SecretState::Saved;
        }
        let file = self.read_file(project).unwrap_or_default();
        if !file.entries.contains_key(&id.to_string()) {
            return SecretState::None;
        }
        match self.parts(project, id) {
            Some(_) => SecretState::Saved,
            None => SecretState::Missing,
        }
    }

    /// The parts, for a connection about to be opened. `None`: nothing filed, or it does not open.
    pub fn parts(&self, project: ProjectId, id: StoreConnId) -> Option<SecretParts> {
        if let Some(held) = lock(&self.session).get(&(project, id)) {
            return Some(held.clone());
        }
        let file = self.read_file(project).ok()?;
        let entry = file.entries.get(&id.to_string())?;
        let key = sealing::read_key(self.keys.as_ref())?;
        let plain = sealing::open(&key, &aad(project, id), entry)?;
        serde_json::from_str(&plain).ok()
    }

    /// File the parts, sealed. An unusable keychain holds them for the run.
    pub fn set(
        &self,
        project: ProjectId,
        id: StoreConnId,
        parts: &SecretParts,
    ) -> Result<SecretState, SecretsError> {
        let _guard = lock(&self.write);
        if self.keys.usable().is_err() {
            lock(&self.session).insert((project, id), parts.clone());
            return Ok(SecretState::Saved);
        }
        let mut file = self.read_file(project)?;
        let (key, fresh) = sealing::key_or_create(self.keys.as_ref())?;
        if fresh {
            file.entries.clear();
        }
        let plain = serde_json::to_string(parts).map_err(std::io::Error::other)?;
        file.entries.insert(
            id.to_string(),
            sealing::seal(&key, &aad(project, id), &plain)?,
        );
        self.write_file(project, &file)?;
        lock(&self.session).remove(&(project, id));
        Ok(SecretState::Saved)
    }

    /// Forget a connection's parts everywhere.
    pub fn forget(&self, project: ProjectId, id: StoreConnId) -> Result<(), SecretsError> {
        let _guard = lock(&self.write);
        lock(&self.session).remove(&(project, id));
        let Ok(mut file) = self.read_file(project) else {
            return Ok(());
        };
        if file.entries.remove(&id.to_string()).is_some() {
            self.write_file(project, &file)?;
        }
        Ok(())
    }

    fn read_file(&self, project: ProjectId) -> Result<SecretsFile, SecretsError> {
        let file = path(&self.root, project);
        let raw = match std::fs::read_to_string(&file) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(SecretsFile::default());
            }
            Err(error) => return Err(error.into()),
        };
        match toml::from_str::<SecretsFile>(&raw) {
            Ok(parsed) if parsed.version > SECRETS_VERSION => Err(SecretsError::TooNew {
                path: file,
                found: parsed.version,
            }),
            Ok(parsed) => Ok(parsed),
            Err(error) => {
                tracing::warn!("ignoring an unreadable {}: {error}", file.display());
                Ok(SecretsFile::default())
            }
        }
    }

    fn write_file(&self, project: ProjectId, file: &SecretsFile) -> Result<(), SecretsError> {
        let file = SecretsFile {
            version: SECRETS_VERSION,
            entries: file.entries.clone(),
        };
        let body = toml::to_string_pretty(&file).map_err(std::io::Error::other)?;
        write_atomic(&path(&self.root, project), body.as_bytes())?;
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The associated data: a ciphertext is good for exactly one project's one connection.
pub(crate) fn aad(project: ProjectId, id: StoreConnId) -> String {
    format!("kubiq-data:v1:{project}:{id}")
}
