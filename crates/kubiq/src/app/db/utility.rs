//! The Backup and Restore dialogs (PostgreSQL advanced mode): opening one from the explorer's
//! menu on a database, its options, and Run.
//!
//! Run files the job on [`crate::state::db::jobs::DbJobs`] under a `DbJobId` minted here, sends
//! `DbBackup` or `DbRestore` with the file as typed, closes the dialog and reveals the Jobs panel.
//! A restore asks first, with the danger confirm that names the target database. The host finds
//! the tool and reads the file, so the window never assumes it runs on the same machine. The
//! job's replies are the maintenance job's (`app/db/maintenance.rs`).

use super::*;
use crate::state::db::tree::NodeKind;
use crate::state::db::utility::{Fields, UtilityDialog, UtilityKind};
use gpui::Window;
use gpui_component::input::InputState;
use kubiq_db::pg::dump::{DumpFormat, DumpOptions, RestoreFile, RestoreOptions};

/// What [`AppState::start_db_utility`] runs.
#[derive(Clone, Debug)]
pub enum UtilityRun {
    Backup(DumpOptions),
    Restore(RestoreOptions),
}
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::{DbConnState, DbFailure};
use kubiq_proto::ids::DbJobId;
use kubiq_proto::notifications::{Family, Level, NotificationRequest};

impl AppState {
    /// The explorer's `Backup…` and `Restore…` on a database row.
    pub(super) fn open_db_utility(
        &mut self,
        conn: DbConnId,
        node: &str,
        kind: UtilityKind,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some(NodeKind::Database(database)) = db.tree.node(conn, node).map(|n| n.kind.clone())
        else {
            return;
        };
        let Some(connection) = db.connection(conn) else {
            return;
        };
        let version = match db.state_of(conn) {
            DbConnState::Connected { server } => PgVersion::from_server_version(server),
            _ => None,
        };
        let dialog = UtilityDialog::new(connection, database, kind, version);
        let server = dialog.version;
        db.utility = Some(dialog);
        // The tools the host would run: the preview takes their paths and versions.
        if let Some(project) = self.project(cx) {
            self.bus.send(Message::DbUtilityTools {
                project_id: project,
                conn,
                server,
            });
        }
        cx.notify();
    }

