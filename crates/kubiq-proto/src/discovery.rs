//! The project discovery family's records: what a window asks of a project's discovery, and what
//! the host says about it.
//!
//! **A discovery is addressed by its project.** One project has at most one discovery at a time.
//! The draft is the host's: an agent fills it through the `kubiq-discovery` MCP server, a person
//! accepts, rejects, edits and tries its items here, and only a person's
//! [`DiscoveryRequest::Save`] writes the project's configuration. Save is the approval (`D230`).
//!
//! An item's payload is JSON. Its section owns its schema: for the test suites section it is a
//! `kubiq_test::TestSuite`.

use serde::{Deserialize, Serialize};

use crate::ids::SessionId;
use crate::work::AgentId;

/// The agent a discovery starts, as the window picked it. The host starts it as a
/// [`crate::messages::Message::StartConversation`] with these fields, adds the `kubiq-discovery`
/// MCP server to its run and sends it the discovery prompt as its first turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentPick {
    /// Minted by the window, as `StartConversation` mints one.
    pub agent_id: AgentId,
    pub session_id: SessionId,
    /// The library's harness id. It must be a harness with a structured conversation.
    pub agent_type: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub definition: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
}

/// What a window asks of a project's discovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DiscoveryRequest {
    /// Start a discovery: make the draft (prefilled from the saved configuration and each
    /// section's detection), start the agent and send it the prompt. `sections` names section ids
    /// (empty is every section). `prompt` is the person's text, appended to Kubiq's own. A project
    /// whose discovery agent still runs is refused, with its draft.
    Start {
        agent: AgentPick,
        #[serde(default)]
        sections: Vec<String>,
        #[serde(default)]
        prompt: String,
    },
    /// The draft, or [`DiscoveryEvent::Draft`] with `None` when the project has none.
    GetDraft,
    /// Accept (`true`) or reject (`false`) one item.
    Decide {
        section: String,
        item: String,
        accepted: bool,
    },
    /// Replace one item's name and payload with the person's. The section validates the payload.
    Edit {
        section: String,
        item: String,
        name: String,
        payload: serde_json::Value,
    },
    /// Try one item: for a test suite, run its test discovery. A person's act only. Answered with
    /// [`DiscoveryEvent::Tried`], and the draft records the result.
    Try { section: String, item: String },
    /// Write every accepted item of every section. Answered with [`DiscoveryEvent::Saved`].
    Save,
    /// Drop the draft. The agent is not stopped: its chat tab is the window's.
    Discard,
}

/// Whether a person keeps an item. Every item starts accepted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    #[default]
    Accepted,
    Rejected,
}

/// What a Try of an item found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trial {
    /// Not tried since its last change.
    #[default]
    Proposed,
    /// A Try runs now.
    Trying,
    /// The Try worked: what it found, for a person ("12 tests").
    Tried { result: String },
    /// The Try failed: why.
    Failed { error: String },
}

/// An item against the saved configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    New,
    Changed,
    Unchanged,
}

/// Where an item came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    /// The saved configuration.
    Saved,
    /// A section's detection, before any agent ran.
    Detected,
    /// The agent, through `discovery_propose`.
    Agent,
    /// A person's edit.
    Person,
}

/// One item of a section's draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DraftItem {
    /// Unique in its section.
    pub name: String,
    /// The item, in its section's schema.
    pub payload: serde_json::Value,
    pub origin: Origin,
    /// Why it was proposed: a detection's reason or the agent's words. Empty when none was given.
    #[serde(default)]
    pub reason: String,
    pub decision: Decision,
    pub trial: Trial,
    pub change: Change,
    /// The saved item of the same name, for the diff of a changed item.
    #[serde(default)]
    pub saved: Option<serde_json::Value>,
}

/// A note's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteKind {
    /// What the agent found: "two Gradle builds, one is a sample".
    Finding,
    /// What the agent asks the person. The view focuses the chat to answer it.
    Question,
}

/// An agent's note on a section.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
}

/// One section of the draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SectionDraft {
    /// The section's id: `tests`.
    pub id: String,
    /// What a person reads: "Test suites".
    pub label: String,
    /// Whether an item of this section has a Try.
    pub can_try: bool,
    pub items: Vec<DraftItem>,
    pub notes: Vec<Note>,
}

/// Where the agent is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Progress {
    /// The agent reads the project. The state from the start until its first proposal.
    #[default]
    Exploring,
    /// The agent has proposed an item.
    Proposing,
    /// The agent asked a question and waits for the person.
    Waiting,
    /// The agent called `discovery_done`.
    Done,
}

/// A project's discovery draft, as the host holds it on this machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The agent the discovery started. `None` for a draft no agent fills.
    pub agent: Option<AgentPick>,
    /// The person's text, appended to Kubiq's prompt.
    #[serde(default)]
    pub prompt: String,
    pub sections: Vec<SectionDraft>,
    pub progress: Progress,
    /// The agent's one-line summary, from `discovery_done`.
    #[serde(default)]
    pub summary: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub started_ms: u64,
}

/// What the host says about a project's discovery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DiscoveryEvent {
    /// The draft after a change, to every window. To the asker for
    /// [`DiscoveryRequest::GetDraft`]. `None` when the project has no draft.
    Draft(Option<Box<Draft>>),
    /// What a Try found. To the asker. The draft that follows records it too.
    Tried {
        section: String,
        item: String,
        result: Result<String, String>,
    },
    /// What a Save wrote. To the asker. `error` names the first section that failed. The draft
    /// stays after a Save, compared again with what is now saved, until a Discard drops it.
    Saved {
        /// How many items each section wrote, by section id.
        written: Vec<(String, usize)>,
        error: Option<String>,
    },
    /// A request was refused: the sentence to show. To the asker.
    Refused { reason: String },
}
