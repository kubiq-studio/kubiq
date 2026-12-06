//! The OAuth grants of remote MCP servers, as the host keeps and spends them (`D248`).
//!
//! - [`Grants`] is agent-manager's [`GrantStore`] over the connector family's secret store, under
//!   its `mcp:grant` namespace, with an in-memory cache in front. Its lock is an in-memory
//!   single-flight gate per resource, the one a connector refresh holds too
//!   ([`crate::connectors::refresh`]): one host process is the only writer of this store.
//! - [`HostProxy`] is the proxy route's [`ProxyTarget`]: a token from [`Grants::token`], refreshed
//!   before expiry, and a window notice when a grant cannot be had.
//! - [`route_through_proxy`] is the composition rewrite. It runs on the coordinator's thread, so it
//!   reads the cache only: no network, no keychain, no lock that a refresh holds.
//! - [`announce`] tells the windows the state of each remote server, on a thread of its own.
//!
//! The sign-in flow itself is [`super::sign_in`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use agent_manager::config::{McpServer, McpTransport};
use agent_manager::mcp::oauth::{
    self, AuthError, DEFAULT_SKEW, Grant, GrantLock, GrantState, GrantStore, resource_candidates,
};
use agent_manager::registry::Registry as _;
use agent_manager::spec::McpRef;
use anyhow::anyhow;
use kubiq_proto::bus::{Mailbox, Voice};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::mcp::McpAuthStatus;
use kubiq_proto::messages::Message;
use kubiq_proto::notifications::{Family, NotificationRequest};

use crate::catalog::Catalog;
use crate::connectors::store::Store;

use super::Registry;
use super::proxy::{PREFIX, ProxyAuthError, ProxyTarget, Upstream, UpstreamTransport};

/// The grants of remote MCP servers: the connector store under `mcp:grant`, with a cache.
pub struct Grants {
    store: Arc<Store>,
    /// Every grant read or written by this process, by canonical resource. The one thing the
    /// coordinator's thread reads ([`Self::cached`]).
    cache: RwLock<HashMap<String, Grant>>,
}

impl Grants {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            cache: RwLock::default(),
        }
    }

    /// The secret store under the grants, for the question whether it works at all.
    pub fn store(&self) -> &Store {
        &self.store
    }

    /// The grant this process knows for the server at `url`, from memory only. The one read the
    /// coordinator's thread makes.
    pub fn cached(&self, url: &str) -> Option<Grant> {
        let cache = self
            .cache
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        resource_candidates(url)
            .iter()
            .find_map(|resource| cache.get(resource).cloned())
    }

    /// The grant stored for the server at `url`, read through the cache. A worker thread's call.
    pub fn find(&self, url: &str) -> Result<Option<Grant>, String> {
        oauth::find_grant(self, url).map_err(|error| format!("{error:#}"))
    }

    /// What the grant of the server at `url` is worth, with no network request. A worker
    /// thread's call.
    pub fn state(&self, url: &str) -> McpAuthStatus {
        match self.find(url) {
            Ok(Some(grant)) => status(grant.state(oauth::now_ms())),
            Ok(None) => McpAuthStatus::Missing,
            Err(error) => McpAuthStatus::Failed(error),
        }
    }

    /// An access token for the server at `url`, valid for at least [`DEFAULT_SKEW`].
    ///
    /// Under the resource's gate it reads the grant again, so a second caller waits for the first
    /// refresh and uses its result. `force` refreshes even a token that has not expired: the
    /// upstream refused it.
    pub fn token(&self, url: &str, force: bool) -> Result<String, AuthError> {
        let resource = match self.find(url).map_err(|error| anyhow!(error))? {
            Some(grant) => grant.resource,
            None => return Err(AuthError::NoGrant),
        };
        let _gate = self.lock(&resource)?;
        let grant = self.load(&resource)?.ok_or(AuthError::NoGrant)?;
        if !force && !grant.expires_within(oauth::now_ms(), DEFAULT_SKEW) {
            return Ok(grant.access_token);
        }
        let fresh = oauth::refresh(&grant)?;
        self.save(&fresh)?;
        Ok(fresh.access_token)
    }

    /// Delete every grant stored for the server at `url`.
    pub fn forget(&self, url: &str) -> Result<(), String> {
        for resource in resource_candidates(url) {
            self.delete(&resource)
                .map_err(|error| format!("{error:#}"))?;
        }
        Ok(())
    }
}

