//! Confirmed writes: every change an agent asks of a database waits for the user's *Apply* (`D262`).
//!
//! A write tool (`execute`, `apply_changes`, `edit_rows`, `cancel_backend`, `terminate_backend`,
//! `run_maintenance`, `import_table`, `backup_database`, `restore_database`, a writing
//! `run_editor`, and an `explain` with `analyze` on either server) runs nothing. It
//! checks its arguments, renders the SQL it would run, files a [`PendingWrite`] here and arms a
//! confirm dialog against the calling conversation ([`crate::armed::Armed`], `D210`). The tool
//! returns at once. The dialog is raised when the turn ends, with the connection, the database and
//! the whole SQL in the *Apply* option's preview.
//!
//! The coordinator settles each row: [`Writes::decide`] on an answer, [`Writes::dismiss`] on a
//! closed dialog, both **before** [`crate::armed::Armed`] sees the same answer. When the batch is
//! complete (`G362`) it takes the batch's writes with [`Writes::take`] and hands them to
//! [`settle`] on a thread of its own. That thread runs each write the user applied, in the order
//! the dialogs were raised, and prompts the agent once with every outcome. A write that was
//! rejected, dismissed or never answered runs nothing.
//!
//! A row that leaves the armed table with no decision (a failed turn drops what it armed, a typed
//! prompt closes what is on screen) leaves its write here. [`Writes::file`] forgets such writes,
//! and the coordinator forgets a conversation's writes when it closes that conversation's dialogs.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use kubiq_db::admin::AdminBatch;
use kubiq_proto::ask::{AskOption, AskOutcome, AskQuestion};
use kubiq_proto::db::{DbEditFailure, DbFailureKind, RowEdit, TableRef};
use kubiq_proto::ids::{AskId, ProjectId};
use kubiq_proto::work::AgentId;

use crate::armed::Armed;
use crate::db::agent::AgentConn;

/// The confirm dialog's two options. The coordinator reads the answer by these labels.
pub const APPLY: &str = "Apply";
pub const REJECT: &str = "Reject";
/// The dialog's tab label, at most `kubiq_proto::ask::HEADER_MAX` characters.
const HEADER: &str = "DB write";
/// The most writes one conversation can have waiting for the user.
pub const MAX_PENDING: usize = 10;

/// The agent that asked for a write, owned so the write can run after the call returned.
#[derive(Clone, Debug)]
pub struct Caller {
    pub agent: AgentId,
    pub key: String,
    pub title: String,
    pub project: ProjectId,
    pub path: PathBuf,
    /// The name of the project, when it is not the agent's own.
    pub visits: Option<String>,
}

impl Caller {
    /// The words that a dialog adds for a project that is not the agent's own.
    pub fn place(&self) -> String {
        let named = self.visits.as_ref();
        named.map(|it| format!(" of project '{it}', which is not its own")).unwrap_or_default()
    }
}

