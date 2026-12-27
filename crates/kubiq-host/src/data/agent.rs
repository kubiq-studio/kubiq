//! The object stores as an agent reaches them: through the `kubiq-store-read` and
//! `kubiq-store-write` MCP servers, never a window.
//!
//! [`AgentData`] is a cloneable handle on the same [`Data`] service the coordinator holds, for a
//! thread that is not the coordinator's. Every method **blocks** until the connection's session
//! answered. A call is the same `Store*` message a window sends, handed to [`Data::handle`] with a
//! mailbox that delivers into a channel this thread waits on. So an agent's call takes the window's
//! path: the same session, the same read-only gate, the same guarded transfer paths.
//!
//! **Only a connection whose agent access is `ro` or `rw` is visible here**, and a change needs
//! `rw`. The session's gate refuses a change on a read-only connection again, whatever the access.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kubiq_proto::bus::Mailbox;
use kubiq_proto::ids::{ProjectId, StoreConnId, StoreTransferId};
use kubiq_proto::messages::Message;
use kubiq_proto::store::{
    Listing, ObjMeta, ObjRef, Root, StoreAgentAccess, StoreConnection, StoreDest, StoreErrorKind,
    StoreFailure, StoreHead, StoreOutcome,
};

use super::session::same;
use super::{Ctx, Data};

/// How long a listing, a stat, a read or a small change is waited for.
pub const WAIT: Duration = Duration::from_secs(120);
/// How long a download or an upload is waited for before it is cancelled.
pub const TRANSFER_WAIT: Duration = Duration::from_secs(30 * 60);

/// The agent-facing handle. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct AgentData {
    data: Data,
    /// The calls of a space: only these connections, and each only as it was when the user selected
    /// it. `None` is an agent.
    only: Option<Arc<Vec<StoreConnection>>>,
}