impl GrantStore for Grants {
    fn load(&self, resource: &str) -> agent_manager::Result<Option<Grant>> {
        if let Some(grant) = self
            .cache
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(resource)
        {
            return Ok(Some(grant.clone()));
        }
        let grant = self.store.grant(resource).map_err(|error| anyhow!(error))?;
        if let Some(grant) = &grant {
            self.cache
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(resource.to_string(), grant.clone());
        }
        Ok(grant)
    }

    fn save(&self, grant: &Grant) -> agent_manager::Result<()> {
        self.store
            .put_grant(grant)
            .map_err(|error| anyhow!(error))?;
        self.cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(grant.resource.clone(), grant.clone());
        Ok(())
    }

    fn delete(&self, resource: &str) -> agent_manager::Result<()> {
        self.cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(resource);
        self.store
            .delete_grant(resource)
            .map_err(|error| anyhow!(error))
    }

    fn lock(&self, resource: &str) -> agent_manager::Result<GrantLock> {
        Ok(GrantLock::new(self.store.hold(&format!("mcp:{resource}"))))
    }
}

/// The wire's word for a grant's state.
pub fn status(state: GrantState) -> McpAuthStatus {
    match state {
        GrantState::SignedIn => McpAuthStatus::SignedIn,
        GrantState::Expired => McpAuthStatus::Expired,
        GrantState::Missing => McpAuthStatus::Missing,
    }
}

/// The proxy route's source of tokens: the host's [`Grants`].
pub struct HostProxy {
    grants: Arc<Grants>,
    agents: Registry,
    /// Every window: an auth state is everyone's news.
    everyone: Mailbox,
    /// The coordinator's own inbox, where the notice for an agent is raised.
    voice: Voice,
    /// The `(agent key, server)` pairs already given a notice, so a harness that retries does not
    /// fill the bell. A token that works again clears its pair.
    told: Mutex<HashSet<(String, String)>>,
}

impl HostProxy {
    pub fn new(grants: Arc<Grants>, agents: Registry, everyone: Mailbox, voice: Voice) -> Self {
        Self {
            grants,
            agents,
            everyone,
            voice,
            told: Mutex::default(),
        }
    }
}

impl ProxyTarget for HostProxy {
    fn token(
        &self,
        key: &str,
        server: &str,
        upstream: &Upstream,
        rejected: bool,
    ) -> Result<String, ProxyAuthError> {
        match self.grants.token(&upstream.url, rejected) {
            Ok(token) => {
                let mut told = self
                    .told
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if !told.is_empty() {
                    told.remove(&(key.to_string(), server.to_string()));
                }
                Ok(token)
            }
            Err(AuthError::NoGrant) => Err(ProxyAuthError::NeedsSignIn(
                "no sign-in is stored for this server".to_string(),
            )),
            Err(AuthError::ReauthRequired(why)) => Err(ProxyAuthError::NeedsSignIn(why)),
            Err(AuthError::Transient(error)) => {
                Err(ProxyAuthError::Transient(format!("{error:#}")))
            }
        }
    }

    fn on_auth_failure(&self, key: &str, server: &str, reason: &str) {
        // A grant still held is one the server stopped taking; none at all is a sign-in never made.
        let state = match self
            .agents
            .upstream(key, server)
            .and_then(|upstream| self.grants.cached(&upstream.url))
        {
            Some(_) => McpAuthStatus::Expired,
            None => McpAuthStatus::Missing,
        };
        self.everyone.send(Message::McpAuthState {
            server: server.to_string(),
            state,
        });
        let first = self
            .told
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert((key.to_string(), server.to_string()));
        if !first {
            return;
        }
        let mut request = NotificationRequest::warning(
            Family::Agents,
            format!("MCP server {server} needs a sign-in: {reason}"),
        )
        .with_category("mcp sign-in");
        if let Some(facts) = self.agents.facts(key) {
            request = request.with_actor(facts.name);
        }
        self.voice.say(Message::RaiseNotification { request });
    }
}

