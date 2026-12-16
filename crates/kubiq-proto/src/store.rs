//! A project's object stores: the records the store family (`Store*`) carries, and the model they
//! are made of.
//!
//! The model — a driver's spec, an object reference, a listing — is defined once, in `kubiq-store`,
//! and re-exported here, as [`crate::db`] re-exports `kubiq-db`. What is below is the contract's
//! own: how a saved connection names its credential, how the interface is told about it, where a
//! download goes, and why an act did not happen.
//!
//! **Nothing here holds a secret towards the interface.** A [`StoreConnection`] holds a
//! [`CredentialRef`], never material; its `params` never hold a secret. Secret parts cross the bus
//! only towards the host, each in a [`Secret`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{ConnectionId, SshProfileId, StoreConnId};
use crate::messages::Secret;

pub use kubiq_store::{
    AuthKind, AuthOption, Caps, DriverSpec, Entry, EntryKind, FieldKind, FieldSpec, Listing,
    ObjMeta, ObjRef, Params, Root, SecretPart, StoreError,
};

/// Where a connection's credential comes from. A reference, never material.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialRef {
    /// No credential: a public bucket.
    #[default]
    None,
    /// Secret parts sealed on this machine for this connection.
    Sealed,
    /// An SSH profile of the host's settings: SFTP over the profile's `ssh`.
    SshProfile(SshProfileId),
    /// A Kubiq connection (an Entra sign-in), redeemed for a token to the auth option's resource.
    Connection(ConnectionId),
    /// The driver's own default chain (environment, Azure CLI, instance metadata).
    Ambient,
}

/// One saved object-store connection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreConnection {
    /// For a new connection the interface mints one; the host keeps it on the first save.
    pub id: StoreConnId,
    pub name: String,
    /// The driver id: `kubiq.s3`, `kubiq.azure-blob`, `kubiq.sftp`, or an edition's.
    pub driver: String,
    /// The connection form's values, by [`FieldSpec::key`]. Never holds a secret.
    #[serde(default)]
    pub params: Params,
    /// The [`AuthOption::id`] the user picked.
    pub auth: String,
    #[serde(default)]
    pub cred: CredentialRef,
    /// The host refuses `put`, `delete`, `copy` and `mkdir` before the driver hears of them.
    #[serde(default)]
    pub read_only: bool,
    /// What the `kubiq-store-read` and `kubiq-store-write` servers may do with it. This machine's
    /// choice: kept in `data-local.toml`, never in the shared file.
    #[serde(default)]
    pub agent: StoreAgentAccess,
}

/// What an agent may do with an object-store connection, through the MCP servers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreAgentAccess {
    /// Invisible to agents.
    #[default]
    None,
    /// List, stat, read and download.
    Ro,
    /// Also upload, delete, copy, mkdir and presign, each change confirmed by the user. Never on a
    /// read-only connection.
    Rw,
}

/// Whether the host holds the sealed secret parts of a connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretState {
    /// None filed and none needed.
    #[default]
    None,
    /// Filed, sealed under this install's key.
    Saved,
    /// Was filed and cannot be opened (the key is gone), or the auth option needs parts and none
    /// are filed. The user types them again.
    Missing,
}

/// One saved connection as the interface is told about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreConnInfo {
    pub conn: StoreConnection,
    pub secret: SecretState,
    /// Why the connection cannot work as saved: an unknown driver, a missing field, a gone SSH
    /// profile. `None` when nothing is known to be wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// Where a download goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreDest {
    /// A project-relative path. The host refuses one that leaves the project.
    Project(String),
    /// A temporary copy for a viewer. The host picks the path, inside the project under
    /// [`TEMP_DIR`], and answers it in [`StoreOutcome::Downloaded`] so the interface opens it the
    /// way it opens any project file.
    Temp,
}

/// The project-relative folder a [`StoreDest::Temp`] copy goes in. It holds a `.gitignore` that
/// ignores everything, so a temporary copy never reaches a commit.
pub const TEMP_DIR: &str = ".kubiq-tmp";

/// Which act a [`crate::messages::Message::StoreDone`] ends, with what names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreOp {
    Get {
        at: ObjRef,
        transfer: crate::ids::StoreTransferId,
    },
    Put {
        at: ObjRef,
        transfer: crate::ids::StoreTransferId,
    },
    Delete {
        at: Vec<ObjRef>,
    },
    Copy {
        from: ObjRef,
        to: ObjRef,
    },
    Mkdir {
        at: ObjRef,
    },
    Presign {
        at: ObjRef,
    },
}

/// What a finished act produced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreOutcome {
    /// A put, a delete, a copy or a mkdir.
    Done,
    /// A get: where the file is now, project-relative, and how many bytes it has.
    Downloaded { rel_path: String, bytes: u64 },
    /// A presign: the GET URL.
    Url(String),
}

