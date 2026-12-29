//! Connections to external services: the records, the secret store, and the flows that fill them.
//!
//! Everything answerable from a file is answered here, on the coordinator's thread — a list, a
//! rename, a delete, a stored expiry. Everything that touches a network is a [`flow`], on a thread
//! of its own, because the coordinator's thread carries keystrokes and must never wait on a
//! handshake. That is why a *probe* is a flow too: checking a connection is a network call like any
//! other, and giving it a `ConnectId` means it reports its stages, can be cancelled, and can stop on
//! a certificate exactly the way a fresh connection does.
//!
//! The records live in the host settings blob and move only through
//! [`crate::settings::Settings::update_host`], which is what lets a flow thread write one while a
//! settings dialog is open in a window.
//!
//! - `providers`: the endpoint table, one `const` row per provider
//! - `tls`: certificate verification, the machine's rules first and one pin second
//! - `http`: the requests a flow makes, one agent per request
//! - `flow`: one authentication on a thread, and the channel that is its whole cancel story
//! - `app`: which OAuth application a flow authenticates as
//! - `az`: where the Azure CLI is, and the environment the user's terminal gives it
//! - `own`: what an edition's handler may do with the connections that own a CLI sign-in
//! - `store`: where a token lives, and what it says about itself
//! - `refresh`: a token refreshed on use, one refresh at a time for each credential

pub mod app;
pub mod az;
pub mod flow;
pub mod http;
pub mod own;
pub mod providers;
pub mod refresh;
pub mod store;
pub mod tls;

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::connectors::{
    AuthKind, ConnectError, Connection, OauthApp, ProviderId, origin as as_origin,
};
use kubiq_proto::ids::{ConnectId, ConnectionId, OauthAppId};
use kubiq_proto::messages::{ConnectionInfo, LoginStatus, Message, Secret};
use kubiq_proto::providers::Reach;
use kubiq_proto::settings::{HostSettings, SettingsLayer};

use crate::reply::Reply;
use crate::settings::Settings;

pub use flow::Answer;
use store::Store;

/// The connector family, as the coordinator holds it.
pub struct Connectors {
    settings: Arc<Settings>,
    /// The platform's secret store. Constructing it does no I/O; whether it *works* is
    /// [`Store::usable`], asked before any flow opens anything.
    store: Arc<Store>,
    flows: HashMap<ConnectId, Flow>,
    /// Told when a connection got a new credential, before any window is.
    renewed: Arc<OnceLock<Renewed>>,
}

/// What wants to know that a connection has a new credential.
pub type Renewed = Box<dyn Fn(ConnectionId) + Send + Sync>;

/// One running flow, from the coordinator's side: who is watching it, and the one way to talk to it.
///
/// Dropping the sender is how a flow is cancelled — the thread's receive fails and it stops.
struct Flow {
    client: ClientId,
    answers: flume::Sender<Answer>,
}

impl Connectors {
    pub fn new(settings: Arc<Settings>, root: &Path) -> Self {
        Self::with_store(settings, Store::open(root))
    }

    /// The family over another secret store. For a test.
    pub fn with_store(settings: Arc<Settings>, store: Store) -> Self {
        Self {
            settings,
            store: Arc::new(store),
            flows: HashMap::new(),
            renewed: Arc::default(),
        }
    }

    /// Say who learns that a connection was renewed. One listener, set while the host starts.
    pub fn on_renewed(&self, told: impl Fn(ConnectionId) + Send + Sync + 'static) {
        let _ = self.renewed.set(Box::new(told));
    }

    /// Every connection, with what its stored token claims about itself.
    pub fn list(&self) -> Vec<Reply> {
        vec![Reply::Asker(Message::Connections {
            connections: self.connections(),
            bundled: providers::bundled(),
        })]
    }

