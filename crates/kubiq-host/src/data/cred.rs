//! A connection's credential reference turned into the value a driver opens with. **The only
//! code in `data/` that reads a secret**, and nothing it builds is stored.
//!
//! The driver's [`AuthOption`] decides the kind; the connection's [`CredentialRef`] supplies the
//! reference:
//!
//! | Auth kind | Reference | Credential |
//! |---|---|---|
//! | `None` | — | `None` |
//! | `Secret` | `Sealed` | `Secret(parts)`, the sealed parts or the form's unsaved ones |
//! | `SshProfile` | `SshProfile(id)` | `Transport`: the stdio of `ssh … -s <target> sftp` |
//! | `Connection` | `Connection(id)` | `Bearer`: a token to the option's resource, on demand |
//! | `Ambient` | `Ambient` (this machine's choice, `D291`) | `Ambient` |

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kubiq_proto::connectors::Connection;
use kubiq_proto::ids::{ConnectionId, ProjectId};
use kubiq_proto::store::{
    AuthKind, AuthOption, CredentialRef, DriverSpec, StoreConnection, StoreErrorKind, StoreFailure,
};
use kubiq_store::{Credential, SecretParts, StoreError, TokenSource, Transport};

use super::secrets::StoreSecrets;
use crate::connectors::refresh::TokenError;
use crate::connectors::store::Store;
use crate::db::SshLookup;
use crate::settings::Settings;

/// How much of `ssh`'s standard error a failure sentence keeps.
const MAX_STDERR: usize = 4 * 1024;

/// How long a failed open waits for `ssh` to finish writing why.
const STDERR_GRACE: Duration = Duration::from_secs(2);

/// What the host redeems a Kubiq connection through. `None` in a test.
#[derive(Clone)]
pub struct TokenReach {
    pub settings: Arc<Settings>,
    pub store: Arc<Store>,
}

/// Where a consent URL a token source met is left for the session to read: the driver sees a
/// plain [`StoreError::Denied`], and the interface needs the URL.
pub type ConsentSlot = Arc<Mutex<Option<String>>>;

/// Everything a resolve reads besides the connection.
pub struct Sources<'a> {
    pub project: ProjectId,
    pub secrets: &'a StoreSecrets,
    pub ssh: &'a SshLookup,
    pub config_root: &'a Path,
    pub tokens: Option<&'a TokenReach>,
    pub consent: &'a ConsentSlot,
}

/// What `ssh` said on its standard error, for a failed SFTP open.
#[derive(Clone)]
pub struct SshDiag {
    stderr: Arc<Mutex<String>>,
    done: flume::Receiver<()>,
}

impl SshDiag {
    /// The failure an open that ended in `error` really is: a refused login or host key, in
    /// `ssh`'s own words, when `ssh` said anything.
    pub fn explain(&self, error: StoreError) -> StoreError {
        let _ = self.done.recv_timeout(STDERR_GRACE);
        let said = self
            .stderr
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .trim()
            .to_string();
        if said.is_empty() {
            return error;
        }
        if kubiq_proto::ssh::is_host_key_failure(&said) {
            return StoreError::Denied(format!("the SSH host key was refused: {said}"));
        }
        StoreError::Denied(said)
    }
}

/// The parts `typed` makes of `filed`, both kept to `keys` (the auth option's part names: a part
/// of another option is stale). `None` typed keeps `filed`. An empty `typed` is no parts at all
/// (*Forget*). Typed parts replace the filed parts of the same name and keep the others, so
/// typing a new client secret keeps the tenant and client ids.
fn merge(
    filed: Option<SecretParts>,
    typed: Option<SecretParts>,
    keys: &[String],
) -> Option<SecretParts> {
    let keep = |parts: SecretParts| -> SecretParts {
        parts
            .into_iter()
            .filter(|(k, _)| keys.contains(k))
            .collect()
    };
    match typed {
        Some(typed) if typed.is_empty() => Some(SecretParts::new()),
        Some(typed) => {
            let mut out = filed.map(keep).unwrap_or_default();
            out.extend(keep(typed));
            Some(out)
        }
        None => filed.map(keep),
    }
}

/// The part names of `conn`'s auth option, empty when it takes no secret.
fn secret_keys(spec: &DriverSpec, conn: &StoreConnection) -> Vec<String> {
    match auth_option(spec, &conn.auth).map(|o| &o.kind) {
        Ok(AuthKind::Secret { parts }) => parts.iter().map(|p| p.key.clone()).collect(),
        _ => Vec::new(),
    }
}

