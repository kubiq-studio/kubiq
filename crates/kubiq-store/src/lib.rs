//! kubiq-store — the object-store engine (`inbox-data-connectors` §4.3). A leaf: it names no
//! Kubiq crate and draws nothing.
//!
//! | Part | Modules | Feature |
//! |---|---|---|
//! | Model | [`spec`], [`model`], [`cred`] | default |
//! | Drivers | `driver` (S3, Azure Blob, SFTP) | `drivers` |
//!
//! A driver publishes one [`DriverSpec`]. The interface draws the connection form from it, so the
//! interface holds no per-driver code. A driver never reads a secret from a store: the host
//! resolves the connection's credential and hands the driver a [`Credential`] value.

pub mod cred;
#[cfg(feature = "drivers")]
pub mod driver;
pub mod model;
pub mod spec;

pub use cred::{Credential, SecretParts, TokenSource, Transport};
pub use model::{
    Entry, EntryKind, Listing, ObjMeta, ObjRef, ObjectStore, PutMeta, Result, Root, StoreError,
};
pub use spec::{AuthKind, AuthOption, Caps, DriverSpec, FieldKind, FieldSpec, Params, SecretPart};
