//! Who is calling: what the host knows about each running agent, keyed by the string its URL
//! carries.
//!
//! The server is stateless — every request says who it is in its path and nothing is remembered
//! between two of them — so this is the one place identity comes from. The coordinator writes it
//! when a harness launches and takes the row out when the run is retired; the listener thread only
//! ever reads, under a read lock, because the coordinator's thread is the one thing in this
//! process that must never wait on a request being served.
//!
//! **Facts, never material.** An account is here by *id*, which is the account family's rule
//! everywhere else and is not weakened by the fact that the reader is an agent Kubiq started
//! itself: a tool call's answer is text a model may repeat anywhere.
//!
//! **The token is not a fact.** Each key also has a bearer token ([`Registry::token`]), minted
//! from the OS random source when the run is composed and dropped with the row. It lives beside
//! [`AgentFacts`], never in it, because the facts are handed to every tool and a tool's answer is
//! text. The URL says who is calling. The token proves it.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, RwLock};

use kubiq_proto::ids::TaskId;
use kubiq_proto::messages::AgentReach;

use super::proxy::{ProxyTarget, Upstream};
use super::space_user::SpaceUser;

/// Everything the built-in servers can say about one running agent.
///
/// A snapshot taken at launch rather than a handle back into the coordinator: the run's identity —
/// which account answered, which model was picked, which folder it works in — is fixed for the
/// life of the process it launched, and reading it must not need the coordinator's thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentFacts {
    /// The agent's own id, and the segment its URL carries: `AgentId` for a conversation, `PaneId`
    /// for a pane. The same string [`crate::agent::Agents`] names the run directory with.
    pub key: String,
    /// What the interface calls this agent: its title once anything has named it, else its handle
    /// ([`kubiq_proto::work::WorkAgent::title_or_handle`]). Like [`Self::mission`], not a launch
    /// snapshot — [`Registry::set_name`] refreshes it on a rename or a naming.
    pub name: String,
    /// The harness behind it, as a person reads it.
    pub harness: String,
    /// The identity it runs as, by id. Never a credential.
    pub account: Option<String>,
    /// The model it launched with, where one was picked.
    pub model: Option<String>,
    /// The harness's own permission mode, where one was picked.
    pub mode: Option<String>,
    /// The folder it works in.
    pub cwd: String,
    /// The harness's own session id, when this run was resumed into an existing conversation.
    /// `None` on a fresh start: the harness mints one and never tells Kubiq.
    pub session: Option<String>,
    /// The project the agent was started in.
    pub project: ProjectFacts,
    /// The mission this agent is in, by its parent task — what `kubiq-mission` resolves "which
    /// mission am I in" from, with no argument, out of the URL identity alone (`D102`).
    ///
    /// **Not a snapshot like the rest of this record.** Everything else here is fixed for the life
    /// of the run; this one moves, because `AssignAgent` moves it. [`Registry::set_mission`] is the
    /// one writer. An agent is in the mission of the task it is assigned to: the parent itself or
    /// one of its children.
    pub mission: Option<TaskId>,
    /// The saved remote this agent is bound to, by `SavedRemoteHost::id`, from
    /// `StartConversation.remote` — what every `kubiq-remote` call names, so the model never picks
    /// the machine (`D226`). `None` for an ordinary local agent, and always for a pane.
    pub remote: Option<String>,
    /// Whether the definition it started from grants `create_workspace` (D252,
    /// [`kubiq_proto::messages::AgentDefinition::may_create_workspace`]). False for a pane and
    /// for a run with no definition.
    pub may_create_workspace: bool,
    /// Which agents it sees through `kubiq-agents`
    /// ([`kubiq_proto::messages::AgentDefinition::reach`]). The narrowest for a pane and for a run
    /// with no definition.
    pub reach: AgentReach,
    /// `project` is not the agent's own: it works there for one call (`D328`). A dialog about that
    /// call then names the project.
    pub visits: bool,
    /// The caller is a space, and this is how a handler asks its user. `None` for a real agent.
    pub space_user: Option<SpaceUser>,
}

