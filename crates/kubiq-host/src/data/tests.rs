//! The store family's host half: the files, the sealed parts, the read-only gate, and a session
//! against an in-memory driver registered in the registry.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use kubiq_proto::bus::{Client, HostEnd, Hub, To, hub};
use kubiq_proto::ids::{ProjectId, SshProfileId, StoreConnId, StoreTransferId};
use kubiq_proto::messages::{Message, Secret};
use kubiq_proto::store::{
    AuthKind, AuthOption, Caps, CredentialRef, DriverSpec, ObjRef, SecretPart, SecretState,
    StoreAgentAccess, StoreConnection, StoreDest, StoreErrorKind, StoreOutcome, TEMP_DIR,
};
use kubiq_store::{
    Credential, Entry, EntryKind, Listing, ObjMeta, ObjectStore, Params, PutMeta, Root, StoreError,
};
use tempfile::TempDir;

use super::registry::{DataDriver, Registry};
use super::secrets::{self, StoreSecrets};
use super::store;
use super::{Ctx, Data};
use crate::db::secrets::MemoryKeys;
use crate::store::project_dir::ProjectDirs;

const WAIT: Duration = Duration::from_secs(30);
const FAKE: &str = "test.fake";

/// Every fake bucket's objects, by `root/key`. A factory is a plain `fn`, so it reaches its data
/// through a static; each test uses roots of its own.
static OBJECTS: LazyLock<Mutex<BTreeMap<String, Vec<u8>>>> = LazyLock::new(Default::default);

pub(crate) fn objects() -> std::sync::MutexGuard<'static, BTreeMap<String, Vec<u8>>> {
    OBJECTS.lock().unwrap_or_else(|e| e.into_inner())
}

struct Fake;

fn full(at: &ObjRef) -> String {
    format!("{}/{}", at.root, at.key)
}

impl ObjectStore for Fake {
    fn ping(&mut self) -> kubiq_store::Result<()> {
        Ok(())
    }

    fn roots(&mut self) -> kubiq_store::Result<Vec<Root>> {
        let mut names: Vec<String> = objects()
            .keys()
            .filter_map(|k| k.split('/').next().map(str::to_string))
            .collect();
        names.dedup();
        Ok(names
            .into_iter()
            .map(|name| Root {
                name,
                created: None,
            })
            .collect())
    }

    fn list(
        &mut self,
        root: &str,
        prefix: &str,
        _cursor: Option<&str>,
    ) -> kubiq_store::Result<Listing> {
        let start = format!("{root}/{prefix}");
        let mut entries: Vec<Entry> = Vec::new();
        for (key, data) in objects().iter() {
            let Some(rest) = key.strip_prefix(&start) else {
                continue;
            };
            let entry = match rest.split_once('/') {
                Some((dir, _)) => Entry {
                    name: dir.into(),
                    key: format!("{prefix}{dir}/"),
                    kind: EntryKind::Dir,
                    size: None,
                    modified: None,
                },
                None => Entry {
                    name: rest.into(),
                    key: format!("{prefix}{rest}"),
                    kind: EntryKind::Object,
                    size: Some(data.len() as u64),
                    modified: None,
                },
            };
            if !entries.iter().any(|e| e.key == entry.key) {
                entries.push(entry);
            }
        }
        Ok(Listing {
            entries,
            cursor: None,
        })
    }

    fn stat(&mut self, at: &ObjRef) -> kubiq_store::Result<ObjMeta> {
        let size = objects()
            .get(&full(at))
            .map(|d| d.len() as u64)
            .ok_or_else(|| StoreError::NotFound(at.key.clone()))?;
        Ok(ObjMeta {
            size,
            ..Default::default()
        })
    }

