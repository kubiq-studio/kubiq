//! Where grants are kept: the [`GrantStore`] seam and its [`SecretStore`] implementation.

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use sha2::{Digest, Sha256};

use super::Grant;
use crate::Result;
use crate::credentials::{CredentialBlob, CredentialId, SecretStore};

/// The harness id under which [`SecretGrantStore`] keeps grants. It is not a harness, so no
/// account and no harness login ever reads these entries.
pub const MCP_HARNESS: &str = "mcp";

/// The file name of the one blob of a stored grant.
const GRANT_BLOB: &str = "grant.json";

/// Holds the lock of one resource until it is dropped.
pub struct GrantLock {
    _held: Box<dyn std::any::Any>,
}

impl GrantLock {
    /// A lock held by `value` until the lock is dropped (a locked file, a guard of the
    /// embedder's own).
    pub fn new(value: impl std::any::Any) -> Self {
        Self {
            _held: Box::new(value),
        }
    }
}

impl std::fmt::Debug for GrantLock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GrantLock")
    }
}

/// A place that keeps grants, one for each canonical resource.
///
/// [`super::fresh_token`] holds [`GrantStore::lock`] while it reads, refreshes and saves a
/// grant, so the lock must exclude every other process that refreshes the same grant.
pub trait GrantStore: Send + Sync {
    /// The grant of `resource`, or `None`.
    fn load(&self, resource: &str) -> Result<Option<Grant>>;
    /// Keep `grant`, under its own `resource`, in place of any grant there.
    fn save(&self, grant: &Grant) -> Result<()>;
    /// Remove the grant of `resource`. Succeeds when there is none.
    fn delete(&self, resource: &str) -> Result<()>;
    /// Take the exclusive lock of `resource`. Blocks until it is free.
    fn lock(&self, resource: &str) -> Result<GrantLock>;
}

/// The store name of a resource: the hex SHA-256 of the canonical resource. The URL itself is
/// kept inside the grant.
pub fn grant_name(resource: &str) -> String {
    Sha256::digest(resource.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A [`GrantStore`] over this crate's [`SecretStore`]: harness [`MCP_HARNESS`], name
/// [`grant_name`], one blob that holds the grant JSON. The lock is an exclusive lock on the
/// file `<lock dir>/<name>.lock`, so it works for every engine.
pub struct SecretGrantStore {
    secrets: Box<dyn SecretStore>,
    lock_dir: PathBuf,
}

impl SecretGrantStore {
    /// A store over `secrets`, with its lock files in `lock_dir`. The caller chose `secrets`, so
    /// no engine check applies here.
    pub fn new(secrets: Box<dyn SecretStore>, lock_dir: impl Into<PathBuf>) -> Self {
        Self {
            secrets,
            lock_dir: lock_dir.into(),
        }
    }

    /// The store the `am` CLI uses: the credentials engine of `settings`, with its lock files in
    /// `<config dir>/mcp-auth`.
    ///
    /// The `files` and `keychain` engines keep secrets in plain text. A grant holds a refresh
    /// token, so this refuses them unless `allow_plaintext` is set (`am mcp login
    /// --insecure-store`).
    pub fn from_settings(
        settings: &crate::settings::Settings,
        allow_plaintext: bool,
    ) -> Result<Self> {
        let engine = crate::credentials::resolve_engine(settings);
        if matches!(engine.as_str(), "files" | "keychain") && !allow_plaintext {
            bail!(
                "the credentials engine '{engine}' keeps secrets in plain text, and an MCP sign-in \
                 holds a refresh token. Set AM_CREDENTIALS_ENGINE (or [credentials].engine) to \
                 \"os\" or \"keyring\", or accept plain text with --insecure-store"
            );
        }
        let secrets = crate::credentials::build_secret_store(settings)?;
        let lock_dir = crate::settings::default_config_dir()
            .ok_or_else(|| anyhow!("could not resolve the agent-manager config directory"))?
            .join("mcp-auth");
        Ok(Self::new(secrets, lock_dir))
    }

    fn id(resource: &str) -> CredentialId {
        CredentialId {
            harness: MCP_HARNESS.to_string(),
            name: grant_name(resource),
        }
    }

    /// The lock file of `resource`.
    pub fn lock_path(&self, resource: &str) -> PathBuf {
        self.lock_dir.join(format!("{}.lock", grant_name(resource)))
    }
}

fn open_lock(path: &Path) -> Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating the lock directory {}", dir.display()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("opening the lock file {}", path.display()))?;
    file.lock()
        .with_context(|| format!("locking {}", path.display()))?;
    Ok(file)
}

impl GrantStore for SecretGrantStore {
    fn load(&self, resource: &str) -> Result<Option<Grant>> {
        let Some(blobs) = self.secrets.get(&Self::id(resource))? else {
            return Ok(None);
        };
        let Some(blob) = blobs.iter().find(|b| b.name == GRANT_BLOB) else {
            return Ok(None);
        };
        let grant: Grant = serde_json::from_slice(&blob.bytes)
            .map_err(|e| anyhow!("the stored MCP sign-in of {resource} is not readable: {e}"))?;
        Ok((grant.resource == resource).then_some(grant))
    }

    fn save(&self, grant: &Grant) -> Result<()> {
        let blob = CredentialBlob {
            name: GRANT_BLOB.to_string(),
            rel_path: PathBuf::from(GRANT_BLOB),
            bytes: serde_json::to_vec(grant)?,
        };
        self.secrets.set(&Self::id(&grant.resource), &[blob])
    }

    fn delete(&self, resource: &str) -> Result<()> {
        self.secrets.delete(&Self::id(resource))
    }

    fn lock(&self, resource: &str) -> Result<GrantLock> {
        Ok(GrantLock::new(open_lock(&self.lock_path(resource))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::MemorySecretStore;

    #[test]
    fn the_store_key_is_the_sha256_of_the_resource() {
        let name = grant_name("https://mcp.example.com/mcp");
        assert_eq!(name.len(), 64);
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(
            grant_name(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn save_load_delete_and_lock() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = SecretGrantStore::new(Box::new(MemorySecretStore::new()), dir.path());
        let g = super::super::tests::grant("https://mcp.example/mcp");
        assert!(store.load(&g.resource).unwrap().is_none());
        store.save(&g).unwrap();
        assert_eq!(store.load(&g.resource).unwrap(), Some(g.clone()));
        let bytes = serde_json::to_vec(&g).unwrap();
        assert!(bytes.len() < 2048, "{}", bytes.len());
        {
            let _lock = store.lock(&g.resource).unwrap();
            assert!(store.lock_path(&g.resource).exists());
        }
        let _again = store.lock(&g.resource).unwrap();
        store.delete(&g.resource).unwrap();
        assert!(store.load(&g.resource).unwrap().is_none());
    }

    #[test]
    fn the_plaintext_engines_are_refused_unless_allowed() {
        let mut settings = crate::settings::Settings::default();
        settings.credentials.engine = Some("files".into());
        let dir = tempfile::TempDir::new().unwrap();
        settings.credentials.files_root = Some(dir.path().to_string_lossy().into_owned());
        // The env override outranks settings; the test only runs its check when it is unset.
        if std::env::var("AM_CREDENTIALS_ENGINE").is_ok_and(|v| !v.is_empty()) {
            return;
        }
        let e = SecretGrantStore::from_settings(&settings, false)
            .err()
            .unwrap();
        assert!(e.to_string().contains("--insecure-store"), "{e}");
        assert!(SecretGrantStore::from_settings(&settings, true).is_ok());
    }
}
