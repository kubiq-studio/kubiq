//! A connection's token, refreshed on use, and the single-flight gate that MCP grants share.
//!
//! A token that expires within [`SKEW_SECS`] and has a refresh token is refreshed **before** it is
//! handed out, at the provider's token endpoint, as the application the connection was made under.
//! The refreshed token replaces the stored one. A provider that sends no new refresh token keeps
//! the old one.
//!
//! **One refresh at a time for each credential.** [`Flights`] is an in-memory gate keyed by a
//! string: two threads that want the same token wait for each other, and the second reads what the
//! first stored. The MCP grant store holds the same gate (`crate::mcp::auth`), so one path refreshes
//! both kinds of credential (`D248`).
//!
//! **A token for a resource.** [`token_for`] is what a data connection asks: an Entra connection
//! redeems its refresh token for the resource named (`<resource>/.default`), or asks the Azure CLI
//! when it was made through [`AuthKind::Cli`]. Those tokens live in memory only, keyed by the
//! connection and the resource, until [`SKEW_SECS`] before they expire. Every other provider
//! ignores the resource and answers [`access_token`].
//!
//! Everything here talks to a network. A caller is a worker thread, never the coordinator's.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use kubiq_proto::connectors::{AZURE_DEVOPS_RESOURCE, AuthKind, Connection, ProviderId};
use kubiq_proto::ids::ConnectionId;
use serde_json::Value;

use crate::settings::Settings;

use super::store::{Store, Token};
use super::{app, http, providers};

/// How long before expiry a token is refreshed, in seconds.
pub const SKEW_SECS: i64 = 60;

/// The keys that are being refreshed now. See the module header.
#[derive(Default)]
pub struct Flights {
    busy: Mutex<HashSet<String>>,
    free: Condvar,
}

/// One key held in [`Flights`], given back on drop.
pub struct Flight {
    flights: Arc<Flights>,
    key: String,
}

