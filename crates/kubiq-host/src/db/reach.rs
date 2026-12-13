//! The saved connections as an edition's host-side code reaches them (`D265`): read-only, with the
//! sealed password opened and the SSH tunnel up, so an edition never asks for a password the base
//! already holds.
//!
//! [`DbReach`] is a cloneable handle on the same service [`Db`](super::Db) is. It is handed to an
//! extension handler in [`crate::ext::Ctx`] and **never crosses the bus**: a password stays on the
//! host. It reads every saved connection, whatever its agent access, because an edition's
//! handler acts for the user in a window, not for an agent. [`DbReach::open`] **blocks**, so a
//! handler calls it on a thread of its own.

use std::path::Path;
use std::sync::Arc;

use kubiq_db::conn::{ConnectionConfig, DbKind};
use kubiq_db::driver::{self, Connection};
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::DbFailure;
use kubiq_proto::ids::{DbConnId, ProjectId};

use super::Inner;
use super::session::{self, Origin};
use super::tunnel::Tunnel;

/// One saved connection, without its secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReachConn {
    pub id: DbConnId,
    pub name: String,
    pub kind: DbKind,
    /// The configured database, if the connection names one.
    pub database: Option<String>,
    pub read_only: bool,
    /// The PostgreSQL advanced mode is in effect.
    pub advanced: bool,
}

/// A connection dialled as the base dials it. Dropping it closes the connection and ends the
/// tunnel.
pub struct Opened {
    /// The live connection, on the configured database.
    pub connection: Box<dyn Connection>,
    /// The server's version string.
    pub server: String,
    /// The config as dialled: the password filled in, and a tunnel's local host and port in place
    /// of the server's. Credential material: never log it and never send it to a window.
    pub config: ConnectionConfig,
    /// Held so the tunnel lives as long as this value.
    _tunnel: Option<Tunnel>,
}

impl Opened {
    /// One more connection through the same route, on `database` (`None`: the configured one).
    pub fn connect(&self, database: Option<&str>) -> Result<Box<dyn Connection>, DbFailure> {
        let mut config = self.config.clone();
        if let Some(database) = database {
            config.database = Some(database.to_string());
        }
        driver::connect(&config).map_err(|error| super::jobs::failure(&error))
    }
}

/// The read-only handle. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct DbReach {
    inner: Arc<Inner>,
}

impl DbReach {
    pub(super) fn new(inner: Arc<Inner>) -> Self {
        Self { inner }
    }

    /// The project's saved connections, in saved order.
    pub fn connections(&self, project: ProjectId, project_path: &Path) -> Vec<ReachConn> {
        self.inner
            .load(project, project_path)
            .into_iter()
            .map(|c| ReachConn {
                id: c.id,
                name: c.config.name,
                kind: c.config.kind,
                database: c.config.database,
                read_only: c.config.read_only,
                advanced: c.advanced,
            })
            .collect()
    }

    /// Dial `conn`: the sealed password opened, the SSH tunnel up. **Blocks** until the server
    /// answers or the dial fails. A password the host does not hold is `NeedsPassword`: the user
    /// types it once in the explorer, and every later call finds it.
    pub fn open(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: DbConnId,
    ) -> Result<Opened, DbFailure> {
        let inner = &self.inner;
        let origin = Origin {
            project,
            conn,
            session: None,
            reply: Mailbox::nowhere(),
            project_path: project_path.to_path_buf(),
            files: inner.files(project),
            secrets: inner.secrets.clone(),
            runs: inner.runs.clone(),
            ssh: inner.ssh.clone(),
            config_root: inner.root.clone(),
            closed: Default::default(),
            announce: false,
            dialled: None,
        };
        let (connection, tunnel, server, config) = session::dial(&origin)?;
        Ok(Opened {
            connection,
            server,
            config,
            _tunnel: tunnel,
        })
    }
}