/// The project half of the same snapshot, as `project_info` answers it.
///
/// [`kubiq_proto::projects::ProjectRecord`] carries no description, so there is none here — a
/// field invented for an agent to read would be a field nothing writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectFacts {
    pub id: String,
    pub name: String,
    pub path: String,
    /// The swatch index the interface drew it with. Passed through as the number it is: the host
    /// holds no palette and resolves no colour (`D2`).
    pub colour: usize,
    /// The workspace the agent runs in (D252): its name, the project's for the
    /// main one.
    pub workspace: String,
    /// The branch checked out there when the agent started. Empty for a detached head.
    pub branch: String,
    /// The ref a linked workspace was branched from.
    pub base: Option<String>,
    /// The main workspace: the project's own folder.
    pub main: bool,
    /// The task or mission a linked workspace is bound to, by id.
    pub bound_to: Option<String>,
}

/// Every agent the MCP servers will answer for, by URL segment.
///
/// Cloning shares the table — the coordinator keeps one clone and the listener thread another.
#[derive(Clone, Default)]
pub struct Registry(Arc<RwLock<Table>>);

/// The facts by key, and the bearer token by key. Two maps, because a run is composed — and its
/// token written into the harness's configuration — before a pane's facts are known.
///
/// The proxy route (`D248`) adds four things: the upstream of each `(key, server)` pair, written
/// when the run is composed, the legacy `POST` endpoints issued to each pair, the proxy requests
/// in flight by budget, and the one [`ProxyTarget`] that answers the tokens.
#[derive(Default)]
struct Table {
    facts: HashMap<String, AgentFacts>,
    tokens: HashMap<String, String>,
    upstreams: HashMap<String, HashMap<String, Upstream>>,
    endpoints: HashMap<String, HashMap<String, VecDeque<String>>>,
    streams: HashMap<String, usize>,
    target: Option<Arc<dyn ProxyTarget>>,
}

