//! The saved connections as an edition's host-side code reaches them (`D265`): read-only, with the
//! sealed password opened and the SSH tunnel up, so an edition never asks for a password the base
//! already holds.
//!
//! [`DbReach`] is a cloneable handle on the same service [`Db`](super::Db) is. It is handed to an
//! extension handler in [`crate::ext::Ctx`] and **never crosses the bus**: a password stays on the
//! host. It reads every saved connection, whatever its agent access, because an edition's
//! handler acts for the user in a window, not for an agent. [`DbReach::open`] **blocks**, so a
//! handler calls it on a thread of its own.
//!
//! An [`Opened`] is closed when its saved connection is edited, deleted or disconnected: the
//! service moves the connection's reach generation on, and every [`Opened`] of an older
//! generation then refuses further use with `Disconnected`. A **read-only** connection is dialled
//! from its read-only config, so the driver runs every `query` and `execute` read-only (layer 2
//! in `kubiq_db::driver`) and a PostgreSQL session has `default_transaction_read_only` on.
//! The handler runs no layer-1 check: it must not call a method the driver does not guard
//! (`signal_backend`, `copy_in`) on an [`Opened`] whose [`Opened::read_only`] is true.

use std::path::Path;
use std::sync::Arc;

use kubiq_db::conn::{ConnectionConfig, DbKind};
use kubiq_db::driver::{self, Connection};
use kubiq_proto::bus::Mailbox;
use kubiq_proto::db::{AdminFeature, DbFailure, DbFailureKind};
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
    /// The advanced mode is in effect and serves an edition's features
    /// ([`AdminFeature::Extensions`]): so far, an advanced PostgreSQL connection only. An
    /// advanced SQL Server connection reads `false` here, so an edition's PostgreSQL handler
    /// never runs on it.
    pub advanced: bool,
}

/// A connection dialled as the base dials it. Dropping it closes the connection. The SSH tunnel
/// ends when the last [`Opened`] that shares it is dropped.
pub struct Opened {
    connection: Box<dyn Connection>,
    server: String,
    /// The config as dialled: the password filled in, and a tunnel's local host and port in place
    /// of the server's. Credential material: it never leaves this value.
    config: ConnectionConfig,
    advanced: bool,
    /// Shared with every [`Opened`] that [`Opened::connect`] makes, so no connection outlives
    /// the tunnel it runs through.
    tunnel: Option<Arc<Tunnel>>,
    inner: Arc<Inner>,
    conn: DbConnId,
    /// The connection's reach generation when this was dialled.
    generation: u64,
}

impl Opened {
    /// The live connection, on the configured database. `Disconnected` once the saved connection
    /// was edited, deleted or disconnected.
    pub fn connection(&mut self) -> Result<&mut dyn Connection, DbFailure> {
        self.check()?;
        Ok(&mut *self.connection)
    }

    /// The server's version string.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// The saved connection is read-only (module docs).
    pub fn read_only(&self) -> bool {
        self.config.read_only
    }

    /// The advanced mode is in effect and serves an edition's features ([`ReachConn::advanced`]).
    pub fn advanced(&self) -> bool {
        self.advanced
    }

    /// The config as dialled, without the password. A tunnel's local host and port stand in place
    /// of the server's.
    pub fn config(&self) -> ConnectionConfig {
        ConnectionConfig {
            password: None,
            ..self.config.clone()
        }
    }

    /// A command for the PostgreSQL client tool `bin` on this connection, as the base's backup
    /// runner makes one: no `PG*` variable of the host's environment, no console window, and the
    /// password in `PGPASSWORD` on the child's environment only. The password never leaves the
    /// host and never goes on the command line. Pair it with
    /// `kubiq_db::pg::dump::Endpoint::of(&self.config(), database)` for the arguments.
    pub fn tool_command(&self, bin: &Path) -> std::process::Command {
        super::utility::tool_command_with(bin, self.config.password.as_deref())
    }

    /// Whether a password goes on a tool's environment ([`Opened::tool_command`]): a preview
    /// shows it masked.
    pub fn has_password(&self) -> bool {
        self.config.password.is_some()
    }

    /// The saved connection was edited, deleted or disconnected since this was dialled.
    pub fn is_closed(&self) -> bool {
        self.inner.reach_generation(self.conn) != self.generation
    }

    /// One more connection through the same route and tunnel, on `database` (`None`: the
    /// configured one). **Blocks** until the server answers.
    pub fn connect(&self, database: Option<&str>) -> Result<Opened, DbFailure> {
        self.check()?;
        let mut config = self.config.clone();
        if let Some(database) = database {
            config.database = Some(database.to_string());
        }
        let connection = driver::connect(&config).map_err(|error| super::jobs::failure(&error))?;
        Ok(Opened {
            connection,
            server: self.server.clone(),
            config,
            advanced: self.advanced,
            tunnel: self.tunnel.clone(),
            inner: self.inner.clone(),
            conn: self.conn,
            generation: self.generation,
        })
    }

    fn check(&self) -> Result<(), DbFailure> {
        if self.is_closed() {
            return Err(DbFailure::new(
                DbFailureKind::Disconnected,
                "the connection was edited, deleted or disconnected",
            ));
        }
        Ok(())
    }
}

/// Whether a stored `advanced` switch on an engine of `kind` reaches an edition's handlers.
pub(super) fn serves_extensions(advanced: bool, kind: DbKind) -> bool {
    advanced && AdminFeature::Extensions.served_by(kind)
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
                advanced: serves_extensions(c.advanced, c.config.kind),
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
        let generation = inner.reach_generation(conn);
        let advanced = inner
            .load(project, project_path)
            .iter()
            .any(|c| c.id == conn && serves_extensions(c.advanced, c.config.kind));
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
            tokens: inner.tokens.get().cloned(),
            closed: Default::default(),
            announce: false,
            dialled: None,
            identity: None,
            activity_pid: Default::default(),
            ms_server: Default::default(),
            workspace: None,
            pin: None,
            bound: Default::default(),
        };
        let (connection, tunnel, server, config) = session::dial(&origin)?;
        let opened = Opened {
            connection,
            server,
            config,
            advanced,
            tunnel: tunnel.map(Arc::new),
            inner: inner.clone(),
            conn,
            generation,
        };
        // An edit that landed during the dial closes what it dialled.
        opened.check()?;
        Ok(opened)
    }
}