    fn read(
        &mut self,
        at: &ObjRef,
        range: Option<Range<u64>>,
        sink: &mut dyn Write,
    ) -> kubiq_store::Result<u64> {
        let mut data = objects()
            .get(&full(at))
            .cloned()
            .ok_or_else(|| StoreError::NotFound(at.key.clone()))?;
        if let Some(range) = range {
            let end = (range.end as usize).min(data.len());
            data = data[(range.start as usize).min(end)..end].to_vec();
        }
        for chunk in data.chunks(64 * 1024) {
            sink.write_all(chunk)
                .map_err(|e| StoreError::Other(e.to_string()))?;
            if at.root.starts_with("slow") {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(data.len() as u64)
    }

    fn write(
        &mut self,
        at: &ObjRef,
        src: &mut dyn Read,
        _len: Option<u64>,
        _meta: &PutMeta,
    ) -> kubiq_store::Result<()> {
        let mut data = Vec::new();
        src.read_to_end(&mut data)
            .map_err(|e| StoreError::Other(e.to_string()))?;
        objects().insert(full(at), data);
        Ok(())
    }

    fn delete(&mut self, at: &ObjRef) -> kubiq_store::Result<()> {
        objects().remove(&full(at));
        Ok(())
    }

    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> kubiq_store::Result<()> {
        let data = objects().get(&full(from)).cloned().unwrap_or_default();
        objects().insert(full(to), data);
        Ok(())
    }

    fn mkdir(&mut self, at: &ObjRef) -> kubiq_store::Result<()> {
        objects().insert(full(at), Vec::new());
        Ok(())
    }

    fn presign(&mut self, at: &ObjRef, _ttl: Duration) -> kubiq_store::Result<Option<String>> {
        Ok(Some(format!("https://fake.example/{}", full(at))))
    }
}

fn fake_factory(_params: &Params, _cred: Credential) -> kubiq_store::Result<Box<dyn ObjectStore>> {
    Ok(Box::new(Fake))
}

fn fake_spec() -> DriverSpec {
    DriverSpec {
        id: FAKE.into(),
        label: "Fake".into(),
        caps: Caps {
            write: true,
            server_copy: true,
            presign: true,
            real_dirs: false,
            many_roots: true,
        },
        fields: vec![],
        auth: vec![
            AuthOption {
                id: "none".into(),
                label: "None".into(),
                kind: AuthKind::None,
            },
            AuthOption {
                id: "keys".into(),
                label: "Keys".into(),
                kind: AuthKind::Secret {
                    parts: vec![SecretPart {
                        key: "secret_key".into(),
                        label: "Secret key".into(),
                        masked: true,
                    }],
                },
            },
        ],
    }
}

/// A `Data` service with the fake driver, and a window to answer to. The agents' MCP tests
/// (`mcp::store`) use it too.
pub(crate) struct Rig {
    pub(crate) data: Data,
    client: Client,
    host: HostEnd,
    _hub: Hub,
    dir: TempDir,
    pub(crate) project: ProjectId,
}

impl Rig {
    pub(crate) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("project")).unwrap();
        let mut registry = Registry::new();
        registry.register(DataDriver {
            spec: fake_spec(),
            factory: fake_factory,
        });
        let (hub, host) = hub();
        let client = hub.connect();
        Self {
            data: Data::with_parts(
                dir.path().join("config"),
                registry,
                Arc::new(MemoryKeys::new()),
                crate::db::tunnel::no_profiles(),
                None,
            ),
            client,
            host,
            _hub: hub,
            dir,
            project: ProjectId::generate(),
        }
    }

    pub(crate) fn project_path(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn send(&self, message: Message) {
        self.data.handle(
            Ctx {
                asker: self.host.mailbox(To::Client(self.client.id())),
                everyone: self.host.mailbox(To::Everyone),
                project_path: self.project_path(),
            },
            message,
        );
    }

    fn next<T>(&self, mut pick: impl FnMut(Message) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let message = self
                .client
                .from_host()
                .recv_timeout(left)
                .expect("the host answered in time");
            if let Some(found) = pick(message) {
                return found;
            }
        }
    }

    fn save(&self, read_only: bool) -> StoreConnId {
        self.save_as("fake", read_only, StoreAgentAccess::None)
    }

    /// Save a fake connection named `name` with this agent access.
    pub(crate) fn save_as(
        &self,
        name: &str,
        read_only: bool,
        agent: StoreAgentAccess,
    ) -> StoreConnId {
        let conn = StoreConnection {
            id: StoreConnId::generate(),
            name: name.into(),
            driver: FAKE.into(),
            params: Params::new(),
            auth: "none".into(),
            cred: CredentialRef::None,
            read_only,
            agent,
        };
        let id = conn.id;
        self.send(Message::SaveStoreConnection {
            project_id: self.project,
            conn: Box::new(conn),
            secrets: None,
        });
        self.next(|m| match m {
            Message::StoreConnectionsListed { conns, .. } => Some(conns),
            _ => None,
        });
        id
    }