    /// The host's answer: the dialog previews and gates with these tools.
    pub(super) fn on_db_utility_tools(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        tools: Vec<kubiq_db::pg::dump::FoundTool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(dialog) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.utility.as_mut())
            .filter(|d| d.conn == conn)
        {
            dialog.tools = tools;
            cx.notify();
        }
    }

    /// The Restore dialog's *List contents* (`open_script` false) or *Open in SQL tab* (true):
    /// ask the host to read the file.
    pub fn read_db_restore_file(&mut self, open_script: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let file = self.db_utility_fields(cx).file.trim().to_string();
        let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) else {
            return;
        };
        if file.is_empty() || dialog.reading {
            return;
        }
        dialog.reading = true;
        dialog.open_script = open_script;
        dialog.read_error = None;
        let conn = dialog.conn;
        self.bus.send(Message::DbRestoreFile {
            project_id: project,
            conn,
            file,
        });
        cx.notify();
    }

    /// The host read the file: an archive's entries fill the list, a script opens in a SQL tab
    /// when that was asked.
    pub(super) fn on_db_restore_file(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        file: String,
        result: Result<RestoreFile, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.utility.as_mut())
            .filter(|d| d.conn == conn && d.reading)
        else {
            return;
        };
        dialog.reading = false;
        let open_script = std::mem::take(&mut dialog.open_script);
        match result {
            Err(failure) => dialog.read_error = Some(failure.message),
            Ok(RestoreFile::Archive { database, toc }) => {
                dialog.toc = toc;
                dialog.listed = Some(file);
                dialog.unticked.clear();
                // The database the archive makes goes in the Create database field, where there
                // is a `Window` (`build_db_utility_widgets`).
                dialog.archive_database = database;
            }
            Ok(RestoreFile::Script(text)) if open_script => {
                let database = Some(dialog.database.clone());
                if let Some(open) = self.projects.get_mut(&project) {
                    open.db.utility = None;
                }
                self.open_db_sql_text(conn, database, text, cx);
            }
            Ok(RestoreFile::Script(_)) => {
                dialog.read_error = Some("the file is a SQL script; it has no entries".to_string())
            }
        }
        cx.notify();
    }

    /// Change the dialog's choices.
    pub fn edit_db_utility(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut UtilityDialog),
    ) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) {
            edit(dialog);
            dialog.confirming = false;
        }
        cx.notify();
    }

    /// The backup's format. A file name still at the old format's default follows the new one.
    pub fn set_db_dump_format(
        &mut self,
        format: DumpFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) else {
            return;
        };
        let old = dialog.default_file();
        dialog.dump.format = format;
        if format != DumpFormat::Directory {
            dialog.dump.jobs = None;
        }
        if format == DumpFormat::Tar {
            dialog.dump.compression = None;
        }
        let new = dialog.default_file();
        if let Some(file) = dialog.file.clone()
            && file.read(cx).value() == old
        {
            file.update(cx, |state, cx| state.set_value(new, window, cx));
        }
        cx.notify();
    }

    pub fn close_db_utility(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.utility = None;
        }
        cx.notify();
    }

    /// The confirm's No: back to the dialog.
    pub fn keep_db_utility(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) {
            dialog.confirming = false;
        }
        cx.notify();
    }

    /// The text of the dialog's fields.
    pub fn db_utility_fields(&self, cx: &Context<Self>) -> Fields {
        let Some(dialog) = self.db(cx).and_then(|db| db.utility.as_ref()) else {
            return Fields::default();
        };
        let text = |field: &Option<gpui::Entity<InputState>>| {
            field
                .as_ref()
                .map(|f| f.read(cx).value().to_string())
                .unwrap_or_default()
        };
        Fields {
            file: text(&dialog.file),
            schemas: text(&dialog.schemas),
            tables: text(&dialog.tables),
            exclude_tables: text(&dialog.exclude_tables),
            functions: text(&dialog.functions),
            triggers: text(&dialog.triggers),
            indexes: text(&dialog.indexes),
            create_name: text(&dialog.create_name),
        }
    }

    /// The dialog's Run. A restore asks first; `confirmed` is the answer.
    pub fn run_db_utility(&mut self, confirmed: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let fields = self.db_utility_fields(cx);
        let Some(dialog) = self.db(cx).and_then(|db| db.utility.as_ref()) else {
            return;
        };
        let command = match dialog.command(&fields) {
            Ok(command) => command,
            Err(cause) => {
                let what = match dialog.kind {
                    UtilityKind::Backup => "Backup",
                    UtilityKind::Restore => "Restore",
                };
                self.raise_notification(NotificationRequest::new(
                    Level::Error,
                    Family::Host,
                    format!("{what}: {cause}"),
                ));
                cx.notify();
                return;
            }
        };
        if dialog.kind == UtilityKind::Restore && !confirmed {
            if let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) {
                dialog.confirming = true;
            }
            cx.notify();
            return;
        }
        let (conn, database, file) = (
            dialog.conn,
            dialog.target(&fields),
            fields.file.trim().to_string(),
        );
        let run = match dialog.kind {
            UtilityKind::Backup => UtilityRun::Backup(dialog.dump_options(&fields)),
            UtilityKind::Restore => UtilityRun::Restore(dialog.restore_options(&fields)),
        };
        if let Some(db) = self.db_mut(cx) {
            db.utility = None;
        }
        self.start_db_utility(project, conn, database, file, run, command, cx);
    }

    /// Start a backup or a restore as a job: file it in the Jobs list under a new `DbJobId`, send
    /// `DbBackup` or `DbRestore`, and reveal the Jobs panel. `command` is the line the list shows
    /// until the host sends its own. The caller has already asked: a restore's confirm names the
    /// target database. The dialog's Run ends here, and so does an edition's backup panel.
    #[allow(clippy::too_many_arguments)]
    pub fn start_db_utility(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        database: String,
        file: String,
        run: UtilityRun,
        command: String,
        cx: &mut Context<Self>,
    ) -> DbJobId {
        let job = DbJobId::generate();
        let message = match run {
            UtilityRun::Backup(options) => Message::DbBackup {
                project_id: project,
                conn,
                job,
                database,
                file,
                options,
            },
            UtilityRun::Restore(options) => Message::DbRestore {
                project_id: project,
                conn,
                job,
                database,
                file,
                options,
            },
        };
        if let Some(db) = self.db_mut(cx) {
            db.jobs.start(job, conn, command);
        }
        self.bus.send(message);
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbJobs));
        self.tick_db_jobs(cx);
        cx.notify();
        job
    }

    /// The dialog's text fields, made where there is a `Window`.
    pub(super) fn build_db_utility_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) else {
            return;
        };
        if dialog.file.is_some() {
            // A listed archive's database name goes in the Create database field.
            if let (Some(name), Some(field)) =
                (dialog.archive_database.take(), dialog.create_name.clone())
            {
                field.update(cx, |state, cx| state.set_value(name, window, cx));
            }
            return;
        }
        let (default, backup) = (dialog.default_file(), dialog.kind == UtilityKind::Backup);
        let database = dialog.database.clone();
        let file = cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder("backups/shop.dump");
            if default.is_empty() {
                state
            } else {
                state.default_value(default)
            }
        });
        let schemas = cx.new(|cx| InputState::new(window, cx).placeholder("Every schema"));
        let tables = cx.new(|cx| InputState::new(window, cx).placeholder("Every table"));
        let exclude = backup.then(|| cx.new(|cx| InputState::new(window, cx).placeholder("None")));
        let mut restore_field = |placeholder: &'static str, cx: &mut Context<Self>| {
            (!backup).then(|| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)))
        };
        let functions = restore_field("None", cx);
        let triggers = restore_field("None", cx);
        let indexes = restore_field("None", cx);
        let create_name =
            (!backup).then(|| cx.new(|cx| InputState::new(window, cx).default_value(database)));
        // Every keystroke redraws the preview.
        let watch = [
            Some(&file),
            Some(&schemas),
            Some(&tables),
            exclude.as_ref(),
            functions.as_ref(),
            triggers.as_ref(),
            indexes.as_ref(),
            create_name.as_ref(),
        ]
        .into_iter()
        .flatten()
        .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
        .collect();
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) {
            dialog.file = Some(file);
            dialog.schemas = Some(schemas);
            dialog.tables = Some(tables);
            dialog.exclude_tables = exclude;
            dialog.functions = functions;
            dialog.triggers = triggers;
            dialog.indexes = indexes;
            dialog.create_name = create_name;
            dialog.watch = watch;
        }
    }
}
