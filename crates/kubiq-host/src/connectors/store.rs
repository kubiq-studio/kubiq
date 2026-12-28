//! Where a connection's token lives, and what it says about itself.
//!
//! Nine kinds of secret are filed here, in nine namespaces that cannot collide: a connection's
//! token ([`key`]), the client secret of an OAuth registration Kubiq authenticates *as*
//! ([`app_key`]), an API provider's key ([`ai_key`]), the passphrase or password an SSH
//! profile authenticates with ([`ssh_key`]), the key that seals saved database passwords
//! ([`db_key`]), a protected wiki's password ([`wiki_key`]), the OAuth grant of a remote MCP
//! server ([`grant_key`], `D248`), a runbook's secret values ([`runbook_key`]), and the secrets of a
//! space ([`space_key`]). One store rather than nine, because
//! whether the platform's keychain works at all is one fact and [`Store::usable`] answers it once —
//! and because a second [`OsSecretStore`] over the same directory would be a second answer to it.
//!
//! **The engine is chosen here, not inherited.** `agent_manager::credentials::build_secret_store`
//! resolves an engine from `AM_CREDENTIALS_ENGINE` and falls back to plaintext files — fine for a
//! harness login the user captured from their own home directory, and wrong for a bearer token this
//! application obtained on their behalf. So [`OsSecretStore`] is constructed directly: the
//! platform's real, encrypted secret service or nothing.
//!
//! A token is stored as one `token.json` blob rather than as a bare string, and that is what makes
//! [`credential_validity`] work here unmodified: it looks for a numeric `*expire*` field anywhere in
//! a blob's JSON, so `expires_at` is found without either half knowing about the other.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use agent_manager::Validity;
use agent_manager::credentials::{
    CredentialBlob, CredentialId, OsSecretStore, SecretStore, credential_validity,
};
use agent_manager::mcp::oauth::{Grant, grant_name};
use serde::{Deserialize, Serialize};
use kubiq_proto::connectors::ProviderId;
use kubiq_proto::ids::{AiProviderId, ConnectionId, KbSourceId, OauthAppId, SshProfileId};
use kubiq_proto::messages::LoginStatus;
use sha2::{Digest, Sha256};

use super::refresh::{Flight, Flights};

/// The one file a connection's credential is made of.
const BLOB: &str = "token.json";

/// What a flow obtained, as it is written down.
///
/// Every field but the access token is optional because providers disagree about all of them: a
/// personal access token has no refresh token and no expiry, and a device flow's answer may name a
/// scope set that is not the one asked for.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    /// Epoch seconds. Named so `credential_validity` finds it — it matches any numeric key
    /// containing `expire`, and treats a value below 10^12 as seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("access_token", &"(hidden)")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "(hidden)"),
            )
            .field("expires_at", &self.expires_at)
            .field("token_type", &self.token_type)
            .field("scope", &self.scope)
            .finish()
    }
}

/// The connector family's secret store.
pub struct Store {
    inner: Box<dyn SecretStore>,
    /// Whether the platform's store actually works, answered once.
    ///
    // ponytail: probed on first use rather than at construction, so building a host does no
    // keychain I/O and a test that never connects never touches the user's login keychain. Every
    // flow asks before it does anything, which is still before a browser opens.
    usable: OnceLock<Result<(), String>>,
    /// The credentials being refreshed now: one refresh at a time for each
    /// ([`super::refresh::Flights`]).
    flights: Arc<Flights>,
    /// Connector tokens refreshed but not stored, because the store refused the write. The
    /// provider may have rotated the refresh token, so the new one is kept here and stored at the
    /// next use ([`super::refresh::access_token`]).
    unsaved: Mutex<HashMap<ConnectionId, Token>>,
    /// Where the connections that own a CLI sign-in keep it, one folder for each. `None` for a
    /// store with no config root ([`Self::with_secrets`]).
    cli_homes: Option<PathBuf>,
}

impl Store {
    /// The store under Kubiq's config root. Constructing does no I/O.
    pub fn open(root: &Path) -> Self {
        Self {
            cli_homes: Some(root.join("connectors").join("azure-cli")),
            ..Self::with_secrets(Box::new(OsSecretStore::new(root.join("keychain"))))
        }
    }