/// File a save's secret parts: `typed` merged over the sealed ones ([`merge`]). An empty result
/// forgets them. Nothing is written when nothing changes.
pub fn file_parts(
    secrets: &StoreSecrets,
    project: ProjectId,
    spec: &DriverSpec,
    conn: &StoreConnection,
    typed: Option<SecretParts>,
) -> Result<(), crate::db::secrets::SecretsError> {
    let filed = secrets.parts(project, conn.id);
    match merge(filed.clone(), typed, &secret_keys(spec, conn)) {
        Some(parts) if parts.is_empty() => secrets.forget(project, conn.id),
        Some(parts) if Some(&parts) != filed.as_ref() => {
            secrets.set(project, conn.id, &parts).map(|_| ())
        }
        _ => Ok(()),
    }
}

/// The credential `conn` opens with, under `spec`'s auth option. `parts` is merged over the
/// sealed parts (a Test with the form's unsaved values), as a save merges them.
pub fn resolve(
    src: &Sources<'_>,
    spec: &DriverSpec,
    conn: &StoreConnection,
    parts: Option<SecretParts>,
) -> Result<(Credential, Option<SshDiag>), StoreFailure> {
    let option = auth_option(spec, &conn.auth)?;
    match &option.kind {
        AuthKind::None => Ok((Credential::None, None)),
        // Only this machine's choice binds it: a shared `cred = "ambient"` alone reads `None`
        // (`D291`).
        AuthKind::Ambient { .. } if conn.cred == CredentialRef::Ambient => {
            Ok((Credential::Ambient, None))
        }
        AuthKind::Ambient { .. } => Err(config(
            "choose the ambient sign-in for this connection on this machine",
        )),
        AuthKind::Secret { .. } => {
            let filed = src.secrets.parts(src.project, conn.id);
            let parts = merge(filed, parts, &secret_keys(spec, conn))
                .filter(|p| !p.is_empty())
                .ok_or_else(|| {
                    StoreFailure::new(
                        StoreErrorKind::Config,
                        "the secret of this connection is missing; type it again",
                    )
                })?;
            Ok((Credential::Secret(parts), None))
        }
        AuthKind::SshProfile => {
            let CredentialRef::SshProfile(id) = conn.cred else {
                return Err(config("choose an SSH profile for this connection"));
            };
            let profile = (src.ssh)(id)
                .ok_or_else(|| config("the SSH profile of this connection no longer exists"))?;
            let (transport, diag) = spawn_sftp(&profile, src.config_root)?;
            Ok((Credential::Transport(transport), Some(diag)))
        }
        AuthKind::Connection { resource, .. } => {
            let CredentialRef::Connection(id) = conn.cred else {
                return Err(config("choose a Kubiq connection for this connection"));
            };
            let reach = src.tokens.ok_or_else(|| {
                StoreFailure::new(
                    StoreErrorKind::Unavailable,
                    "this host cannot redeem a Kubiq connection",
                )
            })?;
            let record = find_connection(reach, id).ok_or_else(|| {
                config("the Kubiq connection of this connection no longer exists")
            })?;
            // One redemption now, so a missing sign-in or consent fails the open with its own
            // kind rather than as a refused request later.
            crate::connectors::refresh::token_for(&reach.settings, &reach.store, &record, resource)
                .map_err(token_failure)?;
            let source = Bearer {
                reach: reach.clone(),
                record,
                resource: resource.clone(),
                consent: src.consent.clone(),
            };
            Ok((Credential::Bearer(Box::new(source)), None))
        }
    }
}

fn auth_option<'a>(spec: &'a DriverSpec, id: &str) -> Result<&'a AuthOption, StoreFailure> {
    spec.auth_option(id)
        .or_else(|| {
            if id.is_empty() {
                spec.auth.first()
            } else {
                None
            }
        })
        .ok_or_else(|| config(format!("{} has no credential choice `{id}`", spec.label)))
}

fn config(message: impl Into<String>) -> StoreFailure {
    StoreFailure::new(StoreErrorKind::Config, message)
}

fn find_connection(reach: &TokenReach, id: ConnectionId) -> Option<Connection> {
    reach
        .settings
        .host()
        .connections
        .into_iter()
        .find(|held| held.id == id)
}

/// A token failure as the interface is told it.
pub fn token_failure(error: TokenError) -> StoreFailure {
    match error {
        TokenError::NotSignedIn => StoreFailure::new(
            StoreErrorKind::NotSignedIn,
            "the Kubiq connection is not signed in",
        ),
        TokenError::NeedsConsent { url } => StoreFailure {
            kind: StoreErrorKind::NeedsConsent,
            message: "the Kubiq connection needs your consent for this resource".into(),
            consent_url: Some(url),
        },
        TokenError::Failed(why) => StoreFailure::new(
            StoreErrorKind::Denied,
            format!("the Kubiq connection gave no token: {why}"),
        ),
    }
}

