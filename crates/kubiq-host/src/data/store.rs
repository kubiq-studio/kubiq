//! A project's saved object-store connections, as two TOML files.
//!
//! - `data.toml`, on the shared side of the project's data directory (it follows the project's
//!   storage mode, as `db.toml` does): id, name, driver, params, auth option, read-only, and the
//!   credential's *kind*. A team shares it.
//! - `<config root>/projects/<ulid>/local/data-local.toml`, this machine's: the SSH profile id or
//!   the Kubiq connection id a credential names, the choice of the ambient credential (`ambient`),
//!   and the agent access (`agent`). Neither id means anything on a teammate's machine, as the
//!   database family's `ssh` does not. A shared `cred = "ambient"` binds only with the local
//!   `ambient = true` (`D291`), so a shared file never makes this machine send its own sign-in.
//!   What an agent may touch is this machine's choice, as `db-agents.toml` is.
//!
//! **Neither file holds a secret.** [`scrub`] drops every parameter that names one, whatever the
//! caller handed over; the secret parts live sealed in [`super::secrets`]. `db/store.rs`'s
//! conventions: `version` at the top, a missing file read as empty, written atomically, a file
//! from a newer Kubiq refused and never overwritten.
//!
//! The shared file is not `storage.toml`: that name is the project directory's storage pointer
//! (`project_dir::POINTER`) under the config root.

use std::path::{Path, PathBuf};

use kubiq_proto::ids::{ConnectionId, ProjectId, SshProfileId, StoreConnId};
use kubiq_proto::store::{CredentialRef, Params, StoreAgentAccess, StoreConnection};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::atomic::{preserve_aside, write_atomic};
use crate::store::StoreError;
use crate::store::project_dir::{ProjectData, ProjectDirs};

/// The format this Kubiq writes and understands, of both files.
pub const DATA_VERSION: u32 = 1;

/// The shared list, in the project's data directory.
pub const LIST_FILE: &str = "data.toml";

/// The machine-local half, under the project's `local/`.
pub const LOCAL_FILE: &str = "data-local.toml";

/// Parameter keys that carry secret material, whatever the driver. Dropped, never written.
const SECRET_PARAMS: &[&str] = &[
    "password",
    "secret",
    "secret_access_key",
    "session_token",
    "account_key",
    "sas",
    "sas_token",
    "token",
    "client_secret",
    "connection_string",
];

/// The two files a project's object-store connections are kept in.
#[derive(Clone, Debug)]
pub struct Files {
    pub list: PathBuf,
    pub local: PathBuf,
}

impl Files {
    pub fn of(root: &Path, dirs: &ProjectDirs, project: ProjectId) -> Self {
        Self {
            list: dirs.data(project).dir().join(LIST_FILE),
            local: ProjectData::under_config(root, project)
                .local()
                .join(LOCAL_FILE),
        }
    }
}

/// One loaded connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    pub conn: StoreConnection,
    /// The shared file names a credential kind (SSH profile, Kubiq connection) whose local half
    /// this machine does not have: a teammate's connection. `conn.cred` is then `None`.
    pub unbound: bool,
}

/// The credential's kind, as the shared file holds it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CredKind {
    #[default]
    None,
    Sealed,
    SshProfile,
    Connection,
    Ambient,
}

#[derive(Debug, Serialize, Deserialize)]
struct SharedRow {
    id: StoreConnId,
    name: String,
    driver: String,
    #[serde(default)]
    auth: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    read_only: bool,
    #[serde(default)]
    cred: CredKind,
    #[serde(default, skip_serializing_if = "Params::is_empty")]
    params: Params,
}

#[derive(Debug, Serialize, Deserialize)]
struct LocalRow {
    id: StoreConnId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<SshProfileId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection: Option<ConnectionId>,
    /// This machine chose the ambient credential (the Azure CLI, the AWS chain). The shared
    /// file's `cred = "ambient"` alone does not bind it: a shared file must not make this
    /// machine send its own sign-in (`D291`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    ambient: bool,
    /// What agents may do with it: this machine's choice, as `db-agents.toml` is the database
    /// family's.
    #[serde(default, skip_serializing_if = "is_none_access")]
    agent: StoreAgentAccess,
}