/// Whether `server` is remote: an HTTP or SSE transport with a URL. Only such a server can need a
/// sign-in.
pub fn remote_url(server: &McpServer) -> Option<&str> {
    match server.transport {
        McpTransport::Stdio => None,
        McpTransport::Http | McpTransport::Sse => server.url.as_deref(),
    }
}

/// Route each remote server of a run that `needs` the proxy through the route
/// `<base>/proxy/<key>/<server>`, and record its real upstream in `agents` (`D248`).
///
/// A server is rewritten in place, so a catalog entry stays a catalog entry. It becomes an HTTP
/// server with the agent's bearer, or, with `relay`, the stdio relay of an ACP agent that takes no
/// HTTP server ([`super::relay::relay_server`]). The bearer is minted only when a server needs it.
/// No network, no keychain: the coordinator's thread runs this.
pub fn route_through_proxy(
    mcps: &mut [McpRef],
    key: &str,
    base: &str,
    relay: bool,
    agents: &Registry,
    needs: impl Fn(&McpServer) -> bool,
) {
    let mut token = None;
    for item in mcps.iter_mut() {
        let server = match item {
            McpRef::Catalog(server) | McpRef::Inline(server) => server,
            McpRef::InProcess(_) => continue,
        };
        let Some(url) = remote_url(server).map(str::to_string) else {
            continue;
        };
        if !needs(server) {
            continue;
        }
        let transport = match server.transport {
            McpTransport::Sse => UpstreamTransport::Sse,
            _ => UpstreamTransport::Http,
        };
        let route = format!("{base}/{PREFIX}/{key}/{}", server.id);
        let token: &String = token.get_or_insert_with(|| agents.token(key));
        let replacement = if relay {
            match super::relay::relay_server(&server.id, &route, token) {
                Ok(replacement) => replacement,
                Err(error) => {
                    tracing::warn!(mcp = %server.id, "the MCP relay is not available: {error:#}");
                    continue;
                }
            }
        } else {
            McpServer {
                id: server.id.clone(),
                transport: McpTransport::Http,
                command: None,
                args: Vec::new(),
                env: Default::default(),
                url: Some(route),
                headers: [(
                    "Authorization".to_string(),
                    agent_manager::mcp::security::bearer(token),
                )]
                .into(),
                oauth: None,
            }
        };
        agents.set_upstream(key, &server.id, Upstream { url, transport });
        *server = replacement;
    }
}

/// Tell `to` the sign-in state of every remote server in the catalog layers `scopes` that has an
/// `oauth` block or a stored grant, on a thread of its own. Reading the grants fills the cache the
/// composition reads.
pub fn announce(
    grants: Arc<Grants>,
    catalog: Catalog,
    scopes: Vec<Option<ProjectId>>,
    to: Mailbox,
) {
    let run = move || {
        let mut seen = HashSet::new();
        for scope in scopes {
            let Ok(entries) = catalog.layer(scope).mcps() else {
                continue;
            };
            for entry in entries {
                let Some(url) = remote_url(&entry.def) else {
                    continue;
                };
                let state = grants.state(url);
                if entry.def.oauth.is_none() && state == McpAuthStatus::Missing {
                    continue;
                }
                if seen.insert((entry.id.clone(), url.to_string())) {
                    to.send(Message::McpAuthState {
                        server: entry.id,
                        state,
                    });
                }
            }
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("kubiq-mcp-auth".to_string())
        .spawn(run)
    {
        tracing::warn!("the MCP sign-in states were not read: {error}");
    }
}
