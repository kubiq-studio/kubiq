//! The credential value a driver receives. The host builds it from the connection's reference
//! (the only code that reads a secret) and never stores it.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};

use crate::model::Result;

/// Named secret parts (`access_key_id`, `secret_access_key`, `sas`, …).
pub type SecretParts = BTreeMap<String, String>;

/// A bearer token on demand. The host caches and refreshes it, so a long session survives a
/// token rotation: the driver asks before each request, or after a 401.
pub trait TokenSource: Send + Sync {
    fn token(&self) -> Result<String>;
}

/// An authenticated byte pipe: the SFTP subsystem of a `ssh` child the host spawned.
pub struct Transport {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    /// Kept alive as long as the pipe; dropping it ends the child.
    pub guard: Box<dyn Send>,
}

pub enum Credential {
    None,
    Secret(SecretParts),
    Bearer(Box<dyn TokenSource>),
    Transport(Transport),
    /// The driver's own default chain.
    Ambient,
}

impl Credential {
    pub fn part(&self, key: &str) -> Option<&str> {
        match self {
            Credential::Secret(parts) => parts.get(key).map(String::as_str),
            _ => None,
        }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Credential::None => "Credential::None",
            Credential::Secret(_) => "Credential::Secret(..)",
            Credential::Bearer(_) => "Credential::Bearer(..)",
            Credential::Transport(_) => "Credential::Transport(..)",
            Credential::Ambient => "Credential::Ambient",
        })
    }
}