/// The first bytes of an object, for a preview: the answer to
/// [`crate::messages::Message::StoreRead`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreHead {
    /// The bytes read. `serde_bytes`: one `bin`, not one integer for each byte.
    #[serde(with = "serde_bytes")]
    pub bytes: Vec<u8>,
    /// The object has more bytes than these.
    pub truncated: bool,
}

/// The most bytes one [`crate::messages::Message::StoreRead`] answers. A larger read stops with a
/// failure.
pub const READ_MAX: u64 = 8 * 1024 * 1024;

/// Why an act did not happen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoreErrorKind {
    Config,
    Connect,
    Denied,
    NotFound,
    Unsupported,
    ReadOnly,
    Cancelled,
    Other,
    /// The Kubiq connection needs a new consent; `consent_url` says where.
    NeedsConsent,
    /// The Kubiq connection is not signed in.
    NotSignedIn,
    /// This host was built without the object-store drivers.
    Unavailable,
}

/// A failure, with the sentence to print.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreFailure {
    pub kind: StoreErrorKind,
    pub message: String,
    /// Where the user grants the missing consent, for [`StoreErrorKind::NeedsConsent`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent_url: Option<String>,
}

impl StoreFailure {
    pub fn new(kind: StoreErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            consent_url: None,
        }
    }
}

impl From<StoreError> for StoreFailure {
    fn from(error: StoreError) -> Self {
        let kind = match &error {
            StoreError::Config(_) => StoreErrorKind::Config,
            StoreError::Connect(_) => StoreErrorKind::Connect,
            StoreError::Denied(_) => StoreErrorKind::Denied,
            StoreError::NotFound(_) => StoreErrorKind::NotFound,
            StoreError::Unsupported(_) => StoreErrorKind::Unsupported,
            StoreError::ReadOnly => StoreErrorKind::ReadOnly,
            StoreError::Cancelled => StoreErrorKind::Cancelled,
            StoreError::Other(_) => StoreErrorKind::Other,
        };
        Self::new(kind, error.to_string())
    }
}