    /// The Azure CLI's configuration folder (`AZURE_CONFIG_DIR`) of connection `id`, for one that
    /// owns its CLI sign-in (`Connection::own_cli`). The folder may not exist yet.
    pub fn cli_home(&self, id: ConnectionId) -> Option<PathBuf> {
        self.cli_homes
            .as_ref()
            .map(|root| root.join(id.to_string()))
    }

    /// What the CLI folder of connection `id` says about its sign-in: `Unknown` when the CLI's
    /// profile names an account, for the profile records no expiry, and `Missing` otherwise. A
    /// file read, never a run of the CLI.
    pub fn cli_status(&self, id: ConnectionId) -> LoginStatus {
        let signed_in = self
            .cli_home(id)
            .and_then(|home| std::fs::read_to_string(home.join("azureProfile.json")).ok())
            // The CLI writes the file with a byte order mark.
            .and_then(|text| {
                serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')).ok()
            })
            .and_then(|profile| Some(!profile.get("subscriptions")?.as_array()?.is_empty()))
            .unwrap_or(false);
        if signed_in {
            LoginStatus::Unknown
        } else {
            LoginStatus::Missing
        }
    }

    /// The store over another secret store. For a test, which gives it a memory store: the
    /// application itself always opens the platform's store with [`Self::open`].
    pub fn with_secrets(secrets: Box<dyn SecretStore>) -> Self {
        Self {
            inner: secrets,
            usable: OnceLock::new(),
            flights: Arc::default(),
            unsaved: Mutex::default(),
            cli_homes: None,
        }
    }