impl Flights {
    /// Hold `key`. Blocks while another thread holds it.
    pub fn hold(self: &Arc<Self>, key: &str) -> Flight {
        let mut busy = self
            .busy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while busy.contains(key) {
            busy = self
                .free
                .wait(busy)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        busy.insert(key.to_string());
        Flight {
            flights: Arc::clone(self),
            key: key.to_string(),
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        let mut busy = self
            .flights
            .busy
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        busy.remove(&self.key);
        self.flights.free.notify_all();
    }
}

/// The name of the refresh gate of connection `id` in [`Store::hold`]. A delete holds it too.
pub fn gate(id: kubiq_proto::ids::ConnectionId) -> String {
    format!("connector:{id}")
}

/// The access token of `connection`, refreshed first when it expires within [`SKEW_SECS`] and the
/// store holds a refresh token. `None` when no token is stored.
///
/// A refresh that fails gives the stored token back: the request that uses it then fails the way
/// an expired token always did. A refresh the provider refuses with `invalid_grant` drops the
/// refresh token, so the connection reads `Expired` until the user reconnects it, and no later use
/// asks again. A refreshed token that the store does not take is kept in memory, because the
/// provider may have rotated the refresh token, and stored at the next use.
pub fn access_token(settings: &Settings, store: &Store, connection: &Connection) -> Option<String> {
    if connection.auth == AuthKind::Entra {
        return match via_token(settings, store, connection) {
            Ok(token) => Some(token),
            Err(error) => {
                tracing::warn!(connection = %connection.id, "no Azure DevOps token from the Entra connection: {error}");
                None
            }
        };
    }
    let stale = |token: &Token| {
        token.refresh_token.is_some()
            && token
                .expires_at
                .is_some_and(|at| at <= super::flow::now_ms() / 1000 + SKEW_SECS)
    };
    let read = || {
        store
            .unsaved(connection.id)
            .or_else(|| store.token(connection.provider, connection.id))
    };
    let held = read()?;
    if !stale(&held) && store.unsaved(connection.id).is_none() {
        return Some(held.access_token);
    }
    let _flight = store.hold(&gate(connection.id));
    // Read again under the gate: another thread may have refreshed it while this one waited.
    let held = read()?;
    if store.unsaved(connection.id).is_some() {
        keep(store, connection, &held);
    }
    if !stale(&held) {
        return Some(held.access_token);
    }
    match refresh(settings, store, connection, &held) {
        Ok(fresh) => {
            keep(store, connection, &fresh);
            Some(fresh.access_token)
        }
        Err(Refusal::Rejected(error)) => {
            tracing::warn!(connection = %connection.id, "the token was not refreshed, and will not be: {error}");
            let now = super::flow::now_ms() / 1000;
            let expired = Token {
                refresh_token: None,
                expires_at: held.expires_at.map(|at| at.min(now)),
                ..held.clone()
            };
            keep(store, connection, &expired);
            Some(held.access_token)
        }
        Err(Refusal::Failed(error)) => {
            tracing::warn!(connection = %connection.id, "the token was not refreshed: {error}");
            Some(held.access_token)
        }
    }
}

/// Store `token` as the token of `connection`. When the store refuses, keep it in memory for the
/// next use to store.
fn keep(store: &Store, connection: &Connection, token: &Token) {
    match store.put(connection.provider, connection.id, token) {
        Ok(()) => store.keep_unsaved(connection.id, None),
        Err(error) => {
            tracing::warn!(connection = %connection.id, "a refreshed token was not stored, and is kept until the next use: {error}");
            store.keep_unsaved(connection.id, Some(token.clone()));
        }
    }
}

/// Why a refresh gave no token.
enum Refusal {
    /// The provider refused the refresh token itself (`invalid_grant`, or `bad_refresh_token` at
    /// GitHub). Only a new sign-in helps.
    Rejected(String),
    /// Anything else: the network, the provider, a missing application.
    Failed(String),
}

impl From<String> for Refusal {
    fn from(error: String) -> Self {
        Refusal::Failed(error)
    }
}

impl From<&str> for Refusal {
    fn from(error: &str) -> Self {
        Refusal::Failed(error.to_string())
    }
}

/// One refresh at the provider's token endpoint. The pin the user vouched for at the instance
/// applies, as it does to every other request of the connection.
fn refresh(
    settings: &Settings,
    store: &Store,
    connection: &Connection,
    held: &Token,
) -> Result<Token, Refusal> {
    let refresh_token = held.refresh_token.as_deref().ok_or("no refresh token")?;
    // Entra's v2 endpoint wants the scopes again on a refresh: the ones the connection was made
    // with, so the stored token stays a Graph token.
    let scope = (connection.provider == ProviderId::Entra)
        .then_some(providers::of(ProviderId::Entra).scopes);
    let answer = redeem(settings, store, connection, refresh_token, scope)?;
    if let Some(error) = answer.get("error").and_then(Value::as_str) {
        let reason = format!("the provider refused the refresh: {error}");
        return Err(match error {
            // GitHub has a word of its own for a refresh token that is used, expired or revoked.
            "invalid_grant" | "bad_refresh_token" => Refusal::Rejected(reason),
            _ => Refusal::Failed(reason),
        });
    }
    let access_token = answer
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or("the answer has no access_token")?;
    let text = |key: &str| answer.get(key).and_then(Value::as_str).map(str::to_string);
    Ok(Token {
        access_token: access_token.to_string(),
        // Rotation: a new refresh token replaces the old one, and no new one keeps it.
        refresh_token: text("refresh_token").or_else(|| held.refresh_token.clone()),
        expires_at: lifetime(&answer).map(|seconds| super::flow::now_ms() / 1000 + seconds),
        token_type: text("token_type").or_else(|| held.token_type.clone()),
        scope: text("scope").or_else(|| held.scope.clone()),
    })
}

/// The lifetime of a token answer, in seconds. Some providers send it as a string.
fn lifetime(answer: &Value) -> Option<i64> {
    answer.get("expires_in").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

/// One `refresh_token` grant at the connection's token endpoint, as the application the
/// connection was made under, with `scope` when there is one. The answer is the provider's body,
/// a refusal included: the caller reads `error` its own way.
fn redeem(
    settings: &Settings,
    store: &Store,
    connection: &Connection,
    refresh_token: &str,
    scope: Option<&str>,
) -> Result<Value, String> {
    let host = settings.host();
    let own = providers::own_server(connection.provider, connection.instance.as_deref());
    let origin = providers::instance_origin(connection.provider, own)
        .map_err(|error| format!("{error:?}"))?;
    let pin = host
        .trusted_certs
        .iter()
        .find(|held| held.origin == origin)
        .map(|held| held.sha256.clone());
    let instance = own.and_then(kubiq_proto::connectors::origin);
    let (client_id, source) = app::resolve(
        &host,
        connection.provider,
        instance.as_deref(),
        connection.client_id.as_deref(),
        connection.oauth_app,
    );
    let client_id = client_id.ok_or_else(|| "no application to refresh as".to_string())?;
    let secret = source
        .registration()
        .and_then(|app| store.app_secret(app))
        .unwrap_or_default();
    let url = providers::web_url(
        connection.provider,
        connection.instance.as_deref(),
        providers::of(connection.provider).token,
    )
    .map_err(|error| format!("{error:?}"))?;
    let mut fields = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id.as_str()),
    ];
    if !secret.is_empty() {
        fields.push(("client_secret", secret.as_str()));
    }
    if let Some(scope) = scope {
        fields.push(("scope", scope));
    }
    http::post_form(pin.as_deref(), &url, &fields).map_err(|failure| format!("{failure:?}"))
}

// ── a token for a resource ───────────────────────────────────────────

/// Microsoft Graph, the resource an Entra connection's own token is for. What the Azure CLI flow
/// asks for to learn who is signed in.
pub const GRAPH: &str = "https://graph.microsoft.com";

/// Why [`token_for`] gave no token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenError {
    /// Nothing to redeem: no token is stored, the refresh token was refused, or the Azure CLI is
    /// signed out. Only a new sign-in helps.
    NotSignedIn,
    /// The user (or an administrator) must consent to the resource, or sign in again for a policy
    /// such as MFA (`AADSTS65001`, `interaction_required`). The interface opens `url`.
    NeedsConsent { url: String },
    /// Anything else: the network, the provider, the CLI.
    Failed(String),
}

