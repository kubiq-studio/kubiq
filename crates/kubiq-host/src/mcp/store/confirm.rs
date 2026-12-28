//! Confirmed object-store changes: `upload`, `delete` and `copy` wait for the user's *Apply*, as a
//! database write does (`D262`).
//!
//! The tool checks its arguments, files a [`StoreWrite`] here and arms a confirm dialog against the
//! calling conversation ([`crate::armed::Armed`]). The tool returns at once. The coordinator
//! settles each row exactly as it settles the SQL servers' [`crate::mcp::sql::confirm::Writes`]:
//! [`StoreWrites::decide`], [`StoreWrites::dismiss`], [`StoreWrites::take`] once the batch is
//! complete, and [`settle`] on a thread of its own, which runs each applied change and prompts the
//! agent once with every outcome.

use std::collections::HashMap;
use std::sync::Mutex;

use kubiq_proto::ask::{AskOption, AskOutcome, AskQuestion};
use kubiq_proto::ids::AskId;
use kubiq_proto::store::{ObjRef, StoreConnection};
use kubiq_proto::work::AgentId;

use crate::armed::Armed;
use crate::mcp::sql::confirm::{APPLY, Caller, Decision, REJECT, decision};

/// The dialog's tab label, at most `kubiq_proto::ask::HEADER_MAX` characters.
const HEADER: &str = "Store write";
/// The most changes one conversation can have waiting for the user.
pub const MAX_PENDING: usize = 10;

/// What a change does once applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Upload the project file `src` (project-relative) to `at`. It replaces an object there.
    Upload { at: ObjRef, src: String, bytes: u64 },
    /// Delete each object, in order. The first failure stops the rest.
    Delete { at: Vec<ObjRef> },
    /// Copy `from` to `to`. It replaces an object at `to`.
    Copy { from: ObjRef, to: ObjRef },
}

/// One change waiting for the user.
#[derive(Clone, Debug)]
pub struct StoreWrite {
    pub caller: Caller,
    /// Which tool filed it, for the report.
    pub tool: &'static str,
    pub conn: StoreConnection,
    pub change: Change,
    pub decision: Option<Decision>,
}

fn path(at: &ObjRef) -> String {
    format!("{}/{}", at.root, at.key)
}

impl StoreWrite {
    fn summary(&self) -> String {
        match &self.change {
            Change::Upload { at, src, bytes } => format!(
                "upload the project file '{src}' ({bytes} bytes) to '{}' (it replaces an object \
                 there)",
                path(at)
            ),
            Change::Delete { at } if at.len() == 1 => format!("delete '{}'", path(&at[0])),
            Change::Delete { at } => format!("delete {} objects", at.len()),
            Change::Copy { from, to } => format!(
                "copy '{}' to '{}' (it replaces an object there)",
                path(from),
                path(to)
            ),
        }
    }

    fn preview(&self) -> String {
        match &self.change {
            Change::Upload { at, src, .. } => format!("upload {src} -> {}", path(at)),
            Change::Delete { at } => at
                .iter()
                .map(|a| format!("delete {}", path(a)))
                .collect::<Vec<_>>()
                .join("\n"),
            Change::Copy { from, to } => format!("copy {} -> {}", path(from), path(to)),
        }
    }

    /// The confirm dialog: one single-select question, the change in the *Apply* preview.
    pub fn question(&self) -> AskQuestion {
        AskQuestion {
            question: format!(
                "The agent wants to {} on storage connection '{}'{}. Apply it?",
                self.summary(),
                self.conn.name,
                self.caller.place()
            ),
            header: HEADER.to_string(),
            options: vec![
                AskOption {
                    label: APPLY.to_string(),
                    description: "Make this change now.".to_string(),
                    preview: Some(self.preview()),
                },
                AskOption {
                    label: REJECT.to_string(),
                    description: "Change nothing. The agent is told.".to_string(),
                    preview: None,
                },
            ],
            multi_select: false,
            fields: Vec::new(),
        }
    }
}

/// Every change filed and not yet taken. Shared behind an `Arc` by the store tools (which file)
/// and the coordinator (which decides and takes).
#[derive(Default)]
pub struct StoreWrites {
    rows: Mutex<HashMap<AskId, StoreWrite>>,
}

impl StoreWrites {
    /// Arm the confirm dialog for `write` and keep it under its id. Rows that left the armed table
    /// without a decision are forgotten first. A conversation with [`MAX_PENDING`] changes waiting
    /// is refused, and nothing is armed.
    pub fn file(&self, armed: &Armed, write: StoreWrite) -> Result<AskId, String> {
        let mut rows = self.lock();
        rows.retain(|id, row| row.decision.is_some() || armed.holds(*id));
        let agent = write.caller.agent;
        if rows.values().filter(|r| r.caller.agent == agent).count() >= MAX_PENDING {
            return Err(format!(
                "this conversation already has {MAX_PENDING} storage changes waiting for the \
                 user. End your turn so the user can answer them, then ask again"
            ));
        }
        let ask_id = armed.arm(agent, vec![write.question()]);
        rows.insert(ask_id, write);
        Ok(ask_id)
    }

    /// The conversation that filed the change `ask_id`.
    pub fn owner(&self, ask_id: AskId) -> Option<AgentId> {
        self.lock().get(&ask_id).map(|row| row.caller.agent)
    }

    /// Record the user's answer. `false` when no change has this id.
    pub fn decide(&self, ask_id: AskId, outcome: &AskOutcome) -> bool {
        match self.lock().get_mut(&ask_id) {
            Some(row) => {
                row.decision = Some(decision(outcome));
                true
            }
            None => false,
        }
    }

    /// The dialog was closed without an answer.
    pub fn dismiss(&self, ask_id: AskId) {
        if let Some(row) = self.lock().get_mut(&ask_id) {
            row.decision = Some(Decision::Dismissed);
        }
    }

    /// The changes of a settled batch, in the order its rows were raised.
    pub fn take(&self, rows: &[AskId]) -> Vec<StoreWrite> {
        let mut table = self.lock();
        rows.iter().filter_map(|id| table.remove(id)).collect()
    }

    /// Forget every change of a conversation: its dialogs are closed.
    pub fn forget_agent(&self, agent: AgentId) {
        self.lock().retain(|_, row| row.caller.agent != agent);
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<AskId, StoreWrite>> {
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Run every applied change of a batch through `run`, in order, and write the prompt that tells
/// the agent what happened. `run` is called only for an applied change.
pub fn settle(writes: Vec<StoreWrite>, mut run: impl FnMut(&StoreWrite) -> String) -> String {
    let mut out = String::from(match writes.len() {
        1 => "The user decided on the storage change you asked for.\n",
        _ => "The user decided on the storage changes you asked for, in the order you asked.\n",
    });
    for (at, write) in writes.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {} on storage connection '{}': ",
            at + 1,
            write.tool,
            write.conn.name
        ));
        match &write.decision {
            Some(Decision::Apply { notes }) => {
                out.push_str("the user applied it.\n");
                if let Some(notes) = notes {
                    out.push_str(&format!("- Notes: {notes}\n"));
                }
                out.push_str(&run(write));
                out.push('\n');
            }
            Some(Decision::Reject { said }) => {
                out.push_str("the user rejected it. Nothing was changed.\n");
                if let Some(said) = said {
                    out.push_str(&format!("- The user said: {said}\n"));
                }
            }
            Some(Decision::Dismissed) | None => {
                out.push_str(
                    "the user closed the dialog without an answer. Nothing was changed.\n",
                );
            }
        }
    }
    out
}