    /// The token of connection `id` that was refreshed and not stored, if any.
    pub fn unsaved(&self, id: ConnectionId) -> Option<Token> {
        self.unsaved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&id)
            .cloned()
    }

    /// Keep `token` as the unsaved token of connection `id`, or drop the one kept with `None`.
    pub fn keep_unsaved(&self, id: ConnectionId, token: Option<Token>) {
        let mut unsaved = self
            .unsaved
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match token {
            Some(token) => unsaved.insert(id, token),
            None => unsaved.remove(&id),
        };
    }

    /// Hold the refresh gate of one credential, named by `key`, until the [`Flight`] drops. Blocks
    /// while another thread holds it. A worker thread's call only.
    pub fn hold(&self, key: &str) -> Flight {
        self.flights.hold(key)
    }

    /// Whether a token can actually be kept. A round trip, because a store that lists and cannot
    /// write is the failure worth catching — and catching it here means no browser ever opens for
    /// a flow whose token would have nowhere to go.
    pub fn usable(&self) -> Result<(), String> {
        self.usable
            .get_or_init(|| {
                let probe = CredentialId {
                    harness: "connector:probe".to_string(),
                    name: "probe".to_string(),
                };
                let blobs = [blob(b"{}".to_vec())];
                self.inner
                    .set(&probe, &blobs)
                    .and_then(|()| self.inner.delete(&probe))
                    .map_err(|error| error.to_string())
            })
            .clone()
    }

    pub fn put(&self, provider: ProviderId, id: ConnectionId, token: &Token) -> Result<(), String> {
        let bytes = serde_json::to_vec(token).map_err(|error| error.to_string())?;
        self.inner
            .set(&key(provider, id), &[blob(bytes)])
            .map_err(|error| error.to_string())
    }

    pub fn delete(&self, provider: ProviderId, id: ConnectionId) -> Result<(), String> {
        self.keep_unsaved(id, None);
        self.inner
            .delete(&key(provider, id))
            .map_err(|error| error.to_string())
    }

    /// What the stored credential claims about itself. No network: `Valid` means "not expired",
    /// not "will work".
    pub fn status(&self, provider: ProviderId, id: ConnectionId, now_ms: i64) -> LoginStatus {
        let blobs = self
            .inner
            .get(&key(provider, id))
            .ok()
            .flatten()
            .unwrap_or_default();
        validity(credential_validity(&blobs, now_ms))
    }

    /// The same reading, over blobs that are already in hand.
    ///
    /// Split out so the mapping can be exercised without a keychain: what a credential says about
    /// itself is a pure function of its bytes and the clock.
    pub fn status_of(blobs: &[Vec<u8>], now_ms: i64) -> LoginStatus {
        let blobs: Vec<CredentialBlob> = blobs.iter().cloned().map(blob).collect();
        validity(credential_validity(&blobs, now_ms))
    }

    /// The access token itself, for a probe.
    pub fn token(&self, provider: ProviderId, id: ConnectionId) -> Option<Token> {
        let blobs = self.inner.get(&key(provider, id)).ok().flatten()?;
        let blob = blobs.iter().find(|blob| blob.name == BLOB)?;
        serde_json::from_slice(&blob.bytes).ok()
    }

    /// File an API provider's key. One blob like every other secret here, so
    /// [`credential_validity`] reads it as `Unknown` — a bare key claims no expiry, and nothing
    /// asks it to.
    pub fn set_ai_key(&self, provider: AiProviderId, key: &str) -> Result<(), String> {
        self.inner
            .set(&ai_key(provider), &[blob(key.as_bytes().to_vec())])
            .map_err(|error| error.to_string())
    }

    pub fn clear_ai_key(&self, provider: AiProviderId) -> Result<(), String> {
        self.inner
            .delete(&ai_key(provider))
            .map_err(|error| error.to_string())
    }

    /// The key itself, for a request about to be made. `None` means there is none filed, which is
    /// a provider that cannot be called — never an empty key that is tried and refused.
    pub fn ai_key_value(&self, provider: AiProviderId) -> Option<String> {
        let blobs = self.inner.get(&ai_key(provider)).ok().flatten()?;
        let blob = blobs.first()?;
        String::from_utf8(blob.bytes.clone()).ok()
    }

    /// Whether a key is filed, without reading one. This is what a settings row is drawn from, so
    /// the material never leaves the store for a question about its presence.
    pub fn has_ai_key(&self, provider: AiProviderId) -> bool {
        self.inner
            .get(&ai_key(provider))
            .ok()
            .flatten()
            .is_some_and(|blobs| !blobs.is_empty())
    }

    /// File an SSH profile's passphrase or password. One blob like every other secret here; which
    /// of the two it is, is the profile's `auth` variant and not this store's business.
    pub fn set_ssh_secret(&self, profile: SshProfileId, secret: &str) -> Result<(), String> {
        self.inner
            .set(&ssh_key(profile), &[blob(secret.as_bytes().to_vec())])
            .map_err(|error| error.to_string())
    }

    pub fn clear_ssh_secret(&self, profile: SshProfileId) -> Result<(), String> {
        self.inner
            .delete(&ssh_key(profile))
            .map_err(|error| error.to_string())
    }

    /// The secret itself, for a connection about to be dialled. `None` means there is none filed.
    pub fn ssh_secret(&self, profile: SshProfileId) -> Option<String> {
        let blobs = self.inner.get(&ssh_key(profile)).ok().flatten()?;
        let blob = blobs.first()?;
        String::from_utf8(blob.bytes.clone()).ok()
    }

    /// Whether a secret is filed, without reading one. This is what an [`SshAuth`] row's
    /// host-derived flag is stamped from, so the material never leaves the store for a question
    /// about its presence.
    ///
    /// [`SshAuth`]: kubiq_proto::settings::SshAuth
    pub fn has_ssh_secret(&self, profile: SshProfileId) -> bool {
        self.inner
            .get(&ssh_key(profile))
            .ok()
            .flatten()
            .is_some_and(|blobs| !blobs.is_empty())
    }

    /// File a protected wiki's password, so the next run opens it without asking (`D206`).
    pub fn set_wiki_password(&self, source: KbSourceId, password: &str) -> Result<(), String> {
        self.inner
            .set(&wiki_key(source), &[blob(password.as_bytes().to_vec())])
            .map_err(|error| error.to_string())
    }

    pub fn clear_wiki_password(&self, source: KbSourceId) -> Result<(), String> {
        self.inner
            .delete(&wiki_key(source))
            .map_err(|error| error.to_string())
    }

    /// The filed password, for opening the wiki. `None` is nothing filed, or a store that cannot
    /// be read — either way the window is asked.
    pub fn wiki_password(&self, source: KbSourceId) -> Option<String> {
        let blobs = self.inner.get(&wiki_key(source)).ok().flatten()?;
        String::from_utf8(blobs.first()?.bytes.clone()).ok()
    }

    /// File the install's database-password key. Text, because the blob is what a keychain item
    /// holds and a key of raw bytes is the kind of value a platform store mangles; the caller
    /// encodes it.
    pub fn set_db_key(&self, key: &str) -> Result<(), String> {
        self.inner
            .set(&db_key(), &[blob(key.as_bytes().to_vec())])
            .map_err(|error| error.to_string())
    }

    /// The install's database-password key, if one is filed. An unreadable store is an `Err`, a
    /// store with nothing in it `Ok(None)`: the two are different problems for the caller.
    pub fn db_key_value(&self) -> Result<Option<String>, String> {
        let blobs = self
            .inner
            .get(&db_key())
            .map_err(|error| error.to_string())?;
        Ok(blobs
            .and_then(|blobs| blobs.into_iter().next())
            .and_then(|blob| String::from_utf8(blob.bytes).ok()))
    }

    pub fn set_app_secret(&self, app: OauthAppId, secret: &str) -> Result<(), String> {
        self.inner
            .set(&app_key(app), &[blob(secret.as_bytes().to_vec())])
            .map_err(|error| error.to_string())
    }

    pub fn clear_app_secret(&self, app: OauthAppId) -> Result<(), String> {
        self.inner
            .delete(&app_key(app))
            .map_err(|error| error.to_string())
    }

    pub fn app_secret(&self, app: OauthAppId) -> Option<String> {
        let blobs = self.inner.get(&app_key(app)).ok().flatten()?;
        let blob = blobs.first()?;
        String::from_utf8(blob.bytes.clone()).ok()
    }

    /// The MCP grant stored for the canonical `resource`, or `None`. A grant whose blob names
    /// another resource is `None` too: the key is a hash, and the URL inside is the check.
    pub fn grant(&self, resource: &str) -> Result<Option<Grant>, String> {
        let Some(blobs) = self
            .inner
            .get(&grant_key(resource))
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let Some(blob) = blobs.iter().find(|blob| blob.name == BLOB) else {
            return Ok(None);
        };
        let grant: Grant = serde_json::from_slice(&blob.bytes)
            .map_err(|error| format!("the stored MCP sign-in is not readable: {error}"))?;
        Ok((grant.resource == resource).then_some(grant))
    }

    /// Keep an MCP grant under its own resource, in place of any grant there.
    pub fn put_grant(&self, grant: &Grant) -> Result<(), String> {
        let bytes = serde_json::to_vec(grant).map_err(|error| error.to_string())?;
        self.inner
            .set(&grant_key(&grant.resource), &[blob(bytes)])
            .map_err(|error| error.to_string())
    }

    /// Remove the MCP grant of `resource`. Succeeds when there is none.
    pub fn delete_grant(&self, resource: &str) -> Result<(), String> {
        self.inner
            .delete(&grant_key(resource))
            .map_err(|error| error.to_string())
    }

    /// The secret values of one runbook, by name. Empty when none are filed or the store cannot be
    /// read: a declared secret with no value refuses its run, so the two need no difference here.
    pub fn runbook_secrets(&self, doc: &str) -> BTreeMap<String, String> {
        self.inner
            .get(&runbook_key(doc))
            .ok()
            .flatten()
            .and_then(|blobs| {
                let blob = blobs.iter().find(|blob| blob.name == BLOB)?;
                serde_json::from_slice(&blob.bytes).ok()
            })
            .unwrap_or_default()
    }

    /// File one secret value of a runbook (`Some`), or forget it (`None`). The others stay. The
    /// item is deleted when its last value goes.
    pub fn set_runbook_secret(
        &self,
        doc: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let mut values = self.runbook_secrets(doc);
        match value {
            Some(value) => values.insert(name.to_string(), value.to_string()),
            None => values.remove(name),
        };
        let result = if values.is_empty() {
            self.inner.delete(&runbook_key(doc))
        } else {
            let bytes = serde_json::to_vec(&values).map_err(|error| error.to_string())?;
            self.inner.set(&runbook_key(doc), &[blob(bytes)])
        };
        result.map_err(|error| error.to_string())
    }

    /// The secret `name` of the space with this data identity, if one is filed. An unreadable store
    /// is an `Err`.
    pub fn space_secret(&self, identity: &str, name: &str) -> Result<Option<String>, String> {
        let blobs = self
            .inner
            .get(&space_key(identity, name))
            .map_err(|error| error.to_string())?;
        Ok(blobs
            .and_then(|blobs| blobs.into_iter().next())
            .and_then(|blob| String::from_utf8(blob.bytes).ok()))
    }

    /// File one secret of a space (`Some`), or forget it (`None`).
    pub fn set_space_secret(
        &self,
        identity: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<(), String> {
        let key = space_key(identity, name);
        match value {
            Some(value) => self.inner.set(&key, &[blob(value.as_bytes().to_vec())]),
            None => self.inner.delete(&key),
        }
        .map_err(|error| error.to_string())
    }
}