impl std::fmt::Display for TokenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenError::NotSignedIn => formatter.write_str("the connection is not signed in"),
            TokenError::NeedsConsent { url } => {
                write!(formatter, "the resource needs consent at {url}")
            }
            TokenError::Failed(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for TokenError {}

/// A bearer token of `connection` for `resource` — an Azure resource id or URI such as
/// `https://storage.azure.com`.
///
/// For [`ProviderId::Entra`] it redeems the stored refresh token for `<resource>/.default`, or asks
/// the Azure CLI when the connection was made through [`AuthKind::Cli`]. The answer is cached in
/// memory until [`SKEW_SECS`] before it expires. A refresh token the provider rotates is stored
/// back. All of it runs under the connection's refresh gate, so two callers never redeem at once.
///
/// For every other provider the resource is ignored and the answer is [`access_token`].
pub fn token_for(
    settings: &Settings,
    store: &Store,
    connection: &Connection,
    resource: &str,
) -> Result<String, TokenError> {
    if connection.provider != ProviderId::Entra {
        return access_token(settings, store, connection).ok_or(TokenError::NotSignedIn);
    }
    let resource = resource.trim();
    let now = || super::flow::now_ms() / 1000;
    if let Some(token) = cache().get(connection.id, resource, now()) {
        return Ok(token);
    }
    let _flight = store.hold(&gate(connection.id));
    // Read again under the gate: another thread may have fetched it while this one waited.
    if let Some(token) = cache().get(connection.id, resource, now()) {
        return Ok(token);
    }
    let (token, expires_at) = match connection.auth {
        AuthKind::Cli => az_token(
            connection.instance.as_deref(),
            resource,
            cli_home(store, connection)?.as_deref(),
        )?,
        _ => entra_token(settings, store, connection, resource)?,
    };
    cache().put(connection.id, resource, &token, expires_at);
    Ok(token)
}

/// The Azure DevOps token of a connection made through [`AuthKind::Entra`]: a token for the Azure
/// DevOps resource from the Entra connection it names. [`TokenError::NotSignedIn`] when that
/// connection was deleted.
pub fn via_token(
    settings: &Settings,
    store: &Store,
    connection: &Connection,
) -> Result<String, TokenError> {
    let host = settings.host();
    let entra = super::via(&host, connection).ok_or(TokenError::NotSignedIn)?;
    token_for(settings, store, entra, AZURE_DEVOPS_RESOURCE)
}

/// One refresh-token redemption at the tenant's v2 endpoint, for one resource.
fn entra_token(
    settings: &Settings,
    store: &Store,
    connection: &Connection,
    resource: &str,
) -> Result<(String, i64), TokenError> {
    let held = store
        .unsaved(connection.id)
        .or_else(|| store.token(connection.provider, connection.id))
        .ok_or(TokenError::NotSignedIn)?;
    let refresh_token = held
        .refresh_token
        .as_deref()
        .ok_or(TokenError::NotSignedIn)?;
    let answer = redeem(
        settings,
        store,
        connection,
        refresh_token,
        Some(&scope_for(resource)),
    )
    .map_err(TokenError::Failed)?;
    if let Some(error) = answer.get("error").and_then(Value::as_str) {
        let description = answer
            .get("error_description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        return Err(match classify(error, description) {
            Refused::Consent => TokenError::NeedsConsent {
                url: consent_url(settings, connection, resource),
            },
            Refused::SignedOut => {
                tracing::warn!(connection = %connection.id, "the refresh token was refused: {error}");
                // As [`access_token`] does: drop the refresh token, so the connection reads
                // `Expired` and no later use asks again.
                let now = super::flow::now_ms() / 1000;
                let expired = Token {
                    refresh_token: None,
                    expires_at: Some(held.expires_at.map_or(now, |at| at.min(now))),
                    ..held.clone()
                };
                keep(store, connection, &expired);
                TokenError::NotSignedIn
            }
            Refused::Other => {
                TokenError::Failed(format!("the provider refused the token: {error}"))
            }
        });
    }
    let access = answer
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| TokenError::Failed("the answer has no access_token".to_string()))?;
    // Rotation: Entra sends a new refresh token on every redemption. Store it, and keep the
    // connection's own (Graph) access token as it is.
    if let Some(rotated) = answer.get("refresh_token").and_then(Value::as_str)
        && Some(rotated) != held.refresh_token.as_deref()
    {
        keep(
            store,
            connection,
            &Token {
                refresh_token: Some(rotated.to_string()),
                ..held.clone()
            },
        );
    }
    let expires_at = super::flow::now_ms() / 1000 + lifetime(&answer).unwrap_or(3600);
    Ok((access.to_string(), expires_at))
}