/// What a write runs once applied.
#[derive(Clone, Debug)]
pub enum Write {
    /// `execute`, or a writing `run_editor`: statements run one after another, each committed on
    /// its own, stopping at the first failure.
    Statements {
        statements: Vec<String>,
        max_rows: usize,
        max_field_size: usize,
        timeout: Duration,
        /// `execute`'s query panel, by name: opened when the write runs.
        panel: Option<String>,
        /// A `run_editor`'s own editor session, where the results are shown.
        editor: Option<kubiq_proto::ids::DbSessionId>,
    },
    /// `apply_changes`: advanced-mode changes, rendered again by the host and run as one unit.
    Changes {
        changes: AdminBatch,
        timeout: Duration,
    },
    /// `edit_rows`: row edits of one table, in one transaction.
    Rows {
        table: TableRef,
        edits: Vec<RowEdit>,
        timeout: Duration,
    },
    /// `edit_documents`: inserts, replaces and deletes by id on one collection of a document
    /// connection, in order. The first failure stops the rest. Edits before it stay applied.
    Docs {
        coll: kubiq_proto::db::CollRef,
        edits: Vec<kubiq_proto::db::DocEdit>,
        timeout: Duration,
    },
    /// `cancel_backend` or `terminate_backend`: a signal to one server session.
    Signal {
        pid: i32,
        terminate: bool,
        /// The target's start, read when the write was filed: the signal runs only while the pid
        /// still names that session.
        backend_start: Option<String>,
        /// The target as the dialog names it: user, application, database, state and query.
        about: String,
        timeout: Duration,
    },
    /// `explain` with `analyze`, on either server: it executes, in a transaction that is rolled
    /// back. The report holds the plan's id and digest.
    Explain {
        sql: String,
        buffers: bool,
        /// The class `pg::plan::classify` gave: `read-only`, `write`, `may write` or `unknown`.
        class: &'static str,
        /// The class is `read-only`: it runs under `BEGIN READ ONLY`.
        read_only: bool,
        timeout: Duration,
    },
    /// `run_maintenance`: one `VACUUM`, `ANALYZE`, `REINDEX` or `CLUSTER`, in autocommit on the
    /// agents' admin session, rendered again by the host for the server's version.
    Maintenance {
        target: kubiq_proto::db::MaintenanceTarget,
        action: kubiq_proto::db::MaintenanceAction,
        timeout: Duration,
    },
    /// `import_table`: one `COPY … FROM STDIN` of a file inside the project, on the agents'
    /// admin session. Every row goes in, or none, unless `on_error_ignore` skips a row.
    Import {
        spec: kubiq_proto::db::CopySpec,
        /// The file, resolved inside the project.
        path: PathBuf,
        /// The file as the agent named it, relative to the project.
        file: String,
        /// The file as the confirm saw it: SHA-256 of its name and bytes. The run hashes the bytes
        /// as it sends them, and fails the `COPY` if the file changed since.
        digest: Vec<u8>,
        timeout: Duration,
    },
    /// `backup_database` or `restore_database`: `pg_dump` or `pg_restore` on a file inside the
    /// project. The preview is the command line, password masked.
    Utility {
        task: crate::db::utility::Task,
        /// The file as the agent named it, relative to the project.
        file: String,
        /// A restore's archive as the confirm saw it: SHA-256 of its bytes. The run refuses a
        /// file that changed since.
        digest: Option<Vec<u8>>,
        timeout: Duration,
    },
    /// An edition's tool (`D268`) that writes one text file inside the project, new or in place
    /// of the file there. The preview is the text. Nothing reaches a server.
    File {
        /// The file as the tool named it, relative to the project.
        file: String,
        text: String,
    },
}

/// What the user said about one write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Run it. `notes` is what the user wrote beside the answer.
    Apply { notes: Option<String> },
    /// Do not run it. `said` is what the user wrote, if anything.
    Reject { said: Option<String> },
    /// The dialog was closed without an answer.
    Dismissed,
}

/// One write waiting for the user.
#[derive(Clone, Debug)]
pub struct PendingWrite {
    pub caller: Caller,
    /// Which tool filed it, for the report.
    pub tool: &'static str,
    pub conn: AgentConn,
    /// `None` is the connection's configured database.
    pub database: Option<String>,
    /// The statements as the user is shown them: secrets masked.
    pub preview: Vec<String>,
    pub write: Write,
    pub decision: Option<Decision>,
}

impl PendingWrite {
    /// The database as the dialog and the report name it: the one that the run selects.
    pub fn database_label(&self) -> String {
        let configured = self.conn.database.as_deref();
        let database = match &self.write {
            // Refused before the dialog when it is an error.
            Write::Changes { changes, .. } => changes
                .runs_in(self.database.as_deref(), configured)
                .unwrap_or_default(),
            _ => self.database.as_deref().or(configured).map(str::to_string),
        };
        let name = database.unwrap_or_else(|| "(the connection's default)".to_string());
        // The run goes there when it cannot use `postgres` (`crate::db::jobs`).
        if let Write::Changes { changes, .. } = &self.write
            && let AdminBatch::Pg(pg) = changes
            && !changes.databases().is_empty()
            && let Some(other) = kubiq_db::pg::objects::fallback_database(pg, &name)
        {
            return format!("{name}, or {other} when {name} takes no connection");
        }
        name
    }