/// Where a secret of a space is filed — a ninth namespace, `space`, with one item per secret.
///
/// `identity` is the source of the code (`kubiq_spaces::services::Caller`), so other code with the
/// same space id has other items. Both parts are hashes, because a platform makes a file name of
/// the key and may not tell `Key` from `key`.
pub fn space_key(identity: &str, name: &str) -> CredentialId {
    let hash = |text: &str| -> String {
        let digest = Sha256::digest(text.as_bytes());
        digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
    };
    CredentialId {
        harness: "space".to_string(),
        name: format!("{}-{}", hash(identity), hash(name)),
    }
}

/// Where a runbook's secret values are filed — an eighth namespace, `runbook`, with one item per
/// document: a JSON object of name to value. `doc` is `<project id>:<data dir name>`, so two
/// projects with one path hold two items.
pub fn runbook_key(doc: &str) -> CredentialId {
    CredentialId {
        harness: "runbook".to_string(),
        name: doc.to_string(),
    }
}

/// Where the OAuth grant of a remote MCP server is filed — a seventh namespace, `mcp:grant`,
/// keyed by the hex SHA-256 of the canonical resource (`D248`). The resource URL is kept inside the
/// grant, so the key needs no escaping and leaks nothing.
pub fn grant_key(resource: &str) -> CredentialId {
    CredentialId {
        harness: "mcp:grant".to_string(),
        name: grant_name(resource),
    }
}