    fn done(&self) -> Result<StoreOutcome, kubiq_proto::store::StoreFailure> {
        self.next(|m| match m {
            Message::StoreDone { result, .. } => Some(result),
            _ => None,
        })
    }
}

#[test]
fn the_list_splits_across_two_files_and_never_holds_a_secret() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let project = ProjectId::generate();
    let files = store::Files::of(&root, &ProjectDirs::new(root.clone()), project);
    let profile = SshProfileId::generate();
    let mut params = Params::new();
    params.insert("bucket".into(), "assets".into());
    params.insert("Secret_Access_Key".into(), "needle".into());
    let sftp = StoreConnection {
        id: StoreConnId::generate(),
        name: "files".into(),
        driver: "kubiq.sftp".into(),
        params,
        auth: "ssh".into(),
        cred: CredentialRef::SshProfile(profile),
        read_only: true,
        agent: StoreAgentAccess::Ro,
    };
    store::save(&files, std::slice::from_ref(&sftp)).unwrap();

    let shared = std::fs::read_to_string(&files.list).unwrap();
    let local = std::fs::read_to_string(&files.local).unwrap();
    assert!(!shared.contains("needle") && !shared.contains(&profile.to_string()));
    assert!(shared.contains("ssh_profile") && local.contains(&profile.to_string()));
    // The agent access is this machine's choice: the local half only.
    assert!(!shared.contains("agent") && local.contains("agent = \"ro\""));
    assert!(files.list.ends_with("data.toml") && files.local.ends_with("local/data-local.toml"));

    let back = store::load(&files).unwrap();
    assert_eq!(back.len(), 1);
    assert!(!back[0].unbound);
    assert_eq!(back[0].conn.cred, CredentialRef::SshProfile(profile));
    assert_eq!(back[0].conn.agent, StoreAgentAccess::Ro);
    assert_eq!(
        back[0].conn.params.get("bucket").map(String::as_str),
        Some("assets")
    );
    assert_eq!(
        back[0].conn.params.len(),
        1,
        "the secret parameter is dropped"
    );

    // A teammate's clone: the shared file without this machine's half.
    std::fs::remove_file(&files.local).unwrap();
    let back = store::load(&files).unwrap();
    assert!(back[0].unbound);
    assert_eq!(back[0].conn.cred, CredentialRef::None);
}

#[test]
fn sealed_parts_round_trip_and_never_reach_the_disk_in_the_clear() {
    let dir = tempfile::tempdir().unwrap();
    let keys = Arc::new(MemoryKeys::new());
    let sealed = StoreSecrets::new(dir.path().to_path_buf(), keys.clone());
    let (project, id) = (ProjectId::generate(), StoreConnId::generate());
    assert_eq!(sealed.state(project, id), SecretState::None);

    let parts: kubiq_store::SecretParts = [
        ("access_key_id".to_string(), "AKIA".to_string()),
        ("secret_access_key".to_string(), "needle-secret".to_string()),
    ]
    .into();
    sealed.set(project, id, &parts).unwrap();
    assert_eq!(sealed.state(project, id), SecretState::Saved);
    assert_eq!(sealed.parts(project, id), Some(parts.clone()));
    let raw = std::fs::read_to_string(secrets::path(dir.path(), project)).unwrap();
    assert!(
        !raw.contains("needle") && raw.contains("ciphertext"),
        "{raw}"
    );

    // The AAD names the connection: the same bytes under another id do not open.
    assert_eq!(sealed.parts(ProjectId::generate(), id), None);
    keys.lose();
    assert_eq!(sealed.state(project, id), SecretState::Missing);
    sealed.forget(project, id).unwrap();
    assert_eq!(sealed.state(project, id), SecretState::None);
}