/// How many legacy `POST` endpoints one `(key, server)` pair keeps. The oldest goes first.
const MAX_ENDPOINTS: usize = 8;

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember an agent, from the launch that started it. Replaces whatever was there: a relaunch
    /// of the same conversation is the same agent with fresher facts. The token is untouched.
    pub fn register(&self, facts: AgentFacts) {
        self.write().facts.insert(facts.key.clone(), facts);
    }

    /// Forget one, from the retirement that ended it, token and all. A key that is not there is
    /// not an error — every path that retires a run calls this, and only one of them launched it.
    pub fn forget(&self, key: &str) {
        let mut table = self.write();
        table.facts.remove(key);
        table.tokens.remove(key);
        table.upstreams.remove(key);
        table.endpoints.remove(key);
    }

    /// Route `key`'s proxy path for `server` to `upstream` (`D248`). Written when the run is
    /// composed, and dropped with the row by [`Self::forget`].
    pub fn set_upstream(&self, key: &str, server: &str, upstream: Upstream) {
        self.write()
            .upstreams
            .entry(key.to_string())
            .or_default()
            .insert(server.to_string(), upstream);
    }

    /// Where `key`'s proxy path for `server` goes, or `None` for a pair no run was composed with.
    pub fn upstream(&self, key: &str, server: &str) -> Option<Upstream> {
        self.read().upstreams.get(key)?.get(server).cloned()
    }

    /// Remember that the proxy route named `path` as the legacy `POST` endpoint of `key`'s
    /// `server`. A pair keeps the last [`MAX_ENDPOINTS`].
    pub(crate) fn issue_endpoint(&self, key: &str, server: &str, path: &str) {
        let mut table = self.write();
        let issued = table
            .endpoints
            .entry(key.to_string())
            .or_default()
            .entry(server.to_string())
            .or_default();
        if issued.iter().any(|held| held == path) {
            return;
        }
        if issued.len() == MAX_ENDPOINTS {
            issued.pop_front();
        }
        issued.push_back(path.to_string());
    }

    /// Whether the proxy route issued `path` as a legacy `POST` endpoint of `key`'s `server`.
    pub(crate) fn endpoint_issued(&self, key: &str, server: &str, path: &str) -> bool {
        self.read()
            .endpoints
            .get(key)
            .and_then(|servers| servers.get(server))
            .is_some_and(|issued| issued.iter().any(|held| held == path))
    }

    /// Set the one source of upstream tokens. Until it is set, every proxy path is a 404.
    pub fn set_proxy_target(&self, target: Arc<dyn ProxyTarget>) {
        self.write().target = Some(target);
    }

    /// The source of upstream tokens, when one is set.
    pub fn proxy_target(&self) -> Option<Arc<dyn ProxyTarget>> {
        self.read().target.clone()
    }

    /// Count one more proxy request in flight in the budget `key`, unless `limit` are already in
    /// flight. The caller gives it back with [`Self::release_stream`].
    pub(crate) fn claim_stream(&self, key: &str, limit: usize) -> bool {
        let mut table = self.write();
        let count = table.streams.entry(key.to_string()).or_default();
        if *count >= limit {
            return false;
        }
        *count += 1;
        true
    }

    /// Give back a count taken by [`Self::claim_stream`].
    pub(crate) fn release_stream(&self, key: &str) {
        let mut table = self.write();
        if let Some(count) = table.streams.get_mut(key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                table.streams.remove(key);
            }
        }
    }

    /// The bearer token for `key`: minted on the first ask, the same one after, until
    /// [`Self::forget`]. The run composer asks for it to write the `Authorization` header into
    /// the injected servers.
    pub fn token(&self, key: &str) -> String {
        self.write()
            .tokens
            .entry(key.to_string())
            .or_insert_with(agent_manager::mcp::security::new_token)
            .clone()
    }

    /// The token the listener checks `key`'s requests against, without minting one. `None` for a
    /// key no run was composed for, which is refused like a wrong token.
    pub fn issued_token(&self, key: &str) -> Option<String> {
        self.read().tokens.get(key).cloned()
    }

    /// Give `key` a known token, so a test can send it.
    #[cfg(test)]
    pub(crate) fn set_token(&self, key: &str, token: &str) {
        self.write()
            .tokens
            .insert(key.to_string(), token.to_string());
    }

    /// Move an agent into a mission, or out of every one — the one field of [`AgentFacts`] that
    /// changes after a launch. A key nobody registered is ignored: a mock agent and a card with no
    /// harness behind it both assign like any other, and neither has a row here.
    pub fn set_mission(&self, key: &str, mission: Option<TaskId>) {
        if let Some(facts) = self.write().facts.get_mut(key) {
            facts.mission = mission;
        }
    }

    /// Rename an agent, once anything has titled it. A key nobody registered is ignored, on the
    /// same terms as [`Self::set_mission`]: a conversation named before its harness launched has no
    /// row yet, and the launch reads the title off the live record when it registers one.
    pub fn set_name(&self, key: &str, name: &str) {
        if let Some(facts) = self.write().facts.get_mut(key) {
            facts.name = name.to_string();
        }
    }

    /// What is known about the agent a URL named, or `None` — which the listener turns into a 404,
    /// because a request naming nobody is not a protocol error, it is the wrong address.
    pub fn facts(&self, key: &str) -> Option<AgentFacts> {
        self.read().facts.get(key).cloned()
    }

    /// How many agents are registered. For tests and for the log line at startup.
    pub fn len(&self) -> usize {
        self.read().facts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A poisoned lock means a serving thread panicked mid-write. The table is a cache of facts,
    /// not an invariant anything else depends on, so it is taken back rather than propagated —
    /// refusing to answer forever because one request panicked once would be the worse failure.
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Table> {
        self.0
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Table> {
        self.0
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry")
            .field("agents", &self.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(key: &str) -> AgentFacts {
        AgentFacts {
            key: key.to_string(),
            name: "Agent 1".to_string(),
            harness: "Claude Code".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_registered_agent_is_found_and_a_forgotten_one_is_not() {
        let registry = Registry::new();
        registry.register(facts("abc"));
        assert_eq!(
            registry.facts("abc").map(|f| f.name),
            Some("Agent 1".into())
        );
        assert!(registry.facts("nobody").is_none());
        registry.forget("abc");
        assert!(registry.facts("abc").is_none());
        // Forgetting twice is what the retire paths actually do.
        registry.forget("abc");
        assert!(registry.is_empty());
    }

    #[test]
    fn a_token_is_minted_once_per_key_and_dropped_with_the_row() {
        let registry = Registry::new();
        assert!(registry.issued_token("abc").is_none());
        let token = registry.token("abc");
        assert_eq!(token.len(), 64);
        assert_eq!(registry.token("abc"), token);
        assert_ne!(registry.token("def"), token);
        registry.register(facts("abc"));
        assert_eq!(registry.issued_token("abc"), Some(token));
        registry.forget("abc");
        assert!(registry.issued_token("abc").is_none());
    }

    #[test]
    fn a_rename_reaches_the_facts_and_an_unknown_key_is_ignored() {
        let registry = Registry::new();
        registry.register(facts("abc"));
        registry.set_name("abc", "Fix tab truncation");
        registry.set_name("nobody", "ignored");
        assert_eq!(
            registry.facts("abc").map(|f| f.name),
            Some("Fix tab truncation".into())
        );
        assert_eq!(registry.len(), 1);
    }
}