/// Where an API provider's key is filed — a third namespace, because a provider key is neither a
/// user's identity at a service nor Kubiq's own registration: it is material Kubiq spends when the
/// user asks it to write a line of prose.
///
/// Keyed by the record's id alone. The kind is not in the key, so changing a provider's kind — an
/// OpenAI-compatible endpoint the user re-points at Anthropic — keeps the key it already had
/// rather than orphaning it under the old spelling.
pub fn ai_key(provider: AiProviderId) -> CredentialId {
    CredentialId {
        harness: "ai-provider".to_string(),
        name: provider.to_string(),
    }
}

/// Where an SSH profile's passphrase or password is filed — a fourth namespace, because it
/// unlocks a machine the user reaches rather than an account at a service.
///
/// Keyed by the profile's id alone, which is what lets the address, the user and even the auth
/// method be edited without the material moving: a profile that stops taking a secret has it
/// pruned deliberately, never orphaned under an old spelling.
pub fn ssh_key(profile: SshProfileId) -> CredentialId {
    CredentialId {
        harness: "ssh".to_string(),
        name: profile.to_string(),
    }
}

/// Where the install's database-password key is filed — a fifth namespace, and the only one with
/// no id: one key per install, not per project or connection (`D201`). It opens nothing by itself;
/// the sealed passwords live in each project's `db-secrets.toml`.
pub fn db_key() -> CredentialId {
    CredentialId {
        harness: "db".to_string(),
        name: "secrets-key".to_string(),
    }
}