    /// What the write does, in a few words.
    pub(super) fn summary(&self) -> String {
        let n = self.preview.len();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        match &self.write {
            Write::Statements { .. } => format!("run {}", plural(n, "statement", "statements")),
            Write::Changes { changes, .. } => {
                let mut text = format!(
                    "apply {} ({})",
                    plural(
                        changes.len(),
                        "schema or role change",
                        "schema or role changes"
                    ),
                    plural(n, "statement", "statements")
                );
                // A change can act on another database than the one that the batch runs in.
                let named = changes.databases();
                if !named.is_empty() {
                    let word = if named.len() == 1 {
                        "database"
                    } else {
                        "databases"
                    };
                    text.push_str(&format!(" on the {word} {}", named.join(", ")));
                }
                text
            }
            Write::Rows { table, edits, .. } => format!(
                "edit rows of {}{} ({})",
                table
                    .schema
                    .as_deref()
                    .map(|s| format!("{s}."))
                    .unwrap_or_default(),
                table.name,
                plural(edits.len(), "row edit", "row edits")
            ),
            Write::Docs { coll, edits, .. } => format!(
                "edit documents of {}.{} ({})",
                coll.database,
                coll.collection,
                plural(edits.len(), "edit", "edits")
            ),
            Write::Signal {
                pid,
                terminate: true,
                about,
                ..
            } => format!("end the session of pid {pid} ({about})"),
            Write::Signal { pid, about, .. } => format!("cancel the query of pid {pid} ({about})"),
            Write::Explain { class, .. } => format!(
                "explain analyze one statement classed \"{class}\" (it executes, then is rolled \
                 back; sequence values and work outside the database stay)"
            ),
            Write::Maintenance { target, action, .. } => format!(
                "run {} on {}{}",
                action.verb().to_lowercase(),
                target.label(),
                if action.locks_out() {
                    " (it locks the table for its whole run)"
                } else {
                    ""
                }
            ),
            Write::Import { spec, file, .. } => format!(
                "import the file '{file}' into table {} ({})",
                spec.source.label(),
                if spec.options.on_error_ignore {
                    "a row that does not convert is skipped, the others go in"
                } else {
                    "every row goes in, or none"
                }
            ),
            Write::Utility {
                task: crate::db::utility::Task::Backup(_),
                file,
                ..
            } => format!("back up the database to the new file '{file}'"),
            Write::Utility {
                task: crate::db::utility::Task::Restore(o),
                file,
                ..
            } if o.create => format!(
                "restore the archive '{file}' with Create database: the database is {}made again \
                 from the archive",
                if o.clean { "dropped and " } else { "" }
            ),
            Write::Utility { file, .. } => format!(
                "restore the archive '{file}' into the database (what the archive holds replaces \
                 or adds to what is there)"
            ),
            Write::File { file, .. } => format!(
                "write the file '{file}' in the project (it replaces the file there, if any)"
            ),
        }
    }

    /// The confirm dialog: one single-select question, the SQL in the *Apply* preview. A backup or
    /// a restore shows its command line, and a file write the file's text.
    pub fn question(&self) -> AskQuestion {
        let command = matches!(self.write, Write::Utility { .. } | Write::File { .. });
        let sql = self
            .preview
            .iter()
            .map(|s| if command { s.clone() } else { format!("{s};") })
            .collect::<Vec<_>>()
            .join("\n");
        AskQuestion {
            question: format!(
                "The agent wants to {} on connection '{}', database '{}'{}. Apply it?",
                self.summary(),
                self.conn.name,
                self.database_label(),
                self.caller.place()
            ),
            header: HEADER.to_string(),
            options: vec![
                AskOption {
                    label: APPLY.to_string(),
                    description: if matches!(self.write, Write::File { .. }) {
                        "Write this file now.".to_string()
                    } else if command {
                        "Run this command now.".to_string()
                    } else {
                        "Run this SQL now.".to_string()
                    },
                    preview: Some(sql),
                },
                AskOption {
                    label: REJECT.to_string(),
                    description: "Run nothing. The agent is told.".to_string(),
                    preview: None,
                },
            ],
            multi_select: false,
            fields: Vec::new(),
        }
    }
}