#[test]
fn typed_parts_merge_over_the_filed_ones_and_forget_clears_them() {
    let dir = tempfile::tempdir().unwrap();
    let sealed = StoreSecrets::new(dir.path().to_path_buf(), Arc::new(MemoryKeys::new()));
    let project = ProjectId::generate();
    let part = |key: &str| SecretPart {
        key: key.into(),
        label: key.into(),
        masked: true,
    };
    let mut spec = fake_spec();
    spec.auth = vec![
        AuthOption {
            id: "sp".into(),
            label: "Service principal".into(),
            kind: AuthKind::Secret {
                parts: vec![part("client_id"), part("client_secret")],
            },
        },
        AuthOption {
            id: "key".into(),
            label: "Key".into(),
            kind: AuthKind::Secret {
                parts: vec![part("account_key")],
            },
        },
    ];
    let mut conn = StoreConnection {
        id: StoreConnId::generate(),
        name: "sp".into(),
        driver: FAKE.into(),
        params: Params::new(),
        auth: "sp".into(),
        cred: CredentialRef::Sealed,
        read_only: false,
        agent: StoreAgentAccess::None,
    };
    let parts = |pairs: &[(&str, &str)]| -> kubiq_store::SecretParts {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let file = |conn: &StoreConnection, typed: Option<kubiq_store::SecretParts>| {
        super::cred::file_parts(&sealed, project, &spec, conn, typed).unwrap();
        sealed.parts(project, conn.id)
    };
    let both = parts(&[("client_id", "app"), ("client_secret", "s1")]);
    assert_eq!(file(&conn, Some(both.clone())), Some(both.clone()));
    // A new secret alone keeps the client id.
    assert_eq!(
        file(&conn, Some(parts(&[("client_secret", "s2")]))),
        Some(parts(&[("client_id", "app"), ("client_secret", "s2")]))
    );
    assert_eq!(
        file(&conn, None),
        Some(parts(&[("client_id", "app"), ("client_secret", "s2")]))
    );
    // Another option: the old option's parts are stale and go.
    conn.auth = "key".into();
    assert_eq!(
        file(&conn, Some(parts(&[("account_key", "k")]))),
        Some(parts(&[("account_key", "k")]))
    );
    // Forget: an empty map clears every part.
    assert_eq!(file(&conn, Some(parts(&[]))), None);
}

#[test]
fn an_ambient_credential_binds_only_with_this_machines_choice() {
    let dir = tempfile::tempdir().unwrap();
    let files = store::Files {
        list: dir.path().join("data.toml"),
        local: dir.path().join("local/data-local.toml"),
    };
    let conn = StoreConnection {
        id: StoreConnId::generate(),
        name: "blob".into(),
        driver: "kubiq.azure-blob".into(),
        params: [("account".to_string(), "acct".to_string())].into(),
        auth: "azure_cli".into(),
        cred: CredentialRef::Ambient,
        read_only: false,
        agent: StoreAgentAccess::None,
    };
    store::save(&files, std::slice::from_ref(&conn)).unwrap();
    let local = std::fs::read_to_string(&files.local).unwrap();
    assert!(local.contains("ambient = true"), "{local}");
    let back = store::load(&files).unwrap();
    assert!(!back[0].unbound);
    assert_eq!(back[0].conn.cred, CredentialRef::Ambient);

    // A shared file that says `ambient` on a machine that never chose it: unbound.
    std::fs::remove_file(&files.local).unwrap();
    let back = store::load(&files).unwrap();
    assert!(back[0].unbound);
    assert_eq!(back[0].conn.cred, CredentialRef::None);
}

#[test]
fn a_save_seals_the_parts_and_lists_their_state() {
    let rig = Rig::new();
    let mut conn = StoreConnection {
        id: StoreConnId::generate(),
        name: "keys".into(),
        driver: FAKE.into(),
        params: [("secret_key".to_string(), "leak".to_string())].into(),
        auth: "keys".into(),
        cred: CredentialRef::Sealed,
        read_only: false,
        agent: StoreAgentAccess::None,
    };
    rig.send(Message::SaveStoreConnection {
        project_id: rig.project,
        conn: Box::new(conn.clone()),
        secrets: Some([("secret_key".to_string(), Secret::new("needle"))].into()),
    });
    let listed = rig.next(|m| match m {
        Message::StoreConnectionsListed { conns, .. } => Some(conns),
        _ => None,
    });
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].secret, SecretState::Saved);
    assert!(
        listed[0].conn.params.is_empty(),
        "a secret part key is scrubbed"
    );
    assert_eq!(listed[0].problem, None);

    conn.cred = CredentialRef::None;
    conn.auth = "none".into();
    rig.send(Message::SaveStoreConnection {
        project_id: rig.project,
        conn: Box::new(conn),
        secrets: None,
    });
    let listed = rig.next(|m| match m {
        Message::StoreConnectionsListed { conns, .. } => Some(conns),
        _ => None,
    });
    assert_eq!(
        listed[0].secret,
        SecretState::None,
        "the parts are forgotten"
    );
}

