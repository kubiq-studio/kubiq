//! The Maintenance dialog and the Jobs panel (PostgreSQL advanced mode): opening the dialog from
//! the explorer's menu, its options, Run, and every reply of a job.
//!
//! Run files the job on [`crate::state::db::jobs::DbJobs`] under a `DbJobId` minted here, sends
//! `DbMaintenance`, closes the dialog and reveals the Jobs panel. A statement that locks the table
//! for its whole run asks first, with the danger confirm. A finished job raises a quiet
//! notification.

use std::time::Duration;

use super::*;
use crate::state::db::jobs::JobState;
use crate::state::db::maintenance::{MaintKind, MaintenanceDialog};
use crate::state::db::tree::NodeKind;
use gpui::Window;
use gpui_component::input::InputState;
use kubiq_db::pg::maintenance::{MaintenanceTarget, PgNotice};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::DbConnState;
use kubiq_proto::ids::DbJobId;
use kubiq_proto::notifications::{Family, Level, NotificationRequest};

/// How often the Jobs panel redraws while a job runs, for its elapsed time.
const TICK: Duration = Duration::from_millis(500);

impl AppState {
    /// The explorer's `Maintenance: …` on a database, schema or table row.
    pub(super) fn open_db_maintenance(
        &mut self,
        conn: DbConnId,
        node: &str,
        kind: MaintKind,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some(found) = db.tree.node(conn, node) else {
            return;
        };
        let database = found.database();
        let target = match &found.kind {
            NodeKind::Database(name) => MaintenanceTarget::Database { name: name.clone() },
            NodeKind::Schema { schema, .. } => MaintenanceTarget::Schema {
                name: schema.clone(),
            },
            NodeKind::Object(obj) => MaintenanceTarget::Table {
                schema: obj.schema.clone().unwrap_or_else(|| "public".to_string()),
                name: obj.name.clone(),
            },
            _ => return,
        };
        let version = match db.state_of(conn) {
            DbConnState::Connected { server } => PgVersion::from_server_version(server),
            _ => None,
        };
        db.maintenance = Some(MaintenanceDialog::new(
            conn, database, target, kind, version,
        ));
        cx.notify();
    }