/// Every write filed and not yet taken. Shared behind an `Arc` by the SQL tools (which file) and
/// the coordinator (which decides and takes).
#[derive(Default)]
pub struct Writes {
    rows: Mutex<HashMap<AskId, PendingWrite>>,
}

impl Writes {
    /// Arm the confirm dialog for `write` and keep the write under its id. Writes whose rows left
    /// the armed table without a decision are forgotten first. A conversation that already has
    /// [`MAX_PENDING`] writes waiting is refused, and nothing is armed.
    pub fn file(&self, armed: &Armed, write: PendingWrite) -> Result<AskId, String> {
        let mut rows = self.lock();
        rows.retain(|id, row| row.decision.is_some() || armed.holds(*id));
        let agent = write.caller.agent;
        if rows
            .values()
            .filter(|row| row.caller.agent == agent)
            .count()
            >= MAX_PENDING
        {
            return Err(format!(
                "this conversation already has {MAX_PENDING} database writes waiting for the \
                 user. End your turn so the user can answer them, then ask again"
            ));
        }
        let ask_id = armed.arm(agent, vec![write.question()]);
        rows.insert(ask_id, write);
        Ok(ask_id)
    }

    /// The conversation that filed the write `ask_id`. `None` when no write has this id.
    pub fn owner(&self, ask_id: AskId) -> Option<AgentId> {
        self.lock().get(&ask_id).map(|row| row.caller.agent)
    }

    /// Record the user's answer to a write's dialog. `false` when no write has this id.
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

    /// The writes of a settled batch, in the order its rows were raised. Rows that are not writes
    /// are skipped.
    pub fn take(&self, rows: &[AskId]) -> Vec<PendingWrite> {
        let mut table = self.lock();
        rows.iter().filter_map(|id| table.remove(id)).collect()
    }

    /// Forget every write of a conversation: its dialogs are closed and nothing will answer them.
    pub fn forget_agent(&self, agent: AgentId) {
        self.lock().retain(|_, row| row.caller.agent != agent);
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<AskId, PendingWrite>> {
        self.rows
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// An answer as a decision. Only an *Apply* pick with no "Other" text applies. Anything else, a
/// chat included, rejects. The object-store servers' writes (`mcp::store::confirm`) read it too.
pub fn decision(outcome: &AskOutcome) -> Decision {
    let AskOutcome::Answered(answers) = outcome else {
        return Decision::Reject { said: None };
    };
    let Some(answer) = answers.iter().find(|a| a.question == 0) else {
        return Decision::Reject { said: None };
    };
    let notes = answer.notes.clone().filter(|n| !n.trim().is_empty());
    let other = answer.other.clone().filter(|o| !o.trim().is_empty());
    if answer.chosen.iter().any(|c| c == APPLY) && other.is_none() {
        return Decision::Apply { notes };
    }
    let said = match (other, notes) {
        (Some(other), Some(notes)) => Some(format!("{other} ({notes})")),
        (one, two) => one.or(two),
    };
    Decision::Reject { said }
}

/// Run every applied write of a batch through `run`, in order, and write the prompt that tells the
/// agent what happened. `run` returns the outcome as text. It is called only for an applied write.
pub fn settle(writes: Vec<PendingWrite>, mut run: impl FnMut(&PendingWrite) -> String) -> String {
    let mut out = String::from(match writes.len() {
        1 => "The user decided on the database write you asked for.\n",
        _ => "The user decided on the database writes you asked for, in the order you asked.\n",
    });
    for (at, write) in writes.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {} on connection '{}', database '{}': ",
            at + 1,
            write.tool,
            write.conn.name,
            write.database_label()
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
                out.push_str("the user rejected it. Nothing was run.\n");
                if let Some(said) = said {
                    out.push_str(&format!("- The user said: {said}\n"));
                }
            }
            Some(Decision::Dismissed) | None => {
                out.push_str("the user closed the dialog without an answer. Nothing was run.\n");
            }
        }
    }
    out
}