/// The scope that asks Entra for `resource`: its `.default` scope, and a refresh token again.
pub fn scope_for(resource: &str) -> String {
    format!(
        "{}/.default offline_access",
        resource.trim().trim_end_matches('/')
    )
}

/// What an Entra refusal means.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    /// Consent or an interactive sign-in is missing for this resource.
    Consent,
    /// The refresh token itself is no good.
    SignedOut,
    Other,
}

/// Read an Entra `error` and `error_description`. A consent error comes as `invalid_grant` with
/// `AADSTS65001` in the description, or as `interaction_required` / `consent_required`.
fn classify(error: &str, description: &str) -> Refused {
    if matches!(error, "interaction_required" | "consent_required")
        || description.contains("AADSTS65001")
    {
        Refused::Consent
    } else if error == "invalid_grant" {
        Refused::SignedOut
    } else {
        Refused::Other
    }
}

/// The page where the user consents to `resource` for the application the connection was made
/// under, at its tenant.
fn consent_url(settings: &Settings, connection: &Connection, resource: &str) -> String {
    let (client_id, _) = app::resolve(
        &settings.host(),
        connection.provider,
        None,
        connection.client_id.as_deref(),
        connection.oauth_app,
    );
    let authorize = providers::web_url(
        connection.provider,
        connection.instance.as_deref(),
        providers::of(connection.provider).authorize,
    )
    .unwrap_or_default();
    consent_link(&authorize, &client_id.unwrap_or_default(), resource)
}