/// A name for one definition of a connection. The project can hold the list of the connections, so a
/// script can point the id of a selected connection to another server. The name then changes.
pub(crate) fn definition(project: ProjectId, conn: &StoreConnection) -> String {
    use sha2::{Digest, Sha256};
    let plain = StoreConnection {
        agent: StoreAgentAccess::None,
        ..conn.clone()
    };
    let hash = Sha256::digest(serde_json::to_vec(&(project, plain)).unwrap_or_default());
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// What a space reads of a failure. The text of a driver can name the address and the account.
fn plain(failure: StoreFailure) -> StoreFailure {
    let text = match failure.kind {
        StoreErrorKind::NotFound => "no such connection, folder or object",
        StoreErrorKind::ReadOnly => "nothing can change this connection",
        StoreErrorKind::Denied => "the store refused the call",
        StoreErrorKind::NeedsConsent | StoreErrorKind::NotSignedIn => {
            "the user must sign in to this connection in Kubiq"
        }
        StoreErrorKind::Unsupported => "this kind of store cannot do this",
        _ => "the store did not do this",
    };
    StoreFailure::new(failure.kind, text)
}

impl Data {
    /// The handle the agents' MCP servers call.
    pub fn agent_handle(&self) -> AgentData {
        AgentData {
            data: self.clone(),
            only: None,
        }
    }
}

impl AgentData {
    /// The same handle for a space: it reaches only `these`, and only while each one still has the
    /// definition that it has here.
    pub(crate) fn only(&self, these: Vec<StoreConnection>) -> Self {
        Self {
            data: self.data.clone(),
            only: Some(Arc::new(these)),
        }
    }

    fn pin(&self, conn: StoreConnId) -> Option<Box<StoreConnection>> {
        let only = self.only.as_ref()?;
        only.iter().find(|c| c.id == conn).cloned().map(Box::new)
    }

    /// The project's connections an agent may see: access `ro` or `rw`, in saved order.
    pub fn connections(&self, project: ProjectId) -> Vec<StoreConnection> {
        self.data
            .stored(project)
            .into_iter()
            .filter(|c| c.agent != StoreAgentAccess::None)
            .filter(|c| match &self.only {
                Some(only) => only.iter().any(|one| same(one, c)),
                None => true,
            })
            .collect()
    }

    /// The connection `id`, if an agent may use it, and may change it when `write`.
    fn eligible(
        &self,
        project: ProjectId,
        id: StoreConnId,
        write: bool,
    ) -> Result<StoreConnection, StoreFailure> {
        let conn = self
            .connections(project)
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| {
                StoreFailure::new(
                    StoreErrorKind::NotFound,
                    "agents may not use this connection",
                )
            })?;
        if write && conn.agent != StoreAgentAccess::Rw {
            return Err(StoreFailure::new(
                StoreErrorKind::ReadOnly,
                "read-only: agents may only read this connection",
            ));
        }
        Ok(conn)
    }

    /// A failure as the caller may read it.
    fn told(&self, failure: StoreFailure) -> StoreFailure {
        match self.only {
            Some(_) => plain(failure),
            None => failure,
        }
    }

    /// Send `message` the way a window does and wait for its answer: the first message that
    /// `done` accepts. A transfer's progress messages are skipped.
    fn ask<T>(
        &self,
        project_path: &Path,
        conn: StoreConnId,
        message: Message,
        wait: Duration,
        mut done: impl FnMut(Message) -> Option<T>,
    ) -> Result<T, StoreFailure> {
        let (tx, rx) = flume::unbounded();
        let mailbox = Mailbox::channel(tx);
        self.data.handle_pinned(
            Ctx {
                asker: mailbox.clone(),
                everyone: Mailbox::nowhere(),
                project_path: project_path.to_path_buf(),
            },
            message,
            self.pin(conn),
        );
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(message) => {
                    if let Some(answer) = done(message) {
                        return Ok(answer);
                    }
                }
                Err(_) => {
                    return Err(StoreFailure::new(
                        StoreErrorKind::Connect,
                        format!("the store did not answer in {} seconds", wait.as_secs()),
                    ));
                }
            }
        }
    }

    pub fn roots(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
    ) -> Result<Vec<Root>, StoreFailure> {
        self.eligible(project, conn, false)?;
        self.ask(
            project_path,
            conn,
            Message::StoreRoots {
                project_id: project,
                conn,
            },
            WAIT,
            |m| match m {
                Message::StoreRootsListed { result, .. } => Some(result),
                _ => None,
            },
        )?
        .map_err(|failure| self.told(failure))
    }

    pub fn list(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        root: String,
        prefix: String,
        cursor: Option<String>,
    ) -> Result<Listing, StoreFailure> {
        self.eligible(project, conn, false)?;
        self.ask(
            project_path,
            conn,
            Message::StoreList {
                project_id: project,
                conn,
                root,
                prefix,
                cursor,
                request: 0,
            },
            WAIT,
            |m| match m {
                Message::StoreListed { result, .. } => Some(result),
                _ => None,
            },
        )?
        .map_err(|failure| self.told(failure))
    }

    pub fn stat(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
    ) -> Result<ObjMeta, StoreFailure> {
        self.eligible(project, conn, false)?;
        self.ask(
            project_path,
            conn,
            Message::StoreStat {
                project_id: project,
                conn,
                at,
            },
            WAIT,
            |m| match m {
                Message::StoreStated { result, .. } => Some(result),
                _ => None,
            },
        )?
        .map_err(|failure| self.told(failure))
    }

    /// The first `len` bytes of an object, in memory.
    pub fn read(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
        len: u64,
    ) -> Result<StoreHead, StoreFailure> {
        self.eligible(project, conn, false)?;
        self.ask(
            project_path,
            conn,
            Message::StoreRead {
                project_id: project,
                conn,
                at,
                len: Some(len),
            },
            WAIT,
            |m| match m {
                Message::StoreReadDone { result, .. } => Some(result),
                _ => None,
            },
        )?
        .map_err(|failure| self.told(failure))
    }

    /// Download into the project-relative path `rel`. The session refuses a path that leaves the
    /// project.
    pub fn download(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
        rel: String,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.eligible(project, conn, false)?;
        let transfer = StoreTransferId::generate();
        self.transfer(
            project,
            project_path,
            conn,
            transfer,
            Message::StoreGet {
                project_id: project,
                conn,
                at,
                dest: StoreDest::Project(rel),
                transfer,
            },
        )
    }

    /// Upload the project-relative file `src`. The session refuses a path that leaves the project.
    pub fn upload(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
        src: String,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.eligible(project, conn, true)?;
        let transfer = StoreTransferId::generate();
        self.transfer(
            project,
            project_path,
            conn,
            transfer,
            Message::StorePut {
                project_id: project,
                conn,
                at,
                src,
                transfer,
            },
        )
    }

    fn transfer(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        transfer: StoreTransferId,
        message: Message,
    ) -> Result<StoreOutcome, StoreFailure> {
        let answer = self.ask(project_path, conn, message, TRANSFER_WAIT, done);
        if answer.is_err() {
            self.data.handle(
                Ctx {
                    asker: Mailbox::nowhere(),
                    everyone: Mailbox::nowhere(),
                    project_path: project_path.to_path_buf(),
                },
                Message::StoreCancel {
                    project_id: project,
                    transfer,
                },
            );
        }
        answer?.map_err(|failure| self.told(failure))
    }

    pub fn delete(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: Vec<ObjRef>,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.change(
            project,
            project_path,
            conn,
            Message::StoreDelete {
                project_id: project,
                conn,
                at,
            },
        )
    }

    pub fn copy(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        from: ObjRef,
        to: ObjRef,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.change(
            project,
            project_path,
            conn,
            Message::StoreCopy {
                project_id: project,
                conn,
                from,
                to,
            },
        )
    }

    pub fn mkdir(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.change(
            project,
            project_path,
            conn,
            Message::StoreMkdir {
                project_id: project,
                conn,
                at,
            },
        )
    }

    /// A GET URL valid for `ttl_secs`. A change in that it hands out access, so it needs `rw`.
    pub fn presign(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        at: ObjRef,
        ttl_secs: u64,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.change(
            project,
            project_path,
            conn,
            Message::StorePresign {
                project_id: project,
                conn,
                at,
                ttl_secs,
            },
        )
    }

    fn change(
        &self,
        project: ProjectId,
        project_path: &Path,
        conn: StoreConnId,
        message: Message,
    ) -> Result<StoreOutcome, StoreFailure> {
        self.eligible(project, conn, true)?;
        self.ask(project_path, conn, message, WAIT, done)?
            .map_err(|failure| self.told(failure))
    }
}

/// A change's or a transfer's end.
fn done(message: Message) -> Option<Result<StoreOutcome, StoreFailure>> {
    match message {
        Message::StoreDone { result, .. } => Some(result),
        _ => None,
    }
}