    /// The user's name for a connection. Nothing else references it, so nothing else changes.
    pub fn rename(&self, connection: ConnectionId, label: String) -> Vec<Reply> {
        self.change(|host| {
            match host
                .connections
                .iter_mut()
                .find(|held| held.id == connection)
            {
                Some(held) => {
                    held.label = label;
                    Ok(())
                }
                None => Err("no such connection".to_string()),
            }
        })
    }

    /// A connection and its token, together. The pinned certificate is left alone: it belongs to
    /// the instance, and may be why another connection still works.
    pub fn delete(&self, connection: ConnectionId) -> Vec<Reply> {
        let Some(record) = self
            .settings
            .host()
            .connections
            .into_iter()
            .find(|held| held.id == connection)
        else {
            return vec![error("no such connection")];
        };
        // The record goes first. A refresh that ends now finds no connection to store a token for.
        let said = self.change(|host| {
            host.connections.retain(|held| held.id != connection);
            Ok(())
        });
        let host = self.settings.host();
        if host.connections.iter().any(|held| held.id == connection) {
            return said;
        }
        // The token goes on a thread of its own, under the connection's refresh gate: a refresh
        // in flight ([`refresh::access_token`]) finishes first and cannot store the token again
        // after the delete, and this thread never waits for it or for the keychain.
        let store = self.store.clone();
        let deleted = std::thread::Builder::new()
            .name("kubiq-connector-delete".to_string())
            .spawn(move || {
                let _gate = store.hold(&refresh::gate(connection));
                refresh::forget(connection);
                if record.own_cli {
                    // The CLI folder is the credential of this connection. No keychain item exists.
                    if let Some(home) = store.cli_home(connection)
                        && let Err(error) = std::fs::remove_dir_all(&home)
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!("a connection's CLI folder was not deleted: {error}");
                    }
                    return;
                }
                if let Err(reason) = store.delete(record.provider, connection) {
                    // The record goes anyway: a connection whose token could not be removed is
                    // still a connection the user asked to be rid of, and leaving the row would
                    // strand it.
                    tracing::warn!("a connection's token was not deleted: {reason}");
                }
            });
        if let Err(error) = deleted {
            tracing::warn!("a connection's token was not deleted: {error}");
        }
        said
    }

    /// What a connection's token says about itself.
    ///
    /// `probe: false` reads the stored expiry and calls nobody. `probe: true` is a flow, for the
    /// same reason every other network call here is.
    pub fn check(
        &mut self,
        client: ClientId,
        connection: ConnectionId,
        probe: bool,
        asker: Mailbox,
        everyone: Mailbox,
    ) -> Vec<Reply> {
        let host = self.settings.host();
        let Some(record) = host.connections.iter().find(|held| held.id == connection) else {
            return vec![error("no such connection")];
        };
        if !probe {
            return vec![Reply::Asker(Message::ConnectionStatus {
                connection,
                status: status(&host, &self.store, record, flow::now_ms()),
            })];
        }
        let provider = record.provider;
        let instance = record.instance.clone();
        let label = record.label.clone();
        let client_id = record.client_id.clone();
        // The registration the connection was made under, so a probe authenticates as the same
        // application the user first consented to.
        let oauth_app = record.oauth_app;
        self.start(
            client,
            ConnectId::generate(),
            provider,
            instance,
            label,
            AuthKind::Probe,
            client_id,
            oauth_app,
            Some(connection),
            record.via,
            None,
            asker,
            everyone,
        )
    }

    /// Ask the provider who a connection is, for a kind that no project provider signs in with.
    pub fn reach(&self, connection: ConnectionId, asker: Mailbox) {
        let (settings, store) = (self.settings.clone(), self.store.clone());
        let spawned = std::thread::Builder::new()
            .name("connector-reach".to_string())
            .spawn(move || {
                let reach = flow::reach(&settings, &store, connection);
                asker.send(Message::ConnectionReach { connection, reach });
            });
        if let Err(error) = spawned {
            tracing::error!("a connection could not be tried: {error}");
        }
    }

    /// Drop a pin. The next request to that origin validates normally.
    pub fn forget_cert(&self, origin: String) -> Vec<Reply> {
        self.change(|host| {
            host.trusted_certs.retain(|held| held.origin != origin);
            Ok(())
        })
    }

    /// Create or rewrite one named application registration.
    ///
    /// The id is minted here and not in the interface, for [`ConnectionId`]'s reason: a
    /// registration exists once it is written, and a form the user abandoned leaves nothing behind.
    /// A rewrite keeps the id, so the secret filed under it and the connections that name it are
    /// undisturbed by a rename or a change of instance.
    pub fn save_app(
        &self,
        id: Option<OauthAppId>,
        provider: ProviderId,
        name: String,
        origin: Option<String>,
        client_id: String,
    ) -> Vec<Reply> {
        let name = name.trim().to_string();
        let client_id = client_id.trim().to_string();
        if name.is_empty() {
            return vec![error("a registration needs a name")];
        }
        if client_id.is_empty() {
            return vec![error("a registration needs a client id")];
        }
        // Normalised here as well as in the interface, because this is the boundary: what a
        // registration stores has to be the same string a certificate pin and a settings match are
        // keyed by, and an unparseable URL is a refusal rather than a row nothing will ever match.
        let origin = match origin.as_deref().map(str::trim).filter(|at| !at.is_empty()) {
            None => None,
            Some(at) => match as_origin(at) {
                Some(origin) => Some(origin),
                None => return vec![error("that instance is not an absolute http or https URL")],
            },
        };
        tracing::info!(provider = provider.label(), "an app registration is saved");
        self.change(move |host| {
            let held = id.and_then(|id| host.oauth_apps.iter_mut().find(|app| app.id == id));
            match held {
                Some(app) => {
                    app.provider = provider;
                    app.name = name;
                    app.origin = origin;
                    // `has_secret` stays: only a set or a clear of the secret changes it.
                    app.client_id = client_id;
                    Ok(())
                }
                None if id.is_some() => Err("no such registration".to_string()),
                None => {
                    host.oauth_apps.push(OauthApp {
                        id: OauthAppId::generate(),
                        provider,
                        name,
                        origin,
                        client_id,
                        has_secret: false,
                    });
                    Ok(())
                }
            }
        })
    }

    /// Delete a registration and the client secret filed under it.
    ///
    /// Connections made under it are left alone: each holds its own client id, and the id it names
    /// simply matches nothing after this.
    pub fn delete_app(&self, id: OauthAppId) -> Vec<Reply> {
        if let Err(reason) = self.store.clear_app_secret(id) {
            // The row goes anyway, on [`Self::delete`]'s reasoning: leaving it would strand a
            // registration the user asked to be rid of.
            tracing::warn!("a registration's client secret was not deleted: {reason}");
        }
        self.change(|host| {
            let before = host.oauth_apps.len();
            host.oauth_apps.retain(|app| app.id != id);
            if host.oauth_apps.len() == before {
                return Err("no such registration".to_string());
            }
            Ok(())
        })
    }

    /// Store a registration's client secret, and record that there is one.
    ///
    /// The `has_secret` flag lives on the [`OauthApp`] row rather than being asked of the keychain
    /// on every read, so the two are written together or not at all.
    pub fn set_app_secret(&self, app: OauthAppId, secret: Secret) -> Vec<Reply> {
        if let Err(reason) = self.store.set_app_secret(app, secret.expose()) {
            return vec![error(&reason)];
        }
        tracing::info!("a client secret is stored in the credential store");
        self.change(|host| app_row(host, app).map(|row| row.has_secret = true))
    }

    /// Forget a stored client secret. Its own operation rather than an empty one, because clearing
    /// a credential should not look like setting one.
    pub fn clear_app_secret(&self, app: OauthAppId) -> Vec<Reply> {
        if let Err(reason) = self.store.clear_app_secret(app) {
            return vec![error(&reason)];
        }
        tracing::info!("a client secret is deleted from the credential store");
        self.change(|host| app_row(host, app).map(|row| row.has_secret = false))
    }

    /// Ask the provider whether it knows an application, on a thread of its own.
    #[allow(clippy::too_many_arguments)]
    pub fn check_app(
        &self,
        check: ConnectId,
        app: Option<OauthAppId>,
        provider: ProviderId,
        origin: Option<String>,
        client_id: String,
        secret: Option<Secret>,
        asker: Mailbox,
    ) {
        let (settings, store) = (self.settings.clone(), self.store.clone());
        let spawned = std::thread::Builder::new()
            .name("connector-app-check".to_string())
            .spawn(move || {
                let origin = origin.as_deref().and_then(as_origin);
                let host = settings.host();
                let held = app
                    .and_then(|id| host.oauth_apps.iter().find(|held| held.id == id))
                    .filter(|held| held.has_secret);
                // A stored secret goes only where it was stored for.
                let secret = match (secret, held) {
                    (Some(typed), _) => Ok(Some(typed)),
                    (None, None) => Ok(None),
                    (None, Some(held))
                        if held.provider != provider
                            || held.origin != origin
                            || held.client_id != client_id =>
                    {
                        Err("The provider, the URL or the client id changed. Type the secret \
                             again to check it.")
                    }
                    (None, Some(held)) => store
                        .app_secret(held.id)
                        .map(|secret| Some(Secret::new(secret)))
                        .ok_or("The stored secret cannot be read from the credential store."),
                };
                let rows = match secret {
                    Ok(secret) => flow::check_app(
                        &host,
                        provider,
                        origin.as_deref(),
                        &client_id,
                        secret.as_ref(),
                    ),
                    Err(why) => vec![Reach {
                        label: "Client secret".into(),
                        ok: false,
                        note: why.into(),
                        link: None,
                    }],
                };
                for row in &rows {
                    let (provider, way, note) = (provider.label(), &row.label, &row.note);
                    match row.ok {
                        true => tracing::info!(provider, %way, "an app registration works: {note}"),
                        false => {
                            tracing::warn!(provider, %way, "an app registration does not work: {note}")
                        }
                    }
                }
                asker.send(Message::OauthAppChecked { check, rows });
            });
        if let Err(error) = spawned {
            tracing::error!("an app registration could not be checked: {error}");
        }
    }

    /// Start authenticating. Mints a flow, not a connection — an abandoned flow leaves nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        client: ClientId,
        connect_id: ConnectId,
        provider: ProviderId,
        instance: Option<String>,
        label: String,
        auth: AuthKind,
        client_id: Option<String>,
        oauth_app: Option<OauthAppId>,
        via: Option<ConnectionId>,
        replaces: Option<ConnectionId>,
        asker: Mailbox,
        everyone: Mailbox,
    ) -> Vec<Reply> {
        // Refused before a browser opens. The flow asks again before it writes.
        if let Some(id) = replaces
            && let Err(error) = renews(&self.settings.host(), id, provider, instance.as_deref())
        {
            return vec![Reply::Asker(Message::ConnectFailed { connect_id, error })];
        }
        self.start(
            client, connect_id, provider, instance, label, auth, client_id, oauth_app, None, via,
            replaces, asker, everyone,
        )
    }

    /// Abandon a flow. Dropping the sender is the whole operation: the thread's next receive fails.
    pub fn cancel(&mut self, connect_id: ConnectId) {
        self.flows.remove(&connect_id);
    }

    /// Hand a waiting flow what it asked for.
    pub fn answer(&mut self, connect_id: ConnectId, answer: Answer) -> Vec<Reply> {
        match self.flows.get(&connect_id) {
            // The channel holds one; a flow that is not waiting is a flow that already moved on.
            Some(flow) => match flow.answers.try_send(answer) {
                Ok(()) => Vec::new(),
                Err(_) => vec![error("that flow is no longer waiting")],
            },
            None => vec![error("no such connect flow")],
        }
    }

    /// A window went. Every flow it was watching goes with it.
    pub fn client_gone(&mut self, client: ClientId) {
        self.flows.retain(|_, flow| flow.client != client);
    }

    /// The secret store, for the one other family that needs a connection's token.
    ///
    /// Lent rather than opened a second time: two stores over one directory would be two answers
    /// to [`Store::usable`], and the whole point of that probe is that there is one.
    pub fn store(&self) -> Arc<Store> {
        self.store.clone()
    }

    /// The connections as an extension handler reaches them ([`crate::ext::Ctx`]).
    pub fn own_sign_ins(&self) -> own::OwnSignIns {
        own::OwnSignIns::new(self.settings.clone(), self.store.clone())
    }

    /// Every connection as the interface is told about it.
    pub fn connections(&self) -> Vec<ConnectionInfo> {
        infos(&self.settings.host(), Some(&self.store), flow::now_ms())
    }

    /// The one path that starts a thread, shared by [`Self::begin`] and a probe.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &mut self,
        client: ClientId,
        connect_id: ConnectId,
        provider: ProviderId,
        instance: Option<String>,
        label: String,
        auth: AuthKind,
        client_id: Option<String>,
        oauth_app: Option<OauthAppId>,
        connection: Option<ConnectionId>,
        via: Option<ConnectionId>,
        replaces: Option<ConnectionId>,
        asker: Mailbox,
        everyone: Mailbox,
    ) -> Vec<Reply> {
        // Reaped where they are minted, so a finished flow's row never outlives the next start.
        self.flows.retain(|_, flow| !flow.answers.is_disconnected());
        // Asked before anything opens: the application never writes a bearer token to a plaintext
        // file, so a machine with no usable secret store is refused here rather than after a
        // browser has already been sent somewhere.
        if let Err(reason) = self.store.usable() {
            tracing::warn!("no secure credential store: {reason}");
            return vec![Reply::Asker(Message::ConnectFailed {
                connect_id,
                error: ConnectError::NoSecureStore,
            })];
        }
        tracing::info!(
            provider = provider.label(),
            way = ?auth,
            server = instance.as_deref().and_then(as_origin),
            "a connector sign-in started"
        );
        let (answers, queue) = flume::bounded::<Answer>(1);
        self.flows.insert(connect_id, Flow { client, answers });
        flow::spawn(flow::Job {
            connect_id,
            provider,
            instance,
            label,
            auth,
            client_id,
            oauth_app,
            connection,
            via,
            replaces,
            renewed: self.renewed.clone(),
            answers: queue,
            settings: self.settings.clone(),
            store: self.store.clone(),
            asker,
            everyone,
        });
        vec![Reply::Asker(Message::ConnectPending {
            connect_id,
            stage: kubiq_proto::connectors::ConnectStage::Opening,
        })]
    }

    /// Change a record and tell everybody. Every write in this file ends the same way: the settings
    /// blob the records live in, then the list drawn from it.
    fn change(&self, edit: impl FnOnce(&mut HostSettings) -> Result<(), String>) -> Vec<Reply> {
        let mut refused = None;
        let written = self.settings.update_host(|host| {
            refused = edit(host).err();
        });
        if let Some(reason) = refused {
            return vec![error(&reason)];
        }
        match written {
            Err(reason) => vec![error(&reason)],
            Ok(host) => announcement(&host, &self.store)
                .into_iter()
                .map(Reply::Everyone)
                .collect(),
        }
    }
}