/// The secret parts a save or a test carries, by [`SecretPart::key`]. `None` keeps what is filed.
/// `Some` parts replace the filed parts of the same name, and the auth option's other filed parts
/// stay. An empty map forgets them all.
pub type SecretParts = Option<BTreeMap<String, Secret>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{ProjectId, StoreTransferId};
    use crate::messages::Message;
    use crate::wire::{decode, encode};

    fn conn() -> StoreConnection {
        StoreConnection {
            id: StoreConnId::generate(),
            name: "assets".into(),
            driver: "kubiq.s3".into(),
            params: [("region".to_string(), "eu-west-1".to_string())].into(),
            auth: "keys".into(),
            cred: CredentialRef::Sealed,
            read_only: true,
            agent: StoreAgentAccess::Ro,
        }
    }

    /// One of every variant of the family, request and reply, `Ok` and `Err` where a reply
    /// carries a `Result`.
    fn family() -> Vec<Message> {
        let project_id = ProjectId::generate();
        let c = conn();
        let id = c.id;
        let at = ObjRef::new("bucket", "a/b.txt");
        let transfer = StoreTransferId::generate();
        let secrets: SecretParts = Some(
            [(
                "secret_access_key".to_string(),
                Secret::new("hunter2-needle"),
            )]
            .into(),
        );
        let fail = StoreFailure {
            kind: StoreErrorKind::NeedsConsent,
            message: "consent".into(),
            consent_url: Some("https://login.example/consent".into()),
        };
        vec![
            Message::StoreDrivers { project_id },
            Message::StoreConnections { project_id },
            Message::SaveStoreConnection {
                project_id,
                conn: Box::new(c.clone()),
                secrets: secrets.clone(),
            },
            Message::DeleteStoreConnection { project_id, id },
            Message::TestStoreConnection {
                project_id,
                probe: 7,
                conn: Box::new(c.clone()),
                secrets: None,
            },
            Message::StoreRoots {
                project_id,
                conn: id,
            },
            Message::StoreList {
                project_id,
                conn: id,
                root: "bucket".into(),
                prefix: "a/".into(),
                cursor: Some("next".into()),
                request: 3,
            },
            Message::StoreStat {
                project_id,
                conn: id,
                at: at.clone(),
            },
            Message::StoreGet {
                project_id,
                conn: id,
                at: at.clone(),
                dest: StoreDest::Project("data/b.txt".into()),
                transfer,
            },
            Message::StorePut {
                project_id,
                conn: id,
                at: at.clone(),
                src: "data/b.txt".into(),
                transfer,
            },
            Message::StoreDelete {
                project_id,
                conn: id,
                at: vec![at.clone()],
            },
            Message::StoreCopy {
                project_id,
                conn: id,
                from: at.clone(),
                to: ObjRef::new("bucket", "c.txt"),
            },
            Message::StoreMkdir {
                project_id,
                conn: id,
                at: ObjRef::new("bucket", "d/"),
            },
            Message::StorePresign {
                project_id,
                conn: id,
                at: at.clone(),
                ttl_secs: 3600,
            },
            Message::StoreCancel {
                project_id,
                transfer,
            },
            Message::StoreRead {
                project_id,
                conn: id,
                at: at.clone(),
                len: Some(4096),
            },
            Message::StoreReadDone {
                project_id,
                conn: id,
                at: at.clone(),
                result: Ok(StoreHead {
                    bytes: b"hello".to_vec(),
                    truncated: true,
                }),
            },
            Message::StoreDriversListed {
                project_id,
                drivers: vec![DriverSpec {
                    id: "kubiq.s3".into(),
                    label: "S3".into(),
                    caps: Caps::default(),
                    fields: vec![],
                    auth: vec![AuthOption {
                        id: "entra".into(),
                        label: "Entra".into(),
                        kind: AuthKind::Connection {
                            provider: "entra".into(),
                            resource: "https://storage.azure.com".into(),
                        },
                    }],
                }],
            },
            Message::StoreConnectionsListed {
                project_id,
                conns: vec![StoreConnInfo {
                    conn: c.clone(),
                    secret: SecretState::Saved,
                    problem: Some("no such driver".into()),
                }],
            },
            Message::StoreTested {
                project_id,
                probe: 7,
                result: Ok(()),
            },
            Message::StoreTested {
                project_id,
                probe: 8,
                result: Err(fail.clone()),
            },
            Message::StoreRootsListed {
                project_id,
                conn: id,
                result: Ok(vec![Root {
                    name: "bucket".into(),
                    created: Some(1),
                }]),
            },
            Message::StoreListed {
                project_id,
                conn: id,
                root: "bucket".into(),
                prefix: "a/".into(),
                request: 3,
                result: Ok(Listing {
                    entries: vec![Entry {
                        name: "b.txt".into(),
                        key: "a/b.txt".into(),
                        kind: EntryKind::Object,
                        size: Some(5),
                        modified: None,
                    }],
                    cursor: None,
                }),
            },
            Message::StoreStated {
                project_id,
                conn: id,
                at: at.clone(),
                result: Ok(ObjMeta::default()),
            },
            Message::StoreTransfer {
                project_id,
                transfer,
                done: 10,
                total: Some(20),
            },
            Message::StoreDone {
                project_id,
                conn: id,
                op: Box::new(StoreOp::Get {
                    at: at.clone(),
                    transfer,
                }),
                result: Ok(StoreOutcome::Downloaded {
                    rel_path: "data/b.txt".into(),
                    bytes: 5,
                }),
            },
            Message::StoreDone {
                project_id,
                conn: id,
                op: Box::new(StoreOp::Presign { at }),
                result: Err(StoreFailure::new(StoreErrorKind::ReadOnly, "read-only")),
            },
        ]
    }

    #[test]
    fn every_store_message_round_trips_over_the_wire() {
        for message in family() {
            let back = decode(&encode(&message).unwrap()).unwrap();
            assert_eq!(
                serde_json::to_value(&message).unwrap(),
                serde_json::to_value(&back).unwrap(),
                "{message:?}"
            );
        }
    }

    #[test]
    fn every_store_message_names_its_project_and_keys_on_it() {
        for mut message in family() {
            assert!(message.project_id().is_some(), "{message:?}");
            assert!(message.project_data_id_mut().is_some(), "{message:?}");
        }
    }

    #[test]
    fn a_save_carries_its_secret_and_neither_debug_nor_the_tape_prints_it() {
        let message = family().swap_remove(2);
        assert!(!format!("{message:?}").contains("needle"));
        let taped = crate::messages::redacting_secrets(|| serde_json::to_string(&message).unwrap());
        assert!(!taped.contains("needle"), "{taped}");
        let Message::SaveStoreConnection { secrets, .. } =
            decode(&encode(&message).unwrap()).unwrap()
        else {
            panic!("expected SaveStoreConnection");
        };
        assert_eq!(
            secrets.unwrap()["secret_access_key"].expose(),
            "hunter2-needle"
        );
    }

    #[test]
    fn a_driver_error_maps_to_its_kind() {
        let failure = StoreFailure::from(StoreError::ReadOnly);
        assert_eq!(failure.kind, StoreErrorKind::ReadOnly);
        assert_eq!(failure.consent_url, None);
    }
}
