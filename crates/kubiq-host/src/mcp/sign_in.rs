//! One MCP sign-in, on a thread of its own (`D248`).
//!
//! The flow follows the connector flows (`crate::connectors::flow`): the coordinator holds only the
//! sender of a `flume::bounded(1)` channel, the thread holds the receiver, and a dropped sender is
//! the cancel. A sign-in discovers the server's authorization server, registers a client, sends
//! the authorization URL to the asking window (which opens the browser), and waits for the
//! loopback redirect or for the same URL pasted by the user. The grant goes into [`Grants`], and
//! every window hears `McpAuthState` `SignedIn`. A failure is told to the asker as
//! `McpSignInFailed` for the flow, and only while the flow is wanted. A cancelled flow says
//! nothing and stores nothing. Only the window that started a flow can paste into it or cancel it.
//!
//! **A pasted redirect goes to the loopback listener.** `Pending::wait` holds the listener and the
//! `state` check, so a pasted URL is sent to the listener's own redirect URI as a request from
//! this process. One path checks both. A paste is read first: one that is not a redirect of this
//! flow, its `state` included, ends the flow with a failure instead of a request nobody answers.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use agent_manager::config::McpServer;
use agent_manager::mcp::oauth::{self, LoginOptions};
use agent_manager::registry::Registry as _;
use kubiq_proto::bus::{ClientId, Mailbox};
use kubiq_proto::ids::{McpSignInId, ProjectId};
use kubiq_proto::mcp::{McpAuthStatus, McpSignInStage};
use kubiq_proto::messages::{Message, Secret};

use crate::catalog::Catalog;
use crate::connectors::flow::decode;
use crate::reply::Reply;

use super::auth::{Grants, remote_url};

/// How long a sign-in waits for the browser. Longer than a person takes, shorter than forever.
const PATIENCE: Duration = Duration::from_secs(600);

/// What the coordinator can tell a waiting sign-in.
#[derive(Debug)]
pub enum Answer {
    /// The URL the browser was redirected to, pasted by the user.
    Paste(Secret),
}

/// The sign-in flows, as the coordinator holds them.
pub struct SignIns {
    grants: Arc<Grants>,
    /// The config root, where the catalog layers are.
    root: PathBuf,
    flows: HashMap<McpSignInId, Flow>,
}

/// One running flow: who asked, and the one way to talk to it. Dropping the sender cancels it.
struct Flow {
    client: ClientId,
    answers: flume::Sender<Answer>,
}

impl SignIns {
    pub fn new(grants: Arc<Grants>, root: impl Into<PathBuf>) -> Self {
        Self {
            grants,
            root: root.into(),
            flows: HashMap::new(),
        }
    }