#[test]
fn a_read_only_connection_refuses_every_write_before_the_driver() {
    let rig = Rig::new();
    let conn = rig.save(true);
    objects().insert("ro-bucket/keep.txt".into(), b"keep".to_vec());
    let at = ObjRef::new("ro-bucket", "keep.txt");
    std::fs::write(rig.project_path().join("up.txt"), b"up").unwrap();
    let project_id = rig.project;
    for message in [
        Message::StorePut {
            project_id,
            conn,
            at: at.clone(),
            src: "up.txt".into(),
            transfer: StoreTransferId::generate(),
        },
        Message::StoreDelete {
            project_id,
            conn,
            at: vec![at.clone()],
        },
        Message::StoreCopy {
            project_id,
            conn,
            from: at.clone(),
            to: ObjRef::new("ro-bucket", "copy.txt"),
        },
        Message::StoreMkdir {
            project_id,
            conn,
            at: ObjRef::new("ro-bucket", "dir/"),
        },
    ] {
        rig.send(message);
        let failure = rig.done().expect_err("refused");
        assert_eq!(failure.kind, StoreErrorKind::ReadOnly);
    }
    assert!(objects().contains_key("ro-bucket/keep.txt"));
    assert!(!objects().contains_key("ro-bucket/copy.txt"));

    // A read still works, and a presign is a GET.
    rig.send(Message::StorePresign {
        project_id,
        conn,
        at,
        ttl_secs: 60,
    });
    assert!(matches!(rig.done(), Ok(StoreOutcome::Url(_))));
}

#[test]
fn a_session_lists_downloads_with_progress_uploads_and_cancels() {
    let rig = Rig::new();
    let conn = rig.save(false);
    let project_id = rig.project;
    objects().insert("s-bucket/docs/a.txt".into(), b"hello".to_vec());
    objects().insert("s-bucket/top.txt".into(), b"top".to_vec());

    rig.send(Message::StoreList {
        project_id,
        conn,
        root: "s-bucket".into(),
        prefix: String::new(),
        cursor: None,
        request: 9,
    });
    let (request, listing) = rig.next(|m| match m {
        Message::StoreListed {
            request, result, ..
        } => Some((request, result.unwrap())),
        _ => None,
    });
    assert_eq!(request, 9);
    let kinds: Vec<_> = listing
        .entries
        .iter()
        .map(|e| (e.key.as_str(), e.kind))
        .collect();
    assert!(kinds.contains(&("docs/", EntryKind::Dir)));
    assert!(kinds.contains(&("top.txt", EntryKind::Object)));

    // Into the project, with progress.
    let transfer = StoreTransferId::generate();
    rig.send(Message::StoreGet {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "docs/a.txt"),
        dest: StoreDest::Project("downloads/a.txt".into()),
        transfer,
    });
    let (done, total) = rig.next(|m| match m {
        Message::StoreTransfer {
            transfer: t,
            done,
            total,
            ..
        } if t == transfer => Some((done, total)),
        _ => None,
    });
    assert!(done <= 5);
    assert_eq!(total, Some(5));
    let outcome = rig.done().unwrap();
    assert_eq!(
        outcome,
        StoreOutcome::Downloaded {
            rel_path: "downloads/a.txt".into(),
            bytes: 5
        }
    );
    assert_eq!(
        std::fs::read(rig.project_path().join("downloads/a.txt")).unwrap(),
        b"hello"
    );

    // A temporary copy, under the self-ignoring folder.
    rig.send(Message::StoreGet {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "top.txt"),
        dest: StoreDest::Temp,
        transfer: StoreTransferId::generate(),
    });
    let Ok(StoreOutcome::Downloaded { rel_path, .. }) = rig.done() else {
        panic!("a temporary copy");
    };
    assert!(rel_path.starts_with(TEMP_DIR) && rel_path.ends_with("/top.txt"));
    assert!(rig.project_path().join(&rel_path).exists());
    assert!(
        rig.project_path()
            .join(TEMP_DIR)
            .join(".gitignore")
            .exists()
    );

    // A preview read: the first bytes, and the whole object.
    rig.send(Message::StoreRead {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "docs/a.txt"),
        len: Some(3),
    });
    let head = rig.next(|m| match m {
        Message::StoreReadDone { result, .. } => Some(result.unwrap()),
        _ => None,
    });
    assert_eq!((head.bytes.as_slice(), head.truncated), (&b"hel"[..], true));
    rig.send(Message::StoreRead {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "docs/a.txt"),
        len: None,
    });
    let head = rig.next(|m| match m {
        Message::StoreReadDone { result, .. } => Some(result.unwrap()),
        _ => None,
    });
    assert_eq!(
        (head.bytes.as_slice(), head.truncated),
        (&b"hello"[..], false)
    );

    // A path that leaves the project is refused.
    rig.send(Message::StoreGet {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "top.txt"),
        dest: StoreDest::Project("../escape.txt".into()),
        transfer: StoreTransferId::generate(),
    });
    assert!(rig.done().is_err());
    assert!(!rig.dir.path().join("escape.txt").exists());

    // Upload.
    std::fs::write(rig.project_path().join("up.txt"), b"uploaded").unwrap();
    rig.send(Message::StorePut {
        project_id,
        conn,
        at: ObjRef::new("s-bucket", "up.txt"),
        src: "up.txt".into(),
        transfer: StoreTransferId::generate(),
    });
    assert_eq!(rig.done().unwrap(), StoreOutcome::Done);
    assert_eq!(
        objects().get("s-bucket/up.txt").map(Vec::as_slice),
        Some(&b"uploaded"[..])
    );

    // Cancel a slow download after its first progress.
    objects().insert("slow-bucket/big.bin".into(), vec![7u8; 8 * 1024 * 1024]);
    let transfer = StoreTransferId::generate();
    rig.send(Message::StoreGet {
        project_id,
        conn,
        at: ObjRef::new("slow-bucket", "big.bin"),
        dest: StoreDest::Project("big.bin".into()),
        transfer,
    });
    rig.next(|m| match m {
        Message::StoreTransfer { transfer: t, .. } if t == transfer => Some(()),
        _ => None,
    });
    rig.send(Message::StoreCancel {
        project_id,
        transfer,
    });
    let failure = rig.done().expect_err("cancelled");
    assert_eq!(failure.kind, StoreErrorKind::Cancelled);
    assert!(!rig.project_path().join("big.bin").exists());
    assert!(!rig.project_path().join("big.bin.kubiq-part").exists());
}