    /// Change the dialog's choices.
    pub fn edit_db_maintenance(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut MaintenanceDialog),
    ) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.maintenance.as_mut()) {
            edit(dialog);
            dialog.confirming = false;
        }
        cx.notify();
    }

    pub fn close_db_maintenance(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.maintenance = None;
        }
        cx.notify();
    }

    /// The dialog's Run. A statement that locks the table asks first; `confirmed` is the answer.
    pub fn run_db_maintenance(
        &mut self,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(dialog) = self.db(cx).and_then(|db| db.maintenance.as_ref()) else {
            return;
        };
        let text = |field: &Option<gpui::Entity<InputState>>| {
            field
                .as_ref()
                .map(|f| f.read(cx).value().to_string())
                .unwrap_or_default()
        };
        let (tablespace, index) = (text(&dialog.tablespace), text(&dialog.index));
        let action = dialog.action(&tablespace, &index);
        let statement = match action.render(&dialog.target, dialog.version) {
            Ok(statement) => statement,
            Err(cause) => {
                self.raise_notification(NotificationRequest::new(
                    Level::Error,
                    Family::Host,
                    format!("Maintenance: {cause}"),
                ));
                cx.notify();
                return;
            }
        };
        if action.locks_out() && !confirmed {
            if let Some(dialog) = self.db_mut(cx).and_then(|db| db.maintenance.as_mut()) {
                dialog.confirming = true;
            }
            cx.notify();
            return;
        }
        let (conn, database, target) =
            (dialog.conn, dialog.database.clone(), dialog.target.clone());
        let job = DbJobId::generate();
        if let Some(db) = self.db_mut(cx) {
            db.maintenance = None;
            db.jobs.start(job, conn, statement);
        }
        self.bus.send(Message::DbMaintenance {
            project_id: project,
            conn,
            job,
            database,
            target,
            action,
        });
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbJobs));
        self.tick_db_jobs(cx);
        let _ = window;
        cx.notify();
    }

    /// The danger confirm's No: back to the dialog.
    pub fn keep_db_maintenance(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.maintenance.as_mut()) {
            dialog.confirming = false;
        }
        cx.notify();
    }

    /// The dialog's two text fields, made where there is a `Window`.
    pub(super) fn build_db_maintenance_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let unbuilt = self
            .db(cx)
            .and_then(|db| db.maintenance.as_ref())
            .is_some_and(|dialog| dialog.tablespace.is_none());
        if !unbuilt {
            return;
        }
        let tablespace = cx.new(|cx| InputState::new(window, cx).placeholder("pg_default"));
        let index = cx.new(|cx| InputState::new(window, cx).placeholder("The last one used"));
        // Every keystroke redraws the footer's statement.
        let watch = [&tablespace, &index]
            .into_iter()
            .map(|field| cx.observe(field, |_, _, cx| cx.notify()))
            .collect();
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.maintenance.as_mut()) {
            dialog.tablespace = Some(tablespace);
            dialog.index = Some(index);
            dialog.watch = watch;
        }
    }

    /// Redraw while a job runs, so its elapsed time moves. One loop per window: it starts only if
    /// none runs, and runs while any open project has a job queued or running, so a project that
    /// comes back to the screen finds it still going.
    pub(super) fn tick_db_jobs(&mut self, cx: &mut Context<Self>) {
        if self.db_jobs_ticking {
            return;
        }
        self.db_jobs_ticking = true;
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let alive = this.update(cx, |this, cx| {
                    let running = this
                        .projects
                        .values()
                        .any(|open| open.db.jobs.running() > 0);
                    if this.db(cx).is_some_and(|db| db.jobs.running() > 0) {
                        cx.notify();
                    }
                    if !running {
                        this.db_jobs_ticking = false;
                    }
                    running
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    // ── The Jobs panel ──────────────────────────────────────────────

    pub fn select_db_job(&mut self, job: DbJobId, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.jobs.selected = Some(job);
        }
        cx.notify();
    }

    /// Stop: `pg_cancel_backend` on the job's session. The job ends as cancelled.
    pub fn stop_db_job(&mut self, job: DbJobId, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let conn = self.db_mut(cx).and_then(|db| db.jobs.stopping(job));
        if let Some(conn) = conn {
            self.bus.send(Message::DbJobCancel {
                project_id: project,
                conn,
                job,
            });
        }
        cx.notify();
    }

    pub fn clear_db_jobs(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.jobs.clear_finished();
        }
        cx.notify();
    }

    // ── Replies ─────────────────────────────────────────────────────

    pub(super) fn on_db_job_started(
        &mut self,
        project: ProjectId,
        job: DbJobId,
        statement: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.projects.get_mut(&project)
            && open.db.jobs.started(job, statement)
        {
            cx.notify();
        }
    }

    pub(super) fn on_db_job_output(
        &mut self,
        project: ProjectId,
        job: DbJobId,
        lines: Vec<PgNotice>,
        cx: &mut Context<Self>,
    ) {
        if let Some(open) = self.projects.get_mut(&project)
            && open.db.jobs.output(job, lines)
        {
            cx.notify();
        }
    }

    /// A job ended: file it, and raise a quiet notification.
    pub(super) fn on_db_job_finished(
        &mut self,
        project: ProjectId,
        job: DbJobId,
        result: Result<(), DbFailure>,
        elapsed_ms: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(done) = open.db.jobs.finished(job, result, elapsed_ms) else {
            return;
        };
        let what = done.statement.clone();
        let request = match &done.state {
            JobState::Failed(cause) => {
                NotificationRequest::new(Level::Error, Family::Host, format!("{what}: {cause}"))
            }
            JobState::Cancelled => {
                NotificationRequest::new(Level::Info, Family::Host, format!("{what}: cancelled"))
            }
            _ => NotificationRequest::new(
                Level::Info,
                Family::Host,
                format!("{what}: done in {:.1} s", done.seconds()),
            ),
        };
        self.raise_notification(NotificationRequest {
            muted: true,
            ..request
        });
        cx.notify();
    }
}