/// A failed batch (`apply_changes`, `edit_rows`) as the agent reads it. `unit` names what
/// `failure.index` counts (`change`, `edit`). A `Timeout` with no statement is the wait running
/// out ([`crate::db::agent::AgentDb::apply_changes`]): the batch may have run, so the report says
/// the outcome is unknown.
pub fn failed_batch(
    failure: &DbEditFailure,
    transactional: bool,
    unit: &str,
    text: &str,
) -> String {
    if failure.statement.is_empty() && failure.failure.kind == DbFailureKind::Timeout {
        return format!(
            "The outcome is unknown: the batch did not answer in time, and some or all of it may \
             have run.\nError: {text}\nRead the database again before you retry."
        );
    }
    // `u32::MAX` names no change: the batch failed before its first step, or at its `COMMIT`.
    let what = if failure.index == u32::MAX {
        if failure.statement.is_empty() {
            "before any statement ran".to_string()
        } else {
            format!("at {}, after every {unit}", failure.statement)
        }
    } else if failure.statement.is_empty() {
        format!("at {unit} {} before any statement ran", failure.index + 1)
    } else {
        format!("at {unit} {}: {}", failure.index + 1, failure.statement)
    };
    let after = if transactional {
        "The whole batch was rolled back."
    } else {
        "The batch could not run in a transaction: the statements before it stay applied."
    };
    format!("Failed {what}\nError: {text}\n{after}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_db::conn::DbKind;
    use kubiq_proto::ask::AskAnswer;
    use kubiq_proto::db::DbAgentSettings;

    fn conn() -> AgentConn {
        AgentConn {
            id: kubiq_proto::ids::DbConnId::generate(),
            name: "main".to_string(),
            kind: DbKind::Postgres,
            database: Some("shop".to_string()),
            agent: DbAgentSettings::default(),
            read_only: false,
            advanced: true,
            extensions: true,
        }
    }

    fn pending(agent: AgentId) -> PendingWrite {
        PendingWrite {
            caller: Caller {
                agent,
                key: agent.to_string(),
                title: "agent".to_string(),
                project: ProjectId::generate(),
                path: PathBuf::from("/tmp/p"),
                visits: None,
            },
            tool: "execute",
            conn: conn(),
            database: None,
            preview: vec!["DELETE FROM orders WHERE id = 1".to_string()],
            write: Write::Statements {
                statements: vec!["DELETE FROM orders WHERE id = 1".to_string()],
                max_rows: 10,
                max_field_size: 100,
                timeout: Duration::from_secs(1),
                panel: None,
                editor: None,
            },
            decision: None,
        }
    }

    /// The dialog must not name the database of the connection when the batch runs in another one.
    #[test]
    fn a_batch_of_changes_names_the_database_that_it_runs_in() {
        use kubiq_db::pg::change::PgChange;
        let mut write = pending(AgentId::generate());
        write.tool = "apply_changes";
        write.write = Write::Changes {
            changes: AdminBatch::Pg(vec![PgChange::DropDatabase {
                name: "old".into(),
                force: false,
            }]),
            timeout: Duration::from_secs(1),
        };
        assert!(write.database_label().starts_with("postgres, or template1"));
        assert!(write.summary().ends_with(" on the database old"));
        let question = format!("{:?}", write.question());
        assert!(question.contains("postgres, or template1"), "{question}");
        write.database = Some("hr".into());
        assert_eq!(write.database_label(), "hr");
    }

    fn picked(label: &str) -> AskOutcome {
        AskOutcome::Answered(vec![AskAnswer {
            question: 0,
            chosen: vec![label.to_string()],
            other: None,
            notes: None,
            fields: Vec::new(),
        }])
    }

    /// The whole path a write takes in the coordinator: filed, raised, answered, settled.
    fn through(outcome: Option<AskOutcome>) -> (String, usize) {
        let armed = Armed::new();
        let writes = Writes::default();
        let agent = AgentId::generate();
        let ask_id = writes.file(&armed, pending(agent)).unwrap();
        assert_eq!(
            armed.fire(agent).len(),
            1,
            "the dialog is raised at the turn end"
        );
        let answering = match &outcome {
            Some(outcome) => {
                assert!(writes.decide(ask_id, outcome));
                armed.answer(ask_id, outcome)
            }
            None => {
                writes.dismiss(ask_id);
                armed.close(ask_id)
            }
        };
        let crate::armed::Answering::Settled(settled) = answering else {
            panic!("a batch of one settles at once");
        };
        let taken = writes.take(&settled.rows);
        assert!(writes.is_empty());
        let mut runs = 0;
        let text = settle(taken, |_| {
            runs += 1;
            "ran".to_string()
        });
        (text, runs)
    }

    #[test]
    fn filing_a_write_arms_a_confirm_dialog_and_runs_nothing() {
        let armed = Armed::new();
        let writes = Writes::default();
        let agent = AgentId::generate();
        let ask_id = writes.file(&armed, pending(agent)).unwrap();
        assert!(armed.holds(ask_id));
        assert_eq!(writes.len(), 1);
        let raised = armed.fire(agent);
        let question = &raised[0].questions[0];
        kubiq_proto::ask::check(std::slice::from_ref(question)).expect("drawable");
        assert!(
            question.question.contains("'main'"),
            "{}",
            question.question
        );
        assert!(
            question.question.contains("'shop'"),
            "{}",
            question.question
        );
        assert_eq!(question.options[0].label, APPLY);
        assert_eq!(question.options[1].label, REJECT);
        assert_eq!(
            question.options[0].preview.as_deref(),
            Some("DELETE FROM orders WHERE id = 1;")
        );
    }

    #[test]
    fn a_signal_is_confirmed_and_names_the_pid() {
        let armed = Armed::new();
        let writes = Writes::default();
        let agent = AgentId::generate();
        let mut write = pending(agent);
        write.tool = "terminate_backend";
        write.preview = vec!["SELECT pg_catalog.pg_terminate_backend(4133)".to_string()];
        write.write = Write::Signal {
            pid: 4133,
            terminate: true,
            backend_start: Some("1700000000.25".into()),
            about: "user app, application api, database shop, idle in transaction, query: \
                    SELECT 1"
                .into(),
            timeout: Duration::from_secs(1),
        };
        let ask_id = writes.file(&armed, write).unwrap();
        assert!(armed.holds(ask_id));
        let raised = armed.fire(agent);
        let question = &raised[0].questions[0];
        assert!(
            question.question.contains("pid 4133"),
            "{}",
            question.question
        );
        assert!(
            question.question.contains("application api") && question.question.contains("SELECT 1"),
            "{}",
            question.question
        );
        assert_eq!(
            question.options[0].preview.as_deref(),
            Some("SELECT pg_catalog.pg_terminate_backend(4133);")
        );
    }

    #[test]
    fn a_write_runs_only_after_apply() {
        let (text, runs) = through(Some(picked(APPLY)));
        assert_eq!(runs, 1);
        assert!(text.contains("the user applied it"), "{text}");
        assert!(text.contains("ran"), "{text}");
    }

    #[test]
    fn a_rejected_write_runs_nothing_and_says_so() {
        let (text, runs) = through(Some(picked(REJECT)));
        assert_eq!(runs, 0);
        assert!(text.contains("the user rejected it"), "{text}");
    }

    #[test]
    fn a_dismissed_or_chatted_write_runs_nothing() {
        let (text, runs) = through(None);
        assert_eq!(runs, 0);
        assert!(text.contains("without an answer"), "{text}");
        let (text, runs) = through(Some(AskOutcome::Chat));
        assert_eq!(runs, 0);
        assert!(text.contains("rejected"), "{text}");
    }

    #[test]
    fn other_text_rejects_even_beside_apply() {
        let outcome = AskOutcome::Answered(vec![AskAnswer {
            question: 0,
            chosen: vec![APPLY.to_string()],
            other: Some("only the first one".to_string()),
            notes: None,
            fields: Vec::new(),
        }]);
        assert_eq!(
            decision(&outcome),
            Decision::Reject {
                said: Some("only the first one".to_string())
            }
        );
    }

    /// A write whose dialog left the armed table undecided (a failed turn) is forgotten by the next
    /// filing, and a conversation's writes go with its dialogs.
    #[test]
    fn undecided_writes_whose_dialog_is_gone_are_forgotten() {
        let armed = Armed::new();
        let writes = Writes::default();
        let agent = AgentId::generate();
        writes.file(&armed, pending(agent)).unwrap();
        armed.disarm(agent);
        writes.file(&armed, pending(agent)).unwrap();
        assert_eq!(writes.len(), 1);
        writes.forget_agent(agent);
        assert!(writes.is_empty());
    }

    #[test]
    fn a_conversation_can_have_only_so_many_writes_waiting() {
        let armed = Armed::new();
        let writes = Writes::default();
        let agent = AgentId::generate();
        for _ in 0..MAX_PENDING {
            writes.file(&armed, pending(agent)).unwrap();
        }
        let refused = writes.file(&armed, pending(agent)).unwrap_err();
        assert!(refused.contains("waiting"), "{refused}");
        assert_eq!(writes.len(), MAX_PENDING);
        // another conversation is not held back
        let other = AgentId::generate();
        let id = writes.file(&armed, pending(other)).unwrap();
        assert_eq!(writes.owner(id), Some(other));
    }

    #[test]
    fn a_sql_server_batch_previews_in_run_order_with_its_password_masked() {
        use kubiq_db::admin::Render;
        use kubiq_db::mssql::change::{LoginSource, MsChange, MsPassword};
        let changes = AdminBatch::Ms(vec![
            MsChange::DropLogin { name: "old".into() },
            MsChange::CreateLogin {
                name: "new".into(),
                source: LoginSource::Password {
                    password: MsPassword("s3cret".into()),
                    must_change: false,
                },
                options: Default::default(),
            },
        ]);
        let mut write = pending(AgentId::generate());
        write.conn.kind = DbKind::MsSql;
        write.tool = "apply_changes";
        write.preview = changes.render(Render::Preview).unwrap();
        write.write = Write::Changes {
            changes,
            timeout: Duration::from_secs(1),
        };
        let question = write.question();
        let sql = question.options[0].preview.clone().unwrap();
        // The drops run first (`kubiq_db::mssql::change::phase`), so a name is free to reuse.
        assert!(sql.starts_with("DROP LOGIN [old];"), "{sql}");
        assert!(
            sql.ends_with("CREATE LOGIN [new] WITH PASSWORD = N'xxxxxx';"),
            "{sql}"
        );
        assert!(!sql.contains("s3cret"), "{sql}");
        assert!(
            question.question.contains("2 schema or role changes"),
            "{}",
            question.question
        );
    }

    #[test]
    fn a_failed_batch_names_the_change_and_a_lost_wait_is_unknown() {
        use kubiq_proto::db::DbFailure;
        let at = |index, statement: &str, kind| DbEditFailure {
            index,
            statement: statement.to_string(),
            failure: DbFailure::new(kind, "x"),
        };
        let text = failed_batch(
            &at(1, "DROP ROLE a", DbFailureKind::Query),
            true,
            "change",
            "boom",
        );
        assert!(text.contains("at change 2: DROP ROLE a"), "{text}");
        assert!(text.contains("rolled back"), "{text}");
        let text = failed_batch(&at(0, "", DbFailureKind::Timeout), true, "change", "late");
        assert!(text.contains("outcome is unknown"), "{text}");
        assert!(!text.contains("before any statement"), "{text}");
        assert!(text.contains("Read the database again"), "{text}");
        // An index of u32::MAX names no change, and does not overflow.
        let text = failed_batch(
            &at(u32::MAX, "COMMIT", DbFailureKind::Query),
            true,
            "change",
            "boom",
        );
        assert!(text.contains("at COMMIT, after every change"), "{text}");
        let text = failed_batch(
            &at(u32::MAX, "", DbFailureKind::Query),
            true,
            "change",
            "boom",
        );
        assert!(text.contains("Failed before any statement ran"), "{text}");
        assert!(!text.contains("change 0"), "{text}");
    }
}