#[test]
fn the_service_routes_a_drivers_request_and_a_test() {
    let rig = Rig::new();
    rig.send(Message::StoreDrivers {
        project_id: rig.project,
    });
    let drivers = rig.next(|m| match m {
        Message::StoreDriversListed { drivers, .. } => Some(drivers),
        _ => None,
    });
    assert_eq!(drivers.len(), 1);
    assert_eq!(drivers[0].id, FAKE);

    let mut conn = StoreConnection {
        id: StoreConnId::generate(),
        name: "probe".into(),
        driver: "no.such".into(),
        params: Params::new(),
        auth: String::new(),
        cred: CredentialRef::None,
        read_only: false,
        agent: StoreAgentAccess::None,
    };
    rig.send(Message::TestStoreConnection {
        project_id: rig.project,
        probe: 1,
        conn: Box::new(conn.clone()),
        secrets: None,
    });
    let (probe, result) = rig.next(|m| match m {
        Message::StoreTested { probe, result, .. } => Some((probe, result)),
        _ => None,
    });
    assert_eq!(probe, 1);
    assert_eq!(result.unwrap_err().kind, StoreErrorKind::Unavailable);

    conn.driver = FAKE.into();
    conn.auth = "keys".into();
    conn.cred = CredentialRef::Sealed;
    rig.send(Message::TestStoreConnection {
        project_id: rig.project,
        probe: 2,
        conn: Box::new(conn),
        secrets: Some([("secret_key".to_string(), Secret::new("typed"))].into()),
    });
    let result = rig.next(|m| match m {
        Message::StoreTested {
            probe: 2, result, ..
        } => Some(result),
        _ => None,
    });
    assert_eq!(result, Ok(()));
}

#[test]
fn the_registry_substitutes_by_id_and_removes() {
    let mut registry = Registry::new();
    registry.register(DataDriver {
        spec: fake_spec(),
        factory: fake_factory,
    });
    let mut relabelled = fake_spec();
    relabelled.label = "Other".into();
    registry.register(DataDriver {
        spec: relabelled,
        factory: fake_factory,
    });
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.specs()[0].label, "Other");
    assert!(registry.remove(FAKE));
    assert!(registry.is_empty());
    let seeded = Registry::with_defaults();
    for id in ["kubiq.s3", "kubiq.azure-blob", "kubiq.sftp"] {
        assert!(seeded.get(id).is_some(), "{id} is seeded");
    }
}