/// The authorization URL that asks for consent to `resource`.
fn consent_link(authorize: &str, client_id: &str, resource: &str) -> String {
    use super::flow::encode;
    format!(
        "{authorize}?response_type=code&prompt=consent&client_id={}&redirect_uri={}&scope={}",
        encode(client_id),
        encode(super::flow::REDIRECT),
        encode(&scope_for(resource)),
    )
}

/// Tokens fetched for a resource, in memory only, keyed by connection and resource.
#[derive(Default)]
pub struct TokenCache {
    held: Mutex<HashMap<(ConnectionId, String), (String, i64)>>,
}

impl TokenCache {
    /// The token, while it is more than [`SKEW_SECS`] from its expiry at `now` (epoch seconds).
    pub fn get(&self, id: ConnectionId, resource: &str, now: i64) -> Option<String> {
        let held = self
            .held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.get(&(id, resource.to_string()))
            .filter(|(_, expires_at)| *expires_at - SKEW_SECS > now)
            .map(|(token, _)| token.clone())
    }

    /// Keep `token` until `expires_at` (epoch seconds).
    pub fn put(&self, id: ConnectionId, resource: &str, token: &str, expires_at: i64) {
        let mut held = self
            .held
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        held.insert((id, resource.to_string()), (token.to_string(), expires_at));
    }
}

/// Drop the resource tokens of a connection that has a new credential.
pub fn forget(id: ConnectionId) {
    cache()
        .held
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(held, _), _| *held != id);
}

fn cache() -> &'static TokenCache {
    static CACHE: OnceLock<TokenCache> = OnceLock::new();
    CACHE.get_or_init(TokenCache::default)
}

// ── the Azure CLI ────────────────────────────────────────────────────

/// The variable that names the Azure CLI's configuration folder, its sign-in included.
pub const AZURE_CONFIG_DIR: &str = "AZURE_CONFIG_DIR";

/// The CLI folder `connection` signs in from: its own when it owns one, `None` for the user's.
/// A connection that owns one and has no folder is an error, never the user's own sign-in.
pub fn cli_home(store: &Store, connection: &Connection) -> Result<Option<PathBuf>, TokenError> {
    if !connection.own_cli {
        return Ok(None);
    }
    store.cli_home(connection.id).map(Some).ok_or_else(|| {
        TokenError::Failed("this host keeps no Azure CLI folder for the connection".to_string())
    })
}

/// A token for `resource` from the Azure CLI (`az account get-access-token`), and its expiry in
/// epoch seconds. The tenant comes from the instance when it names one, and is left to the CLI's
/// own default when it is `organizations` or `common`.
///
/// `home` is the CLI configuration folder to use (`AZURE_CONFIG_DIR`). `None` is the user's own.
///
/// Blocking: the CLI is a process. A caller is a worker thread.
pub fn az_token(
    instance: Option<&str>,
    resource: &str,
    home: Option<&Path>,
) -> Result<(String, i64), TokenError> {
    let resource = resource.trim();
    if resource.is_empty() || resource.starts_with('-') || resource.chars().any(char::is_control) {
        return Err(TokenError::Failed(format!("not a resource: {resource:?}")));
    }
    // A connection's own sign-in ran as the user's terminal runs the CLI, so its tokens are asked
    // for the same way (`super::az`).
    let mut command = match home {
        Some(home) => super::az::discover()
            .ok_or_else(|| TokenError::Failed(super::az::MISSING.to_string()))?
            .command(home),
        None => Command::new(if cfg!(windows) { "az.cmd" } else { "az" }),
    };
    command.args([
        "account",
        "get-access-token",
        "--resource",
        resource,
        "--output",
        "json",
    ]);
    if let Some(tenant) = cli_tenant(instance) {
        command.args(["--tenant", tenant]);
    }
    command.stdin(std::process::Stdio::null());
    kubiq_proto::ssh::no_window(&mut command);
    let output = command.output().map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            TokenError::Failed("the Azure CLI (az) is not installed or not on the PATH".to_string())
        }
        _ => TokenError::Failed(format!("the Azure CLI did not start: {error}")),
    })?;
    if !output.status.success() {
        return Err(cli_refusal(&String::from_utf8_lossy(&output.stderr)));
    }
    let body: Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| TokenError::Failed(format!("the Azure CLI answered no JSON: {error}")))?;
    cli_answer(&body, super::flow::now_ms() / 1000)
}