fn is_none_access(access: &StoreAgentAccess) -> bool {
    *access == StoreAgentAccess::None
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ListFile {
    version: u32,
    #[serde(default, rename = "connection", skip_serializing_if = "Vec::is_empty")]
    connections: Vec<SharedRow>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LocalFile {
    version: u32,
    #[serde(default, rename = "connection", skip_serializing_if = "Vec::is_empty")]
    connections: Vec<LocalRow>,
}

/// The one place that says which half of a connection goes in which file.
fn split(conn: &StoreConnection) -> (SharedRow, Option<LocalRow>) {
    let (cred, ssh, connection) = match &conn.cred {
        CredentialRef::None => (CredKind::None, None, None),
        CredentialRef::Sealed => (CredKind::Sealed, None, None),
        CredentialRef::Ambient => (CredKind::Ambient, None, None),
        CredentialRef::SshProfile(id) => (CredKind::SshProfile, Some(*id), None),
        CredentialRef::Connection(id) => (CredKind::Connection, None, Some(*id)),
    };
    let ambient = cred == CredKind::Ambient;
    let local =
        (ssh.is_some() || connection.is_some() || ambient || conn.agent != StoreAgentAccess::None)
            .then_some(LocalRow {
                id: conn.id,
                ssh,
                connection,
                ambient,
                agent: conn.agent,
            });
    let shared = SharedRow {
        id: conn.id,
        name: conn.name.clone(),
        driver: conn.driver.clone(),
        auth: conn.auth.clone(),
        read_only: conn.read_only,
        cred,
        params: conn.params.clone(),
    };
    (shared, local)
}

/// [`split`]'s inverse.
fn join(shared: SharedRow, local: Option<&LocalRow>) -> Stored {
    let (cred, unbound) = match shared.cred {
        CredKind::None => (CredentialRef::None, false),
        CredKind::Sealed => (CredentialRef::Sealed, false),
        CredKind::Ambient if local.is_some_and(|l| l.ambient) => (CredentialRef::Ambient, false),
        CredKind::Ambient => (CredentialRef::None, true),
        CredKind::SshProfile => match local.and_then(|l| l.ssh) {
            Some(id) => (CredentialRef::SshProfile(id), false),
            None => (CredentialRef::None, true),
        },
        CredKind::Connection => match local.and_then(|l| l.connection) {
            Some(id) => (CredentialRef::Connection(id), false),
            None => (CredentialRef::None, true),
        },
    };
    Stored {
        conn: StoreConnection {
            id: shared.id,
            name: shared.name,
            driver: shared.driver,
            params: shared.params,
            auth: shared.auth,
            cred,
            read_only: shared.read_only,
            agent: local.map(|l| l.agent).unwrap_or_default(),
        },
        unbound,
    }
}

/// Drop every parameter that names a secret: the generic names, and `extra` (the driver's own
/// secret part keys). Case-insensitive.
pub fn scrub(params: &mut Params, extra: &[String]) {
    params.retain(|key, _| {
        !SECRET_PARAMS.iter().any(|s| key.eq_ignore_ascii_case(s))
            && !extra.iter().any(|s| key.eq_ignore_ascii_case(s))
    });
}

/// A project's connections. A missing file is no connections; one that does not parse is moved
/// aside and reported. The local half is best-effort: unreadable, every SSH or Kubiq connection
/// credential reads unbound.
pub fn load(files: &Files) -> Result<Vec<Stored>, StoreError> {
    let shared = read::<ListFile>(&files.list)?.unwrap_or_default();
    let local = read::<LocalFile>(&files.local)
        .unwrap_or_else(|error| {
            tracing::warn!("the object-store local settings are unreadable: {error}");
            None
        })
        .unwrap_or_default();
    Ok(shared
        .connections
        .into_iter()
        .map(|mut row| {
            // A hand-edited file may carry a secret; it is not honoured.
            scrub(&mut row.params, &[]);
            let id = row.id;
            join(row, local.connections.iter().find(|l| l.id == id))
        })
        .collect())
}

/// Write a project's whole connection list, scrubbed: the shared file, then the local one.
pub fn save(files: &Files, conns: &[StoreConnection]) -> Result<(), StoreError> {
    let mut shared = ListFile {
        version: DATA_VERSION,
        connections: Vec::new(),
    };
    let mut local = LocalFile {
        version: DATA_VERSION,
        connections: Vec::new(),
    };
    for conn in conns {
        let (mut row, half) = split(conn);
        scrub(&mut row.params, &[]);
        shared.connections.push(row);
        local.connections.extend(half);
    }
    write(&files.list, &shared)?;
    write(&files.local, &local)
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, StoreError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StoreError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
    };
    check_version(path, &raw)?;
    toml::from_str::<T>(&raw)
        .map(Some)
        .map_err(|error| StoreError::Parse {
            path: path.to_path_buf(),
            preserved_as: preserve_aside(path, chrono::Utc::now()).ok(),
            message: error.to_string(),
        })
}

fn write<T: Serialize>(path: &Path, file: &T) -> Result<(), StoreError> {
    if let Ok(raw) = std::fs::read_to_string(path) {
        check_version(path, &raw)?;
    }
    let body = toml::to_string_pretty(file).map_err(|error| StoreError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::other(error),
    })?;
    write_atomic(path, body.as_bytes()).map_err(|source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn check_version(path: &Path, raw: &str) -> Result<(), StoreError> {
    #[derive(Deserialize)]
    struct Probe {
        #[serde(default)]
        version: u32,
    }
    match toml::from_str::<Probe>(raw) {
        Ok(Probe { version }) if version > DATA_VERSION => Err(StoreError::UnknownVersion {
            path: path.to_path_buf(),
            found: version,
            supported: DATA_VERSION,
        }),
        _ => Ok(()),
    }
}
