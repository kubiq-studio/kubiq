//! A project's object stores, host side (`inbox-data-connectors` §6): the driver registry, the
//! saved connection list, the sealed secret parts, and the sessions that list, read and write.
//!
//! - `registry` — the drivers by id; always compiled, empty without `data`
//! - `store` — `data.toml` and the local `data-local.toml`, no secrets
//! - `secrets` — the sealed secret parts, under the database family's per-install key
//! - `cred` — a credential reference turned into a driver's credential; the only secret reader
//! - `session` — one worker per (project, connection), the read-only gate, the transfers
//! - `agent` — the blocking handle the `kubiq-store-*` MCP servers call, through the same messages
//!   and sessions a window uses
//!
//! [`Data`] is a concrete service, `db::Db`'s shape: the coordinator owns one and hands it each
//! `Store*` message with the addresses to answer to. **It never blocks the coordinator**: the
//! connection list goes to one ordered admin thread, a Test to a thread of its own, and every
//! other request to its connection's session.

pub mod registry;

#[cfg(feature = "data")]
pub mod agent;
#[cfg(feature = "data")]
pub mod cred;
#[cfg(feature = "data")]
pub mod secrets;
#[cfg(feature = "data")]
pub mod session;
#[cfg(feature = "data")]
pub mod store;

#[cfg(all(test, feature = "data"))]
pub(crate) mod tests;

pub use registry::{DataDriver, Factory, Registry};

#[cfg(feature = "data")]
pub use service::{Ctx, Data};

#[cfg(feature = "data")]
mod service {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use kubiq_proto::bus::Mailbox;
    use kubiq_proto::ids::{ProjectId, StoreConnId};
    use kubiq_proto::messages::{Message, Secret};
    use kubiq_proto::store::{
        AuthKind, CredentialRef, SecretState, StoreConnInfo, StoreConnection,
    };
    use kubiq_store::SecretParts;

    use super::cred::{ConsentSlot, TokenReach};
    use super::registry::Registry;
    use super::secrets::StoreSecrets;
    use super::session::{Job, Shared, Work, failure};
    use super::store;
    use crate::db::SshLookup;
    use crate::db::secrets::KeySource;
    use crate::store::project_dir::ProjectDirs;

    /// Where to answer, and the folder a transfer's file is in.
    pub struct Ctx {
        /// The window that asked.
        pub asker: Mailbox,
        /// Every window.
        pub everyone: Mailbox,
        /// The folder of the project or linked workspace the window shows. Empty when unknown.
        pub project_path: PathBuf,
    }

    type Admin = Box<dyn FnOnce(&Shared) + Send>;

    /// The store family, as the coordinator holds it. A clone is the same service: the agents'
    /// handle ([`super::agent::AgentData`]) holds one.
    #[derive(Clone)]
    pub struct Data {
        shared: Arc<Shared>,
        admin: flume::Sender<Admin>,
    }

    impl Data {
        /// The service under `root`, its key kept in the OS keychain through the connector
        /// family's store, its SSH profiles found through `ssh`, its Kubiq connections redeemed
        /// through `tokens`. Constructing does no I/O.
        pub fn new(
            root: PathBuf,
            registry: Registry,
            ssh: SshLookup,
            tokens: Option<TokenReach>,
        ) -> Self {
            let keys: Arc<dyn KeySource> = Arc::new(crate::connectors::store::Store::open(&root));
            Self::with_parts(root, registry, keys, ssh, tokens)
        }

        /// The same, with the key somewhere else (a test's, in memory).
        pub fn with_parts(
            root: PathBuf,
            registry: Registry,
            keys: Arc<dyn KeySource>,
            ssh: SshLookup,
            tokens: Option<TokenReach>,
        ) -> Self {
            let shared = Arc::new(Shared {
                dirs: ProjectDirs::new(root.clone()),
                secrets: StoreSecrets::new(root.clone(), keys),
                root,
                registry: Arc::new(registry),
                ssh,
                tokens,
                cancels: Default::default(),
                sessions: Default::default(),
            });
            let (admin, queue) = flume::unbounded::<Admin>();
            let worker = shared.clone();
            let started = std::thread::Builder::new()
                .name("kubiq-data-admin".into())
                .spawn(move || {
                    for job in queue {
                        job(&worker);
                    }
                });
            if let Err(error) = started {
                tracing::warn!("the object-store connection list has no thread: {error}");
            }
            Self { shared, admin }
        }