/// The `--tenant` to pass the CLI, if the instance names a tenant of its own.
fn cli_tenant(instance: Option<&str>) -> Option<&str> {
    providers::tenant(instance)
        .ok()
        .filter(|tenant| !matches!(*tenant, "organizations" | "common"))
}

/// What a failed `az` run means. A CLI that wants `az login` is signed out.
fn cli_refusal(stderr: &str) -> TokenError {
    if stderr.contains("az login") || stderr.contains("AADSTS700082") {
        return TokenError::NotSignedIn;
    }
    let line = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("the Azure CLI failed");
    TokenError::Failed(line.chars().take(300).collect())
}

/// The token and its expiry out of `az account get-access-token --output json`. `expires_on` is
/// epoch seconds (CLI 2.54 and later). An older CLI writes only a local time, and then the token
/// is kept five minutes.
fn cli_answer(body: &Value, now: i64) -> Result<(String, i64), TokenError> {
    let token = body
        .get("accessToken")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or_else(|| TokenError::Failed("the Azure CLI answered no accessToken".to_string()))?;
    let expires_at = body
        .get("expires_on")
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        })
        .unwrap_or(now + 300);
    Ok((token.to_string(), expires_at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resource_scope_is_its_default_scope_and_a_refresh_token() {
        assert_eq!(
            scope_for("https://storage.azure.com"),
            "https://storage.azure.com/.default offline_access"
        );
        assert_eq!(
            scope_for("https://storage.azure.com/"),
            "https://storage.azure.com/.default offline_access"
        );
        assert_eq!(
            scope_for("2ff814a6-3304-4ab8-85cb-cd0e6f879c1d"),
            "2ff814a6-3304-4ab8-85cb-cd0e6f879c1d/.default offline_access"
        );
    }

    #[test]
    fn a_cached_token_is_served_until_a_minute_before_it_expires() {
        let cache = TokenCache::default();
        let id = ConnectionId::generate();
        cache.put(id, "https://storage.azure.com", "t-1", 1_000);
        assert_eq!(
            cache.get(id, "https://storage.azure.com", 900).as_deref(),
            Some("t-1")
        );
        assert_eq!(cache.get(id, "https://storage.azure.com", 940), None);
        // Keyed by resource and by connection.
        assert_eq!(cache.get(id, "https://management.azure.com", 0), None);
        assert_eq!(
            cache.get(ConnectionId::generate(), "https://storage.azure.com", 0),
            None
        );
    }

    #[test]
    fn a_consent_error_is_told_apart_from_a_dead_refresh_token() {
        assert_eq!(
            classify(
                "invalid_grant",
                "AADSTS65001: The user or administrator has not consented to use the application"
            ),
            Refused::Consent
        );
        assert_eq!(
            classify("interaction_required", "AADSTS50076: MFA"),
            Refused::Consent
        );
        assert_eq!(classify("consent_required", ""), Refused::Consent);
        assert_eq!(
            classify(
                "invalid_grant",
                "AADSTS700082: The refresh token has expired"
            ),
            Refused::SignedOut
        );
        assert_eq!(classify("temporarily_unavailable", ""), Refused::Other);
    }

    #[test]
    fn a_consent_link_asks_for_the_resource_with_a_consent_prompt() {
        let url = consent_link(
            "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize",
            "app-1",
            "https://storage.azure.com",
        );
        assert!(url.starts_with("https://login.microsoftonline.com/organizations/"));
        assert!(url.contains("prompt=consent"));
        assert!(url.contains("client_id=app-1"));
        assert!(url.contains("scope=https%3A%2F%2Fstorage.azure.com%2F.default%20offline_access"));
    }

    #[test]
    fn the_azure_cli_answer_and_refusals_are_read() {
        let body = serde_json::json!({
            "accessToken": "eyJ0",
            "expiresOn": "2026-12-16 10:00:00.000000",
            "expires_on": 1_797_000_000,
            "tokenType": "Bearer"
        });
        assert_eq!(
            cli_answer(&body, 0).unwrap(),
            ("eyJ0".to_string(), 1_797_000_000)
        );
        // An older CLI writes no epoch: the token is kept five minutes.
        let older = serde_json::json!({ "accessToken": "eyJ0", "expiresOn": "2026-12-16 10:00" });
        assert_eq!(cli_answer(&older, 100).unwrap().1, 400);
        assert!(cli_answer(&serde_json::json!({}), 0).is_err());
        assert_eq!(
            cli_refusal("ERROR: Please run 'az login' to setup account."),
            TokenError::NotSignedIn
        );
        assert_eq!(
            cli_refusal("\nERROR: something else\nmore"),
            TokenError::Failed("ERROR: something else".to_string())
        );
        assert_eq!(cli_tenant(None), None);
        assert_eq!(cli_tenant(Some("common")), None);
        assert_eq!(cli_tenant(Some("contoso.com")), Some("contoso.com"));
    }

    fn record(provider: ProviderId, auth: AuthKind, via: Option<ConnectionId>) -> Connection {
        Connection {
            id: ConnectionId::generate(),
            provider,
            label: "work".into(),
            instance: None,
            auth,
            scopes: Vec::new(),
            account: "me".into(),
            client_id: None,
            oauth_app: None,
            via,
            own_cli: false,
        }
    }

    fn reach(connections: Vec<Connection>) -> (Settings, Store) {
        let settings = Settings::open(Box::new(crate::store::memory::MemorySettingsStore::new()));
        settings
            .update_host(|host| host.connections = connections)
            .unwrap();
        let store = Store::with_secrets(Box::new(
            agent_manager::credentials::MemorySecretStore::new(),
        ));
        (settings, store)
    }

    /// An Azure DevOps connection made through an Entra connection answers that connection's
    /// token for the Azure DevOps resource, on the path every Azure DevOps consumer uses.
    #[test]
    fn an_entra_backed_azure_devops_connection_asks_its_entra_connection() {
        let entra = record(ProviderId::Entra, AuthKind::Oauth, None);
        let devops = record(ProviderId::AzureDevops, AuthKind::Entra, Some(entra.id));
        let (settings, store) = reach(vec![entra.clone(), devops.clone()]);
        let later = super::super::flow::now_ms() / 1000 + 3600;
        cache().put(entra.id, AZURE_DEVOPS_RESOURCE, "ado-token", later);
        assert_eq!(
            access_token(&settings, &store, &devops).as_deref(),
            Some("ado-token")
        );
        assert_eq!(
            token_for(&settings, &store, &devops, "ignored").as_deref(),
            Ok("ado-token")
        );
        // Its status is the Entra connection's: nothing is stored under its own id.
        assert_eq!(
            super::super::status(&settings.host(), &store, &devops, 0),
            store.status(ProviderId::Entra, entra.id, 0)
        );
    }

    #[test]
    fn a_deleted_entra_connection_leaves_its_azure_devops_connection_signed_out() {
        let gone = ConnectionId::generate();
        let devops = record(ProviderId::AzureDevops, AuthKind::Entra, Some(gone));
        let (settings, store) = reach(vec![devops.clone()]);
        cache().put(gone, AZURE_DEVOPS_RESOURCE, "stale", i64::MAX);
        assert_eq!(access_token(&settings, &store, &devops), None);
        assert_eq!(
            via_token(&settings, &store, &devops),
            Err(TokenError::NotSignedIn)
        );
        assert_eq!(
            super::super::status(&settings.host(), &store, &devops, 0),
            kubiq_proto::messages::LoginStatus::Missing
        );
        // A `via` that names a connection at another provider is no Entra connection either.
        let github = record(ProviderId::Github, AuthKind::Token, None);
        let wrong = record(ProviderId::AzureDevops, AuthKind::Entra, Some(github.id));
        let (settings, store) = reach(vec![github, wrong.clone()]);
        assert_eq!(access_token(&settings, &store, &wrong), None);
    }

    #[test]
    fn a_resource_that_reads_as_an_option_never_reaches_the_cli() {
        assert!(matches!(
            az_token(None, "--debug", None),
            Err(TokenError::Failed(_))
        ));
    }
}
