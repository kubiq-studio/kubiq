//! The driver spec: what a driver is, which fields its connection form asks for, and which
//! credential kinds it accepts. Pure data, on the wire as is (`DataDriversListed`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A connection's field values, keyed by [`FieldSpec::key`]. Never holds a secret.
pub type Params = BTreeMap<String, String>;

/// One driver, as the host registers it and the interface draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriverSpec {
    /// Namespaced id (`D119`): `kubiq.s3`, `kubiq.azure-blob`, `kubiq.sftp`.
    pub id: String,
    /// User-facing name: "Amazon S3 and compatible".
    pub label: String,
    pub caps: Caps,
    /// What the connection form asks for, in order.
    pub fields: Vec<FieldSpec>,
    /// The credential choices, in order. The first is the default for a new connection.
    pub auth: Vec<AuthOption>,
}

impl DriverSpec {
    pub fn field(&self, key: &str) -> Option<&FieldSpec> {
        self.fields.iter().find(|f| f.key == key)
    }

    pub fn auth_option(&self, id: &str) -> Option<&AuthOption> {
        self.auth.iter().find(|a| a.id == id)
    }

    /// The required fields `params` leaves empty, by label.
    pub fn missing(&self, params: &Params) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.required)
            .filter(|f| params.get(&f.key).is_none_or(|v| v.trim().is_empty()))
            .map(|f| f.label.clone())
            .collect()
    }
}

/// What a driver can do. The interface hides a control the driver cannot serve, and shows the
/// guard's real strength.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Caps {
    /// `write`, `delete`, `mkdir` are implemented.
    pub write: bool,
    /// `copy` runs on the server, not as a read and a write through Kubiq.
    pub server_copy: bool,
    /// `presign` can answer a URL.
    pub presign: bool,
    /// Directories are real (SFTP), not a delimiter over flat keys.
    pub real_dirs: bool,
    /// `roots` lists more than one root (buckets, containers). False: one root, `/`.
    pub many_roots: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpec {
    pub key: String,
    pub label: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    /// The field's hint line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    Text,
    Port,
    Path,
    Bool,
    Choice(Vec<String>),
    Url,
}

/// One credential choice of a driver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthOption {
    /// Stable within the driver: `keys`, `sas`, `entra`, `ambient`, `ssh`.
    pub id: String,
    pub label: String,
    pub kind: AuthKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthKind {
    /// No credential: a public bucket.
    None,
    /// Secret parts the user types, saved sealed (D201): an access key pair, a SAS token.
    Secret { parts: Vec<SecretPart> },
    /// An SSH profile: SFTP over the profile's `ssh`.
    SshProfile,
    /// A Kubiq connection at `provider` (its serde slug, `entra`), redeemed by the host for a
    /// token to `resource`. The user never types the resource.
    Connection { provider: String, resource: String },
    /// The SDK-style default chain; `chain` says which one, for the form's line.
    Ambient { chain: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretPart {
    pub key: String,
    pub label: String,
    /// False for a part that is not secret on its own (an access key id), so the form shows it.
    #[serde(default = "yes")]
    pub masked: bool,
}

fn yes() -> bool {
    true
}
