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
use kubiq_db::pg::dump::DumpFormat;
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::DbConnState;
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
        db.utility = Some(UtilityDialog::new(connection, database, kind, version));
        cx.notify();
    }

    /// Change the dialog's choices.
    pub fn edit_db_utility(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut UtilityDialog)) {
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
        let (conn, database, file) = (dialog.conn, dialog.database.clone(), fields.file.trim().to_string());
        let job = DbJobId::generate();
        let message = match dialog.kind {
            UtilityKind::Backup => Message::DbBackup {
                project_id: project,
                conn,
                job,
                database,
                file,
                options: dialog.dump_options(&fields),
            },
            UtilityKind::Restore => Message::DbRestore {
                project_id: project,
                conn,
                job,
                database,
                file,
                options: dialog.restore_options(&fields),
            },
        };
        if let Some(db) = self.db_mut(cx) {
            db.utility = None;
            db.jobs.start(job, conn, command);
        }
        self.bus.send(message);
        self.pending_panels.push(PanelEdit::Reveal(PanelKind::DbJobs));
        self.tick_db_jobs(cx);
        cx.notify();
    }

    /// The dialog's text fields, made where there is a `Window`.
    pub(super) fn build_db_utility_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.db(cx).and_then(|db| db.utility.as_ref()) else {
            return;
        };
        if dialog.file.is_some() {
            return;
        }
        let (default, backup) = (dialog.default_file(), dialog.kind == UtilityKind::Backup);
        let file = cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder("backups/shop.dump");
            if default.is_empty() { state } else { state.default_value(default) }
        });
        let schemas = cx.new(|cx| InputState::new(window, cx).placeholder("Every schema"));
        let tables = cx.new(|cx| InputState::new(window, cx).placeholder("Every table"));
        let exclude = backup.then(|| cx.new(|cx| InputState::new(window, cx).placeholder("None")));
        // Every keystroke redraws the preview.
        let watch = [Some(&file), Some(&schemas), Some(&tables), exclude.as_ref()]
            .into_iter()
            .flatten()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.utility.as_mut()) {
            dialog.file = Some(file);
            dialog.schemas = Some(schemas);
            dialog.tables = Some(tables);
            dialog.exclude_tables = exclude;
            dialog.watch = watch;
        }
    }
}