/// What every window is told after the records changed: the settings blob they live in, then the
/// list drawn from it.
fn announcement(host: &HostSettings, store: &Store) -> [Message; 2] {
    [
        Message::Settings {
            layer: SettingsLayer::Host,
            value: serde_json::to_string(host).ok(),
        },
        Message::Connections {
            connections: infos(host, Some(store), flow::now_ms()),
            bundled: providers::bundled(),
        },
    ]
}

/// The records, with what the store and the pin list add to them.
///
/// Shared with the flow threads, which announce the same list after a write — one place that
/// decides what a `ConnectionInfo` is.
pub fn infos(settings: &HostSettings, store: Option<&Store>, now_ms: i64) -> Vec<ConnectionInfo> {
    settings
        .connections
        .iter()
        .map(|connection| ConnectionInfo {
            status: match store {
                Some(store) => status(settings, store, connection, now_ms),
                None => LoginStatus::Missing,
            },
            pinned: connection
                .instance
                .as_deref()
                .and_then(kubiq_proto::connectors::origin)
                .is_some_and(|origin| {
                    settings
                        .trusted_certs
                        .iter()
                        .any(|held| held.origin == origin)
                }),
            connection: connection.clone(),
        })
        .collect()
}

/// What the credential of `connection` says about itself, without a network call.
///
/// A connection signed in through an Entra connection ([`AuthKind::Entra`]) has no token of its
/// own: it reads that connection's status, and `Missing` once that connection is gone.
pub fn status(
    settings: &HostSettings,
    store: &Store,
    connection: &Connection,
    now_ms: i64,
) -> LoginStatus {
    match connection.auth {
        AuthKind::Entra => match via(settings, connection) {
            Some(entra) => status(settings, store, entra, now_ms),
            None => LoginStatus::Missing,
        },
        AuthKind::Cli if connection.own_cli => store.cli_status(connection.id),
        _ => store.status(connection.provider, connection.id, now_ms),
    }
}