    /// Start the sign-in `flow` to the catalog server `server`, looked up in `scope`'s layers.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        client: ClientId,
        flow: McpSignInId,
        server: String,
        scope: Option<ProjectId>,
        asker: Mailbox,
        everyone: Mailbox,
    ) -> Vec<Reply> {
        // Reaped where they are minted, so a finished flow's row never outlives the next start.
        self.flows.retain(|_, held| !held.answers.is_disconnected());
        let (answers, queue) = flume::bounded::<Answer>(1);
        self.flows.insert(flow, Flow { client, answers });
        let job = Job {
            flow,
            server,
            scope,
            catalog: Catalog::new(self.root.clone()),
            grants: self.grants.clone(),
            answers: queue,
            asker,
            everyone,
        };
        let name = format!("kubiq-mcp-sign-in-{flow}");
        if let Err(error) = std::thread::Builder::new()
            .name(name)
            .spawn(move || run(job))
        {
            tracing::error!("an MCP sign-in did not start: {error}");
        }
        vec![Reply::Asker(Message::McpSignInPending {
            flow,
            stage: McpSignInStage::Opening,
        })]
    }

    /// Hand a waiting flow the redirect URL the user pasted. A flow that `client` did not start
    /// ignores it.
    pub fn paste(&mut self, client: ClientId, flow: McpSignInId, redirect_url: Secret) {
        match self.flows.get(&flow).filter(|held| held.client == client) {
            Some(held) => {
                if held.answers.try_send(Answer::Paste(redirect_url)).is_err() {
                    tracing::debug!("MCP sign-in {flow} is not waiting for a redirect");
                }
            }
            None => tracing::debug!("an MCP sign-in paste named no live flow: {flow}"),
        }
    }

    /// Abandon a flow. Dropping the sender is the whole operation. A flow that `client` did not
    /// start is kept.
    pub fn cancel(&mut self, client: ClientId, flow: McpSignInId) {
        if self
            .flows
            .get(&flow)
            .is_some_and(|held| held.client == client)
        {
            self.flows.remove(&flow);
        }
    }

    /// A window went. Every flow it asked for goes with it.
    pub fn client_gone(&mut self, client: ClientId) {
        self.flows.retain(|_, held| held.client != client);
    }

    /// Delete the grant of the catalog server `server`, on a thread of its own. Every window hears
    /// `Missing`. A server that cannot be found is told to the asker as `Failed`.
    pub fn sign_out(
        &self,
        server: String,
        scope: Option<ProjectId>,
        asker: Mailbox,
        everyone: Mailbox,
    ) {
        let catalog = Catalog::new(self.root.clone());
        let grants = self.grants.clone();
        let run = move || {
            let outcome = lookup(&catalog, scope, &server).and_then(|found| {
                let url = remote_url(&found).unwrap_or_default().to_string();
                grants.forget(&url)
            });
            match outcome {
                Ok(()) => everyone.send(Message::McpAuthState {
                    server,
                    scope,
                    state: McpAuthStatus::Missing,
                }),
                Err(reason) => asker.send(Message::McpAuthState {
                    server,
                    scope,
                    state: McpAuthStatus::Failed(reason),
                }),
            };
        };
        if let Err(error) = std::thread::Builder::new()
            .name("kubiq-mcp-sign-out".to_string())
            .spawn(run)
        {
            tracing::error!("an MCP sign-out did not start: {error}");
        }
    }
}

/// One flow, addressed and equipped. Everything it needs, so the thread borrows nothing.
struct Job {
    flow: McpSignInId,
    server: String,
    scope: Option<ProjectId>,
    catalog: Catalog,
    grants: Arc<Grants>,
    answers: flume::Receiver<Answer>,
    asker: Mailbox,
    everyone: Mailbox,
}

impl Job {
    /// Whether anybody still waits for this flow. Asked before a grant is kept.
    fn wanted(&self) -> bool {
        !self.answers.is_disconnected()
    }

    fn stage(&self, stage: McpSignInStage) {
        self.asker.send(Message::McpSignInPending {
            flow: self.flow,
            stage,
        });
    }
}

fn run(job: Job) {
    match sign_in(&job) {
        Ok(()) => {}
        // Nobody waits to be told that a flow they abandoned has stopped. A flow cancelled while
        // it failed is abandoned too.
        Err(None) => tracing::debug!("MCP sign-in {} was abandoned", job.flow),
        Err(Some(_)) if !job.wanted() => {
            tracing::debug!("MCP sign-in {} was abandoned", job.flow);
        }
        Err(Some(reason)) => {
            job.asker.send(Message::McpSignInFailed {
                flow: job.flow,
                reason,
            });
        }
    }
}