/// Where a protected wiki's password is filed — a sixth namespace, keyed by the source's id
/// alone, so renaming the source never moves the material (`D206`).
pub fn wiki_key(source: KbSourceId) -> CredentialId {
    CredentialId {
        harness: "kb-wiki".to_string(),
        name: source.to_string(),
    }
}

/// Where one connection's token is filed.
///
/// The harness slot names the provider and the name is the connection's own id, so several
/// identities at one provider are several credentials with nothing to collide over.
pub fn key(provider: ProviderId, id: ConnectionId) -> CredentialId {
    CredentialId {
        harness: format!("connector:{}", slug(provider)),
        name: id.to_string(),
    }
}

/// Where a registration's client *secret* is filed — a different namespace, because it identifies
/// Kubiq rather than the user, and there is one per registration rather than one per connection.
///
/// Keyed by the registration's id and not by its provider and instance, which is what lets two
/// registrations on one install hold two different secrets.
pub fn app_key(app: OauthAppId) -> CredentialId {
    CredentialId {
        harness: "connector-app".to_string(),
        name: app.to_string(),
    }
}

/// The same `Validity` → `LoginStatus` reading the harness half already uses, so a connection and a
/// harness login cannot come to disagree about what "expired" means.
pub fn validity(validity: Validity) -> LoginStatus {
    match validity {
        Validity::Empty => LoginStatus::Missing,
        Validity::Valid {
            expires_at_ms: Some(expires_at_ms),
        } => LoginStatus::Valid { expires_at_ms },
        Validity::Valid {
            expires_at_ms: None,
        }
        | Validity::Unknown => LoginStatus::Unknown,
        Validity::Expired { expires_at_ms } => LoginStatus::Expired { expires_at_ms },
    }
}

fn blob(bytes: Vec<u8>) -> CredentialBlob {
    CredentialBlob {
        name: BLOB.to_string(),
        rel_path: BLOB.into(),
        bytes,
    }
}

/// The provider's name in a credential id. Serde already knows it, and asking serde keeps the two
/// spellings from drifting.
pub(crate) fn slug(provider: ProviderId) -> String {
    serde_json::to_value(provider)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{provider:?}").to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_manager::credentials::MemorySecretStore;

    #[test]
    fn a_runbooks_secrets_are_one_item_per_document() {
        let store = Store::with_secrets(Box::new(MemorySecretStore::new()));
        let doc = "p1:ops-rotate";
        assert!(store.runbook_secrets(doc).is_empty());
        store.set_runbook_secret(doc, "TOKEN", Some("t0p")).unwrap();
        store.set_runbook_secret(doc, "PASS", Some("pw")).unwrap();
        store.set_runbook_secret("p2:ops-rotate", "TOKEN", Some("other")).unwrap();
        let values = store.runbook_secrets(doc);
        assert_eq!(values.get("TOKEN").map(String::as_str), Some("t0p"));
        assert_eq!(values.get("PASS").map(String::as_str), Some("pw"));
        store.set_runbook_secret(doc, "TOKEN", None).unwrap();
        store.set_runbook_secret(doc, "PASS", None).unwrap();
        assert!(store.runbook_secrets(doc).is_empty());
        assert_eq!(store.runbook_secrets("p2:ops-rotate").len(), 1);
        assert_eq!(runbook_key(doc).harness, "runbook");
    }

    #[test]
    fn a_secret_of_a_space_is_for_one_source_of_code() {
        let store = Store::with_secrets(Box::new(MemorySecretStore::new()));
        let get = |identity: &str, name: &str| store.space_secret(identity, name).unwrap();
        store.set_space_secret("a.b/1", "key", Some("one")).unwrap();
        store.set_space_secret("a.b/1", "Key", Some("big")).unwrap();
        store.set_space_secret("a.b/2", "key", Some("two")).unwrap();
        assert_eq!(get("a.b/1", "key").as_deref(), Some("one"));
        assert_eq!(get("a.b/2", "key").as_deref(), Some("two"));
        store.set_space_secret("a.b/1", "key", None).unwrap();
        assert_eq!(get("a.b/1", "key"), None);
        assert_eq!(get("a.b/1", "Key").as_deref(), Some("big"));
        // Good as a file name on each system.
        let name = space_key("a.b/1", "key").name;
        assert!(name.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
    }
}