/// The Entra connection that signs `connection` in, while it exists. `None` for a connection
/// that names none, or names one that was deleted.
pub fn via<'a>(settings: &'a HostSettings, connection: &Connection) -> Option<&'a Connection> {
    let id = connection.via?;
    settings
        .connections
        .iter()
        .find(|held| held.id == id && held.provider == ProviderId::Entra)
}

/// The connection that a flow renews, or why it cannot. Everything that uses a connection keeps ids
/// of its server, so the new credential must be one for the same provider and the same server.
pub fn renews(
    settings: &HostSettings,
    id: ConnectionId,
    provider: ProviderId,
    instance: Option<&str>,
) -> Result<Connection, ConnectError> {
    let refused = |why: &str| Err(ConnectError::NotRenewed(why.to_string()));
    let Some(held) = settings.connections.iter().find(|held| held.id == id) else {
        return refused("This connection was deleted. Add a new one.");
    };
    if held.provider != provider {
        return refused(
            "This connection is for another provider. Add a new one for this provider.",
        );
    }
    // A flow of this host would sign in as whoever the user's own CLI is signed in as (`D308`).
    if held.own_cli {
        return refused(
            "This connection has an Azure CLI sign-in of its own. Sign it in where it was made.",
        );
    }
    // An Azure DevOps connection from before the organization was required names none.
    let unnamed = provider == ProviderId::AzureDevops && held.instance.is_none();
    let place = |instance: Option<&str>| {
        let address = instance.unwrap_or_default().trim().trim_end_matches('/');
        let address = address.to_lowercase();
        // The cloud's own address is the cloud.
        Some(address).filter(|address| {
            !address.is_empty() && *address != providers::of(provider).cloud_web.to_lowercase()
        })
    };
    if !unnamed && place(held.instance.as_deref()) != place(instance) {
        return refused("This connection is for another server. Add a new one for this server.");
    }
    Ok(held.clone())
}

/// One registration by id. A secret can only be set on a registration that exists, since the id it
/// would be filed under is the row's.
fn app_row(settings: &mut HostSettings, id: OauthAppId) -> Result<&mut OauthApp, String> {
    settings
        .oauth_apps
        .iter_mut()
        .find(|app| app.id == id)
        .ok_or_else(|| "no such registration".to_string())
}

fn error(reason: &str) -> Reply {
    tracing::warn!("a connector request is refused: {reason}");
    Reply::Asker(Message::ConnectorError {
        error: reason.to_string(),
    })
}