        /// A project's saved connections. Reads the files, so never on the coordinator's thread:
        /// the agents' handle calls it.
        pub fn stored(&self, project: ProjectId) -> Vec<StoreConnection> {
            let files = store::Files::of(&self.shared.root, &self.shared.dirs, project);
            match store::load(&files) {
                Ok(list) => list.into_iter().map(|s| s.conn).collect(),
                Err(error) => {
                    tracing::warn!("the object-store connections are unreadable: {error}");
                    Vec::new()
                }
            }
        }

        fn on_admin(&self, job: impl FnOnce(&Shared) + Send + 'static) {
            if self.admin.send(Box::new(job)).is_err() {
                tracing::warn!("the object-store connection list is gone");
            }
        }

        /// Answer one message of the family. Never blocks.
        pub fn handle(&self, ctx: Ctx, message: Message) {
            self.handle_pinned(ctx, message, None);
        }

        /// [`Self::handle`], and a job runs only while the connection still is `pin`.
        pub(super) fn handle_pinned(
            &self,
            ctx: Ctx,
            message: Message,
            pin: Option<Box<StoreConnection>>,
        ) {
            let work = |job| Work {
                job,
                reply: ctx.asker.clone(),
                project_path: ctx.project_path.clone(),
                pin: pin.clone(),
            };
            match message {
                Message::StoreDrivers { project_id } => {
                    ctx.asker.send(Message::StoreDriversListed {
                        project_id,
                        drivers: self.shared.registry.specs(),
                    });
                }
                Message::StoreConnections { project_id } => self.on_admin(move |data| {
                    ctx.asker.send(listed(data, project_id));
                }),
                Message::SaveStoreConnection {
                    project_id,
                    conn,
                    secrets,
                } => self.on_admin(move |data| {
                    save(data, project_id, *conn, secrets);
                    ctx.everyone.send(listed(data, project_id));
                }),
                Message::DeleteStoreConnection { project_id, id } => self.on_admin(move |data| {
                    delete(data, project_id, id);
                    ctx.everyone.send(listed(data, project_id));
                }),
                Message::TestStoreConnection {
                    project_id,
                    probe,
                    conn,
                    secrets,
                } => {
                    let shared = self.shared.clone();
                    let started = std::thread::Builder::new()
                        .name("kubiq-data-test".into())
                        .spawn(move || {
                            let consent = ConsentSlot::default();
                            let result = shared
                                .open(project_id, &conn, secrets.map(expose), &consent)
                                .and_then(|mut store| {
                                    store.ping().map_err(|e| failure(e, &consent))
                                });
                            ctx.asker.send(Message::StoreTested {
                                project_id,
                                probe,
                                result,
                            });
                        });
                    if let Err(error) = started {
                        tracing::warn!("an object-store test has no thread: {error}");
                    }
                }
                Message::StoreRoots { project_id, conn } => {
                    self.shared.submit(project_id, conn, work(Job::Roots));
                }
                Message::StoreList {
                    project_id,
                    conn,
                    root,
                    prefix,
                    cursor,
                    request,
                } => self.shared.submit(
                    project_id,
                    conn,
                    work(Job::List {
                        root,
                        prefix,
                        cursor,
                        request,
                    }),
                ),
                Message::StoreStat {
                    project_id,
                    conn,
                    at,
                } => self.shared.submit(project_id, conn, work(Job::Stat { at })),
                Message::StoreGet {
                    project_id,
                    conn,
                    at,
                    dest,
                    transfer,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Get { at, dest, transfer })),
                Message::StorePut {
                    project_id,
                    conn,
                    at,
                    src,
                    transfer,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Put { at, src, transfer })),
                Message::StoreDelete {
                    project_id,
                    conn,
                    at,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Delete { at })),
                Message::StoreCopy {
                    project_id,
                    conn,
                    from,
                    to,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Copy { from, to })),
                Message::StoreMkdir {
                    project_id,
                    conn,
                    at,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Mkdir { at })),
                Message::StorePresign {
                    project_id,
                    conn,
                    at,
                    ttl_secs,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Presign { at, ttl_secs })),
                Message::StoreCancel { transfer, .. } => self.shared.cancel(transfer),
                Message::StoreRead {
                    project_id,
                    conn,
                    at,
                    len,
                } => self
                    .shared
                    .submit(project_id, conn, work(Job::Read { at, len })),
                other => tracing::warn!(
                    "the store family was handed a message it does not answer: {other:?}"
                ),
            }
        }
    }

    fn expose(parts: BTreeMap<String, Secret>) -> SecretParts {
        parts
            .into_iter()
            .map(|(key, value)| (key, value.expose().to_string()))
            .collect()
    }

    /// The connection list as the interface is told it.
    fn listed(data: &Shared, project_id: ProjectId) -> Message {
        let files = store::Files::of(&data.root, &data.dirs, project_id);
        let stored = store::load(&files).unwrap_or_else(|error| {
            tracing::warn!("the object-store connections are unreadable: {error}");
            Vec::new()
        });
        let conns = stored
            .into_iter()
            .map(|s| info(data, project_id, s))
            .collect();
        Message::StoreConnectionsListed { project_id, conns }
    }

    fn info(data: &Shared, project: ProjectId, stored: store::Stored) -> StoreConnInfo {
        let conn = stored.conn;
        let driver = data.registry.get(&conn.driver);
        let option = driver.and_then(|d| {
            d.spec
                .auth_option(&conn.auth)
                .or_else(|| d.spec.auth.first())
        });
        let sealed = matches!(option.map(|o| &o.kind), Some(AuthKind::Secret { .. }));
        let secret = match data.secrets.state(project, conn.id) {
            SecretState::None if sealed => SecretState::Missing,
            state if sealed => state,
            _ => SecretState::None,
        };
        let problem = match driver {
            None => Some(format!("this host has no driver `{}`", conn.driver)),
            Some(_) if stored.unbound => Some(
                "choose this machine's SSH profile, Kubiq connection or ambient sign-in".into(),
            ),
            Some(driver) => {
                let missing = driver.spec.missing(&conn.params);
                if !missing.is_empty() {
                    Some(format!("missing: {}", missing.join(", ")))
                } else if let CredentialRef::SshProfile(id) = conn.cred
                    && (data.ssh)(id).is_none()
                {
                    Some("the SSH profile no longer exists".into())
                } else {
                    None
                }
            }
        };
        StoreConnInfo {
            conn,
            secret,
            problem,
        }
    }

    fn save(
        data: &Shared,
        project: ProjectId,
        mut conn: StoreConnection,
        secrets: Option<BTreeMap<String, Secret>>,
    ) {
        // The driver's own secret part names never reach the file, whatever the form sent.
        let secret_keys: Vec<String> = data
            .registry
            .get(&conn.driver)
            .map(|d| {
                d.spec
                    .auth
                    .iter()
                    .filter_map(|o| match &o.kind {
                        AuthKind::Secret { parts } => Some(parts.iter().map(|p| p.key.clone())),
                        _ => None,
                    })
                    .flatten()
                    .collect()
            })
            .unwrap_or_default();
        store::scrub(&mut conn.params, &secret_keys);
        let files = store::Files::of(&data.root, &data.dirs, project);
        let mut list: Vec<StoreConnection> = match store::load(&files) {
            Ok(list) => list.into_iter().map(|s| s.conn).collect(),
            Err(error) => {
                tracing::warn!("an object-store connection was not saved: {error}");
                return;
            }
        };
        match list.iter_mut().find(|held| held.id == conn.id) {
            Some(held) => *held = conn.clone(),
            None => list.push(conn.clone()),
        }
        if let Err(error) = store::save(&files, &list) {
            tracing::warn!("an object-store connection was not saved: {error}");
            return;
        }
        // Typed parts merge over the sealed ones; an empty map (Forget) clears them.
        let kept = match (&conn.cred, data.registry.get(&conn.driver)) {
            (CredentialRef::Sealed, Some(driver)) => super::cred::file_parts(
                &data.secrets,
                project,
                &driver.spec,
                &conn,
                secrets.map(expose),
            ),
            // No driver to name the parts: the old replace-all.
            (CredentialRef::Sealed, None) => match secrets {
                Some(parts) if !parts.is_empty() => data
                    .secrets
                    .set(project, conn.id, &expose(parts))
                    .map(|_| ()),
                None => Ok(()),
                Some(_) => data.secrets.forget(project, conn.id),
            },
            _ => data.secrets.forget(project, conn.id),
        };
        if let Err(error) = kept {
            tracing::warn!("an object-store secret was not kept: {error}");
        }
        data.close(project, conn.id);
    }

    fn delete(data: &Shared, project: ProjectId, id: StoreConnId) {
        let files = store::Files::of(&data.root, &data.dirs, project);
        match store::load(&files) {
            Ok(list) => {
                let list: Vec<StoreConnection> = list
                    .into_iter()
                    .map(|s| s.conn)
                    .filter(|c| c.id != id)
                    .collect();
                if let Err(error) = store::save(&files, &list) {
                    tracing::warn!("an object-store connection was not deleted: {error}");
                }
            }
            Err(error) => tracing::warn!("an object-store connection was not deleted: {error}"),
        }
        if let Err(error) = data.secrets.forget(project, id) {
            tracing::warn!("an object-store secret was not forgotten: {error}");
        }
        data.close(project, id);
    }
}
