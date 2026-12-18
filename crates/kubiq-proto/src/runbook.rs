//! The runbook family's records: what a window asks of a `*.runbook.md` the host runs, and what the
//! host tells every window about it.
//!
//! The model — a step's derived state, a cell's command and hash, a pending request, an attempt,
//! a provider's actions — is defined once, in `kubiq-runbook`, and re-exported here (the database
//! family's precedent). What is below is the contract's own: the requests and the events.
//!
//! **A runbook is addressed by its project and its project-relative path.** The document is the
//! project's file, which the editor tab reads and saves as any other; the host owns its evidence,
//! its runs and its gate. The window never starts a process and never reads a log itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::SshProfileId;
use crate::messages::Secret;

pub use kubiq_runbook::graph::{CheckState, CheckView, Command, StepState, StepView};
pub use kubiq_runbook::lint::{Lint, Lints, Severity};
pub use kubiq_runbook::view::{
    ActionOutcome, ActionSpec, Approval, AttemptView, DocStatus, FieldSpec, OutputQuery,
    OutputSlice, Pending, PendingKind, RunOptions, RunReport, Snapshot, Tail,
};

/// What a window asks of one runbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RunbookRequest {
    /// Start following it: the host recovers interrupted attempts, projects the evidence into the
    /// file, and answers [`RunbookEvent::State`] to every window.
    Open,
    /// Run approved cells. Answered with [`RunbookEvent::Ran`] to the asker; the attempts then
    /// report to everyone.
    Run {
        approvals: Vec<Approval>,
        options: RunOptions,
    },
    /// Stop a running cell: its process group is ended.
    Stop { cell: String },
    /// Delete a cell's recorded runs: one attempt, or every run of the cell (`None`). The host
    /// removes them from the evidence with their logs and rewrites the `output` blocks. Refused
    /// while the cell runs.
    DeleteRuns { cell: String, attempt: Option<u64> },
    /// Rename a cell: the host rewrites the saved file (the `{#id}` and every `needs=`,
    /// `check-of=` and `output` block naming it) and moves the cell's evidence and logs to the new
    /// id, so it keeps its runs. Refused while the cell runs, or when `to` is invalid or taken.
    RenameCell { from: String, to: String },
    /// Do not run this step; its dependents proceed. Recorded with the reason.
    Skip { cell: String, reason: String },
    /// Count this failed step as done. Recorded with the reason.
    Override { cell: String, reason: String },
    /// A human's verdict on a manual check.
    Verdict {
        cell: String,
        pass: bool,
        note: String,
    },
    /// Set an agent's request aside without running it.
    Dismiss { request: u64 },
    /// A human accepted this readonly cell's mark for its current text, so `gate: readonly-auto`
    /// may run it when an agent asks.
    /// `hash` is the command hash the person was shown; a different current one refuses it.
    AcceptReadonly {
        cell: String,
        reason: String,
        hash: String,
    },
    /// Bind an agent to this runbook (or unbind, `None`): the bound agent is queued the
    /// runbook's events — a run finished, a verdict, a skip, a request answered, an edit. Any
    /// agent may still reach the runbook through `kubiq-runbook`.
    Bind { agent: Option<crate::work::AgentId> },
    /// Send the bound agent its news as it happens (`on`, the default), or queue it until
    /// [`RunbookRequest::NotifyAgent`]. The host keeps the choice per document, beside its
    /// evidence. The snapshot says `auto_notify` and `pending_notify`.
    AutoNotify { on: bool },
    /// Send the queued news to the bound agent now, in one message.
    NotifyAgent,
    /// Read part of one attempt's retained log. Answered with [`RunbookEvent::Output`].
    ReadOutput {
        cell: String,
        attempt: u64,
        query: OutputQuery,
    },
    /// Run a provider's action. Answered with [`RunbookEvent::ActionDone`].
    Action {
        action: String,
        fields: BTreeMap<String, String>,
    },
    /// Read this machine's settings of the runbook: which SSH profile each connection is bound
    /// to, and which secrets have a value. Answered with [`RunbookEvent::Settings`].
    ReadSettings,
    /// Bind a connection named in the front matter to an SSH profile, or unbind it (`None`). The
    /// binding is this machine's, kept beside the evidence and never in the document. The host then
    /// sends [`RunbookEvent::Settings`] to every window and re-reads the document, so its lints
    /// follow.
    SetConnection {
        name: String,
        profile: Option<SshProfileId>,
    },
    /// File a secret's value in the platform keychain, or forget it (`None`). The value never
    /// comes back over the bus. The host then sends [`RunbookEvent::Settings`] to every window and
    /// re-reads the document.
    SetSecret { name: String, value: Option<Secret> },
}

/// What the host says about one runbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
// `State` carries a whole snapshot by design. Boxing it would touch every bus consumer.
#[allow(clippy::large_enum_variant)]
pub enum RunbookEvent {
    /// Its whole state, and the agent bound to it. To every window: a window not showing it
    /// ignores it.
    State {
        snapshot: Snapshot,
        bound: Option<crate::work::AgentId>,
    },
    /// A frame of a running cell's live tail. To every window.
    Tail(Tail),
    /// An attempt ended. To every window.
    Finished {
        cell: String,
        attempt: u64,
        label: String,
    },
    /// What a [`RunbookRequest::Run`] started and refused. To the asker.
    Ran(RunReport),
    /// A slice of a log, or why there is none. To the asker.
    Output {
        cell: String,
        attempt: u64,
        slice: Option<OutputSlice>,
        error: Option<String>,
        /// The query this answers, so a window routes an excerpt and a full log apart. `None`
        /// from a host older than the field.
        #[serde(default)]
        query: Option<OutputQuery>,
    },
    /// What an action did. To the asker.
    ActionDone {
        action: String,
        outcome: Option<ActionOutcome>,
        error: Option<String>,
    },
    /// A request was refused: the sentence to show. To the asker.
    Refused { reason: String },
    /// This machine's settings of the runbook. To the asker of [`RunbookRequest::ReadSettings`],
    /// and to every window after a change.
    Settings(RunbookSettings),
}

/// A runbook's settings on this machine. Names only: a secret's value never leaves the host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunbookSettings {
    /// The SSH profile each bound connection uses, by connection name.
    pub connections: BTreeMap<String, SshProfileId>,
    /// The secrets that have a value filed, by name.
    pub secrets: Vec<String>,
    /// Why the settings could not be read or written, if they could not.
    pub error: Option<String>,
}
