//! The Import / Export dialog (PostgreSQL advanced mode): opening it from the explorer's menu or
//! a table tab, its options, Run, and the job's progress.
//!
//! Run files the job on [`crate::state::db::jobs::DbJobs`] under a `DbJobId` minted here, sends
//! `DbCopy` with the path as typed, closes the dialog and reveals the Jobs panel. The host opens
//! the file, so the window never assumes it runs on the same machine.

use super::*;
use crate::state::db::copy::{CopyDialog, CopyField};
use crate::state::db::tree::NodeKind;
use gpui::Window;
use gpui_component::input::InputState;
use kubiq_db::pg::copy::CopyDirection;
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::{DbConnState, ObjectKind, TableRef};
use kubiq_proto::ids::DbJobId;
use kubiq_proto::notifications::{Family, Level, NotificationRequest};

impl AppState {
    /// The explorer's `Import data…` and `Export data…` on a table row.
    pub(super) fn open_db_copy(
        &mut self,
        conn: DbConnId,
        node: &str,
        direction: CopyDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(found) = self.db(cx).and_then(|db| db.tree.node(conn, node)) else {
            return;
        };
        let database = found.database();
        let NodeKind::Object(obj) = &found.kind else {
            return;
        };
        // a view, a materialized view or a foreign table exports through a SELECT, and takes
        // no import
        let view = obj.kind != ObjectKind::Table;
        if view && direction == CopyDirection::Import {
            return;
        }
        let table = TableRef {
            database,
            schema: obj.schema.clone(),
            name: obj.name.clone(),
        };
        self.open_db_copy_on(conn, table, direction, cx);
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.copy.as_mut()) {
            dialog.view = view;
        }
    }

    /// A table tab's `Import…` and `Export…`.
    pub fn db_table_copy(&mut self, key: &str, direction: CopyDirection, cx: &mut Context<Self>) {
        let Some((conn, table)) = self
            .db(cx)
            .and_then(|db| db.table_tab(key))
            .map(|tab| (tab.conn, tab.table.clone()))
        else {
            return;
        };
        self.open_db_copy_on(conn, table, direction, cx);
    }

    /// The dialog on one table, from the explorer or a table tab.
    pub fn open_db_copy_on(
        &mut self,
        conn: DbConnId,
        table: TableRef,
        direction: CopyDirection,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let version = match db.state_of(conn) {
            DbConnState::Connected { server } => PgVersion::from_server_version(server),
            _ => None,
        };
        db.copy = Some(CopyDialog::new(
            conn,
            table.database,
            direction,
            table.schema.unwrap_or_else(|| "public".to_string()),
            table.name,
            version,
        ));
        cx.notify();
    }

    /// Change the dialog's choices.
    pub fn edit_db_copy(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut CopyDialog)) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.copy.as_mut()) {
            edit(dialog);
        }
        cx.notify();
    }

    /// A new format. A path still at its default follows the format's extension.
    pub fn set_db_copy_format(
        &mut self,
        format: kubiq_db::pg::copy::CopyFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.db_mut(cx).and_then(|db| db.copy.as_mut()) else {
            return;
        };
        let before = dialog.default_path();
        dialog.set_format(format);
        let after = dialog.default_path();
        let path = dialog
            .fields
            .iter()
            .find(|(f, _)| *f == CopyField::Path)
            .map(|(_, input)| input.clone());
        if let Some(path) = path
            && path.read(cx).value().trim() == before
        {
            path.update(cx, |s, cx| s.set_value(after, window, cx));
        }
        cx.notify();
    }

    pub fn close_db_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.copy = None;
        }
        cx.notify();
    }

    /// The dialog's Run.
    pub fn run_db_copy(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(dialog) = self.db(cx).and_then(|db| db.copy.as_ref()) else {
            return;
        };
        let text = |f: CopyField| {
            dialog
                .fields
                .iter()
                .find(|(field, _)| *field == f)
                .map(|(_, input)| input.read(cx).value().to_string())
                .unwrap_or_default()
        };
        let statement = match dialog.statement(text) {
            Ok(statement) => statement,
            Err(cause) => {
                self.raise_notification(NotificationRequest::new(
                    Level::Error,
                    Family::Host,
                    format!("{}: {cause}", dialog.direction.verb()),
                ));
                cx.notify();
                return;
            }
        };
        let spec = dialog.spec(text);
        let path = text(CopyField::Path).trim().to_string();
        let (conn, database) = (dialog.conn, dialog.database.clone());
        let job = DbJobId::generate();
        if let Some(db) = self.db_mut(cx) {
            db.copy = None;
            db.jobs.start(job, conn, statement);
        }
        self.bus.send(Message::DbCopy {
            project_id: project,
            conn,
            job,
            database,
            spec,
            path,
        });
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbJobs));
        self.tick_db_jobs(cx);
        cx.notify();
    }

    /// The dialog's text fields, made where there is a `Window`.
    pub(super) fn build_db_copy_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.db(cx).and_then(|db| db.copy.as_ref()) else {
            return;
        };
        if !dialog.fields.is_empty() {
            return;
        }
        let path = dialog.default_path();
        let fields: Vec<(CopyField, gpui::Entity<InputState>)> = CopyField::ALL
            .iter()
            .map(|&f| {
                let input = cx.new(|cx| {
                    let state = InputState::new(window, cx).placeholder(f.placeholder());
                    if f == CopyField::Path {
                        state.default_value(path.clone())
                    } else {
                        state
                    }
                });
                (f, input)
            })
            .collect();
        // Every keystroke redraws the footer's statement.
        let watch = fields
            .iter()
            .map(|(_, field)| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.copy.as_mut()) {
            dialog.fields = fields;
            dialog.watch = watch;
        }
    }

    pub(super) fn on_db_job_progress(
        &mut self,
        project: ProjectId,
        job: DbJobId,
        done: u64,
        total: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.projects.get_mut(&project)
            && open.db.jobs.progress(job, done, total)
        {
            cx.notify();
        }
    }
}
