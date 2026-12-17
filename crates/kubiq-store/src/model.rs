//! The object model and the `ObjectStore` trait. Blocking, like `kubiq-db`: a session is one
//! worker thread.

use std::io::{Read, Write};
use std::ops::Range;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum StoreError {
    /// A field is missing or malformed, or the credential kind does not fit the driver.
    #[error("invalid connection: {0}")]
    Config(String),
    #[error("cannot connect: {0}")]
    Connect(String),
    /// The credential was refused (401, 403, a failed SSH login).
    #[error("access denied: {0}")]
    Denied(String),
    #[error("not found: {0}")]
    NotFound(String),
    /// The driver cannot do this (`Caps`).
    #[error("{0}")]
    Unsupported(String),
    /// The host's read-only gate refused a write.
    #[error("the connection is read-only")]
    ReadOnly,
    #[error("the operation was cancelled")]
    Cancelled,
    /// Anything else the server or the transport said.
    #[error("{0}")]
    Other(String),
}

/// A bucket, a container, or `/` for a file server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
}

/// An object, or a directory (a key that ends in `/`), inside a root. `key` never starts with
/// `/`; the root of a file server is the empty key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ObjRef {
    pub root: String,
    pub key: String,
}

impl ObjRef {
    pub fn new(root: impl Into<String>, key: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            key: key.into(),
        }
    }

    /// The last path segment, without a trailing `/`.
    pub fn name(&self) -> &str {
        let k = self.key.trim_end_matches('/');
        k.rsplit('/').next().unwrap_or(k)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Dir,
    Object,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The last segment, shown in the listing.
    pub name: String,
    /// The full key inside the root; a directory's ends in `/`.
    pub key: String,
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

/// One page of a listing. `cursor` is `Some` while more entries remain.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Listing {
    pub entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ObjMeta {
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// Driver facts worth showing: storage class, permissions, owner, tags.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PutMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}

/// One open connection to an object store or a file server.
pub trait ObjectStore: Send {
    fn ping(&mut self) -> Result<()>;
    /// Buckets, containers, or one root `/` (key prefix "") for a file server.
    fn roots(&mut self) -> Result<Vec<Root>>;
    /// One page of the entries directly under `prefix` (a directory key ending in `/`, or "").
    /// A flat store splits keys on `/` and shows each common prefix as a `Dir`.
    fn list(&mut self, root: &str, prefix: &str, cursor: Option<&str>) -> Result<Listing>;
    fn stat(&mut self, at: &ObjRef) -> Result<ObjMeta>;
    /// Writes the object (or `range` of it) into `sink`; answers the bytes written.
    fn read(&mut self, at: &ObjRef, range: Option<Range<u64>>, sink: &mut dyn Write)
    -> Result<u64>;
    fn write(
        &mut self,
        at: &ObjRef,
        src: &mut dyn Read,
        len: Option<u64>,
        meta: &PutMeta,
    ) -> Result<()>;
    fn delete(&mut self, at: &ObjRef) -> Result<()>;
    /// Server-side where the driver can (`Caps::server_copy`).
    fn copy(&mut self, from: &ObjRef, to: &ObjRef) -> Result<()>;
    /// A real directory, or a zero-byte `key/` marker on a flat store.
    fn mkdir(&mut self, at: &ObjRef) -> Result<()>;
    /// A GET URL valid for `ttl`; `None` when the driver or the credential cannot sign one.
    fn presign(&mut self, at: &ObjRef, ttl: Duration) -> Result<Option<String>>;
}
