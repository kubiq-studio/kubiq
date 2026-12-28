//! The harness conversations kept on disk, as they cross the bus.
//!
//! The mirror of `agent_manager::history` — the library reads each harness's own session store
//! and the host joins that answer with Kubiq's own track of the conversations it ran. The UI
//! crate does not depend on `agent-manager`, so the wire carries its own vocabulary.
//!
//! "Session" here is the library's sense: a resumable harness conversation, named by the
//! harness's own id. It is not a Kubiq session.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::work::AgentId;

/// One harness conversation that can be resumed, newest facts first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// The library's harness id, e.g. `claude-code`.
    pub agent_type: String,
    /// The harness's own session id — the token a resume hands back.
    pub harness_session_id: String,
    /// The account whose config home holds the session. `None` is the user's own home.
    #[serde(default)]
    pub account: Option<String>,
    /// Where the conversation ran, relative to the project root. `None` is the root.
    #[serde(default)]
    pub rel_path: Option<String>,
    /// What the row says: Kubiq's title when it tracked the conversation, else the harness's own
    /// title or first prompt.
    #[serde(default)]
    pub title: Option<String>,
    /// The model of the last turn, as the harness names it.
    #[serde(default)]
    pub model: Option<String>,
    /// When the conversation last changed.
    pub updated_at: DateTime<Utc>,
    /// Tokens in the context at the last turn, when the harness states them.
    #[serde(default)]
    pub context_tokens: Option<u64>,
    /// The model's context window, when known.
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Kubiq's own facts, when Kubiq ran this conversation. `None` is a conversation started
    /// outside Kubiq.
    #[serde(default)]
    pub kubiq: Option<HistoryTrack>,
}

/// What Kubiq remembers about a harness conversation it ran, which the harness's store does not
/// hold.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HistoryTrack {
    /// The last Kubiq agent that ran this harness session.
    #[serde(default)]
    pub agent_id: Option<AgentId>,
    /// The saved definition the conversation started from.
    #[serde(default)]
    pub definition: Option<String>,
    /// The naming pass's five-word summary.
    #[serde(default)]
    pub summary: Option<String>,
    /// The thinking level and permission mode the pickers settled on.
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    /// The MCP servers, skills and sandbox policies the conversation ran with, as
    /// [`crate::messages::Message::StartConversation`] names them. A resume launches with them
    /// again.
    #[serde(default)]
    pub mcps: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub policies: Vec<String>,
    /// The lists above are all of it: the definition adds nothing to them.
    #[serde(default)]
    pub exact: bool,
    /// The system prompt the run was composed with, so a resume places it again.
    #[serde(default)]
    pub system_prompt: Option<crate::messages::SystemPromptPick>,
}