/// A token to one resource through one Kubiq connection, redeemed on each ask: the connector
/// family caches it and refreshes it.
struct Bearer {
    reach: TokenReach,
    record: Connection,
    resource: String,
    consent: ConsentSlot,
}

impl TokenSource for Bearer {
    fn token(&self) -> kubiq_store::Result<String> {
        crate::connectors::refresh::token_for(
            &self.reach.settings,
            &self.reach.store,
            &self.record,
            &self.resource,
        )
        .map_err(|error| {
            let failure = token_failure(error);
            if let Some(url) = &failure.consent_url {
                *self.consent.lock().unwrap_or_else(|e| e.into_inner()) = Some(url.clone());
            }
            StoreError::Denied(failure.message)
        })
    }
}

/// Kills and reaps the `ssh` when the transport is dropped.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Start `ssh … -s <target> sftp` with its stdin and stdout piped as the transport, and its stderr
/// drained to the log and kept for a failure sentence.
fn spawn_sftp(
    profile: &kubiq_proto::settings::SshProfile,
    config_root: &Path,
) -> Result<(Transport, SshDiag), StoreFailure> {
    let root = config_root.to_string_lossy();
    let root = Some(root.as_ref()).filter(|r| !r.is_empty());
    let mut command = kubiq_proto::ssh::sftp_command(profile, root)
        .ok_or_else(|| config("the SSH profile's host cannot be reached by `ssh`"))?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        StoreFailure::new(
            StoreErrorKind::Connect,
            format!("`ssh` did not start: {error}"),
        )
    })?;
    let (Some(stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(StoreFailure::new(
            StoreErrorKind::Connect,
            "`ssh` started without its pipes",
        ));
    };
    let said = Arc::new(Mutex::new(String::new()));
    let (done_tx, done) = flume::bounded(1);
    let keep = said.clone();
    let name = profile.name.clone();
    let drained = std::thread::Builder::new()
        .name("kubiq-sftp-stderr".into())
        .spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                tracing::info!(profile = %name, "sftp ssh: {line}");
                let mut kept = keep.lock().unwrap_or_else(|e| e.into_inner());
                if kept.len() < MAX_STDERR {
                    kept.push_str(&line);
                    kept.push('\n');
                }
            }
            let _ = done_tx.send(());
        });
    if let Err(error) = drained {
        tracing::warn!("the SFTP stderr has no thread: {error}");
    }
    let transport = Transport {
        reader: Box::new(stdout),
        writer: Box::new(stdin),
        guard: Box::new(ChildGuard(child)),
    };
    Ok((transport, SshDiag { stderr: said, done }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(pairs: &[(&str, &str)]) -> SecretParts {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn an_ambient_option_opens_only_with_this_machines_choice() {
        use kubiq_proto::ids::StoreConnId;
        use kubiq_proto::store::StoreAgentAccess;
        let dir = tempfile::tempdir().unwrap();
        let secrets = StoreSecrets::new(
            dir.path().to_path_buf(),
            Arc::new(crate::db::secrets::MemoryKeys::new()),
        );
        let ssh = crate::db::tunnel::no_profiles();
        let consent = ConsentSlot::default();
        let src = Sources {
            project: ProjectId::generate(),
            secrets: &secrets,
            ssh: &ssh,
            config_root: dir.path(),
            tokens: None,
            consent: &consent,
        };
        let spec = kubiq_store::driver::azure::spec();
        let mut conn = StoreConnection {
            id: StoreConnId::generate(),
            name: "blob".into(),
            driver: spec.id.clone(),
            params: Default::default(),
            auth: "azure_cli".into(),
            // A shared file's `ambient` with no local half.
            cred: CredentialRef::None,
            read_only: false,
            agent: StoreAgentAccess::None,
        };
        assert!(resolve(&src, &spec, &conn, None).is_err());
        conn.cred = CredentialRef::Ambient;
        assert!(matches!(
            resolve(&src, &spec, &conn, None),
            Ok((Credential::Ambient, None))
        ));
    }

    #[test]
    fn a_tests_typed_parts_merge_over_the_filed_ones() {
        let keys = ["tenant_id".to_string(), "client_secret".to_string()];
        let filed = Some(parts(&[
            ("tenant_id", "t"),
            ("client_secret", "old"),
            ("sas", "stale"),
        ]));
        assert_eq!(
            merge(
                filed.clone(),
                Some(parts(&[("client_secret", "new")])),
                &keys
            ),
            Some(parts(&[("tenant_id", "t"), ("client_secret", "new")]))
        );
        assert_eq!(
            merge(filed.clone(), None, &keys),
            Some(parts(&[("tenant_id", "t"), ("client_secret", "old")]))
        );
        assert_eq!(
            merge(filed, Some(SecretParts::new()), &keys),
            Some(SecretParts::new())
        );
        assert_eq!(merge(None, None, &keys), None);
    }
}
