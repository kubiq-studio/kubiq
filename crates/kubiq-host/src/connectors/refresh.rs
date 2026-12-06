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
//! Everything here talks to a network. A caller is a worker thread, never the coordinator's.

use std::collections::HashSet;
use std::sync::{Arc, Condvar, Mutex};

use kubiq_proto::connectors::Connection;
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
    /// The provider refused the refresh token itself (`invalid_grant`). Only a new sign-in helps.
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
    let host = settings.host();
    let origin = providers::instance_origin(connection.provider, connection.instance.as_deref())
        .map_err(|error| format!("{error:?}"))?;
    let pin = host
        .trusted_certs
        .iter()
        .find(|held| held.origin == origin)
        .map(|held| held.sha256.clone());
    let instance = connection
        .instance
        .as_deref()
        .and_then(kubiq_proto::connectors::origin);
    let (client_id, source) = app::resolve(
        &host,
        connection.provider,
        instance.as_deref(),
        connection.client_id.as_deref(),
        connection.oauth_app,
    );
    let client_id = client_id.ok_or("no application to refresh as")?;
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
    let answer =
        http::post_form(pin.as_deref(), &url, &fields).map_err(|failure| format!("{failure:?}"))?;
    if let Some(error) = answer.get("error").and_then(Value::as_str) {
        let reason = format!("the provider refused the refresh: {error}");
        return Err(match error {
            "invalid_grant" => Refusal::Rejected(reason),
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
        // Some providers send the lifetime as a string.
        expires_at: answer
            .get("expires_in")
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
            })
            .map(|seconds| super::flow::now_ms() / 1000 + seconds),
        token_type: text("token_type").or_else(|| held.token_type.clone()),
        scope: text("scope").or_else(|| held.scope.clone()),
    })
}