/// The flow. `Err(None)` is a cancel, `Err(Some)` a failure the asker is told.
fn sign_in(job: &Job) -> Result<(), Option<String>> {
    let server = lookup(&job.catalog, job.scope, &job.server)?;
    let url = remote_url(&server)
        .ok_or_else(|| format!("MCP server {} is not a remote server", job.server))?
        .to_string();
    // Asked before anything opens: a grant holds a refresh token, and a machine with no usable
    // secret store never sends a browser anywhere.
    job.grants
        .store()
        .usable()
        .map_err(|reason| format!("no secure credential store: {reason}"))?;

    job.stage(McpSignInStage::Discovering);
    let discovery = oauth::discover(&url, None).map_err(|error| format!("{error:#}"))?;
    if !job.wanted() {
        return Err(None);
    }
    job.stage(McpSignInStage::Registering);
    // The client of an earlier grant is used again, so a new sign-in does not register a new
    // client each time.
    let options = LoginOptions {
        previous: job.grants.find(&url).ok().flatten(),
        ..LoginOptions::default()
    };
    let pending =
        oauth::begin(&server, &discovery, &options).map_err(|error| format!("{error:#}"))?;
    let redirect = pending.redirect_uri().to_string();
    let state = query_value(pending.authorize_url(), "state").unwrap_or_default();
    // The host never opens a browser. The URL travels, and the interface opens it.
    job.asker.send(Message::McpSignInAwaiting {
        flow: job.flow,
        url: pending.authorize_url().to_string(),
    });

    let cancelled = Cell::new(false);
    let refused = Cell::new(None);
    let waited = pending.wait(PATIENCE, &|| match job.answers.try_recv() {
        Ok(Answer::Paste(pasted)) => match pasted_query(pasted.expose(), &state) {
            Ok(query) => {
                job.stage(McpSignInStage::Exchanging);
                deliver(&redirect, query);
                false
            }
            Err(reason) => {
                refused.set(Some(reason));
                true
            }
        },
        Err(flume::TryRecvError::Disconnected) => {
            cancelled.set(true);
            true
        }
        Err(flume::TryRecvError::Empty) => false,
    });
    if cancelled.get() {
        return Err(None);
    }
    if let Some(reason) = refused.take() {
        return Err(Some(reason));
    }
    let grant = waited.map_err(|error| format!("{error:#}"))?;
    // The one check that matters: a grant that arrived after the user cancelled is discarded.
    if !job.wanted() {
        return Err(None);
    }
    oauth::GrantStore::save(job.grants.as_ref(), &grant).map_err(|error| format!("{error:#}"))?;
    job.everyone.send(Message::McpAuthState {
        server: job.server.clone(),
        scope: job.scope,
        state: McpAuthStatus::SignedIn,
    });
    Ok(())
}

/// The catalog server `id`, as a run in `scope` resolves it: the project's layer over the
/// application's.
fn lookup(catalog: &Catalog, scope: Option<ProjectId>, id: &str) -> Result<McpServer, String> {
    match catalog.registry_for(scope).mcp(id) {
        Ok(Some(entry)) => Ok(entry.def),
        Ok(None) => Err(format!("no MCP server called {id} in the catalog")),
        Err(error) => Err(format!("{error:#}")),
    }
}

/// The value of the query parameter `name` of `url`, decoded.
fn query_value(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next().unwrap_or_default();
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .map(|(_, value)| decode(value))
}

/// The query of a pasted redirect, when it is a redirect of the flow whose `state` is `state`: a
/// URL with a query, the same `state`, and a `code` or an `error`. Otherwise the reason it is not.
fn pasted_query(pasted: &str, state: &str) -> Result<String, String> {
    const NOT_A_REDIRECT: &str = "the pasted text is not the address the browser was sent to";
    let pasted = pasted.trim();
    let (_, query) = pasted.split_once('?').ok_or(NOT_A_REDIRECT)?;
    let query = query.split('#').next().unwrap_or_default();
    let with = |name: &str| query_value(&format!("?{query}"), name);
    if with("code").is_none() && with("error").is_none() {
        return Err(NOT_A_REDIRECT.to_string());
    }
    if state.is_empty() || with("state").as_deref() != Some(state) {
        return Err("the pasted address belongs to another sign-in".to_string());
    }
    Ok(query.to_string())
}

/// Send `query`, the query of a pasted redirect, to the loopback listener at `redirect`, on a
/// thread of its own: the listener answers only after the code exchange, and the wait that
/// exchanges it runs on the caller's thread.
fn deliver(redirect: &str, query: String) {
    let target = format!("{redirect}?{query}");
    let sent = std::thread::Builder::new()
        .name("kubiq-mcp-paste".to_string())
        .spawn(move || {
            let agent = ureq::AgentBuilder::new()
                .tls_config(crate::connectors::tls::client_config())
                .redirects(0)
                .timeout(Duration::from_secs(60))
                .build();
            if let Err(error) = agent.get(&target).call() {
                tracing::debug!("the pasted MCP redirect was refused: {error}");
            }
        });
    if let Err(error) = sent {
        tracing::warn!("the pasted MCP redirect was not delivered: {error}");
    }
}
