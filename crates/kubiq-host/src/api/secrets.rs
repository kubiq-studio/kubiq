//! The sealed API secrets, in `local/api-secrets.toml`.
//!
//! The database family's scheme (`D201`): AES-256-GCM under the **same per-install key**
//! ([`crate::db::secrets`] owns the key and the sealing). The associated data is
//! `kubiq-api:v1:<project>:<source>:<environment>:<name>`, so a ciphertext copied onto another
//! entry does not open. If the keychain is unusable, nothing is written and the value is held in
//! memory for the run.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use kubiq_proto::ids::{ApiSourceId, ProjectId};
use serde::{Deserialize, Serialize};

use crate::atomic::write_atomic;
use crate::db::secrets::{self as sealing, Entry, KeySource, SecretsError};
use crate::store::project_dir::ProjectData;

/// The format this Kubiq writes and understands.
const SECRETS_VERSION: u32 = 1;

/// The file, always under the config root.
pub fn path(root: &Path, project: ProjectId) -> PathBuf {
    ProjectData::under_config(root, project).api_secrets()
}

/// Which secret.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    pub source: ApiSourceId,
    pub environment: String,
    pub name: String,
}

impl Key {
    fn aad(&self, project: ProjectId) -> String {
        format!(
            "kubiq-api:v1:{project}:{}:{}:{}",
            self.source, self.environment, self.name
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Row {
    #[serde(flatten)]
    key: Key,
    sealed: Entry,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct SecretsFile {
    version: u32,
    #[serde(default, rename = "secret")]
    secrets: Vec<Row>,
}

/// A secret with its value. No `Debug`: a log line must not hold it.
pub struct Held {
    pub key: Key,
    pub value: String,
}

/// The API secrets of every project on this install.
pub struct ApiSecrets {
    root: PathBuf,
    keys: Arc<dyn KeySource>,
    /// Values for this run only: the keychain is unusable.
    session: Mutex<HashMap<(ProjectId, Key), String>>,
    write: Mutex<()>,
}

impl ApiSecrets {
    pub fn new(root: PathBuf, keys: Arc<dyn KeySource>) -> Self {
        Self {
            root,
            keys,
            session: Mutex::new(HashMap::new()),
            write: Mutex::new(()),
        }
    }

    /// Each secret of a source that has a value which opens.
    pub fn held(&self, project: ProjectId, source: ApiSourceId) -> Vec<Held> {
        let mut out: Vec<Held> = lock(&self.session)
            .iter()
            .filter(|((held, key), _)| *held == project && key.source == source)
            .map(|((_, key), value)| Held {
                key: key.clone(),
                value: value.clone(),
            })
            .collect();
        let file = self.read_file(project).unwrap_or_else(|error| {
            tracing::warn!("the API secrets are unreadable: {error}");
            SecretsFile::default()
        });
        let mut rows = file
            .secrets
            .into_iter()
            .filter(|row| row.key.source == source)
            .peekable();
        // The keychain is asked only when there is something to open.
        if rows.peek().is_none() {
            return out;
        }
        let Some(key) = sealing::read_key(self.keys.as_ref()) else {
            return out;
        };
        for row in rows {
            if out.iter().any(|held| held.key == row.key) {
                continue;
            }
            if let Some(value) = sealing::open(&key, &row.key.aad(project), &row.sealed) {
                out.push(Held {
                    key: row.key,
                    value,
                });
            }
        }
        out
    }

    pub fn set(&self, project: ProjectId, secret: Held) -> Result<(), SecretsError> {
        let _guard = lock(&self.write);
        let Held { key, value } = secret;
        if self.keys.usable().is_err() {
            lock(&self.session).insert((project, key), value);
            return Ok(());
        }
        let mut file = self.read_file(project)?;
        let (seal, fresh) = sealing::key_or_create(self.keys.as_ref())?;
        if fresh {
            file.secrets.clear();
        }
        let sealed = sealing::seal(&seal, &key.aad(project), &value)?;
        file.secrets.retain(|row| row.key != key);
        file.secrets.push(Row {
            key: key.clone(),
            sealed,
        });
        self.write_file(project, file)?;
        lock(&self.session).remove(&(project, key));
        Ok(())
    }

    /// Forget each secret of a source that `which` names.
    pub fn forget(
        &self,
        project: ProjectId,
        source: ApiSourceId,
        which: impl Fn(&Key) -> bool,
    ) -> Result<(), SecretsError> {
        let _guard = lock(&self.write);
        let gone = |key: &Key| key.source == source && which(key);
        lock(&self.session).retain(|(held, key), _| *held != project || !gone(key));
        let mut file = self.read_file(project)?;
        let before = file.secrets.len();
        file.secrets.retain(|row| !gone(&row.key));
        if file.secrets.len() != before {
            self.write_file(project, file)?;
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
            Err(_) => {
                // The values can be typed again, so an unreadable file is read as none.
                tracing::warn!("ignoring an unreadable {}", file.display());
                Ok(SecretsFile::default())
            }
        }
    }

    fn write_file(&self, project: ProjectId, mut file: SecretsFile) -> Result<(), SecretsError> {
        file.version = SECRETS_VERSION;
        let body = toml::to_string_pretty(&file).map_err(std::io::Error::other)?;
        write_atomic(&path(&self.root, project), body.as_bytes())?;
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
