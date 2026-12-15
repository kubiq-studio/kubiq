//! The plan analyzer tab's handlers (`PanelKind::DbPlan`): opening one from a SQL tab's plan,
//! Re-explain and its confirm, the reply, the toolbar toggles, the selection and the key walk, and
//! Ask agent.
//!
//! Paste plan, the "Analyze a plan" dialog and a dropped file open a plan tab over a text, read
//! off the window's thread (`db_plan_spawn`). The dialog's tab has a connection when the user
//! picks one. "Save plan…" writes a tab's plan as a `*.pgplan.md` document through the editor's
//! Save as, and "Export…" writes the raw plan alone.
//!
//! Re-explain is a `DbQuery` on the tab's own session with `DbRun::Explain`, so the host's explain
//! path (and its rollback of an analyze) is the SQL tab's. An analyze of a statement that is not
//! read-only asks first, with the class `kubiq_db::pg::plan::classify` gives.
//!
//! A tab with a connection probes for HypoPG on the same session (`hypo::PROBE`, read-only).
//! **Try** sends `DbRun::WhatIf` with the index and shows Compare: the plan on screen against the
//! what-if plan, which replaces nothing. Apply's loop (§12.3) waits for the applied SQL to run in
//! its SQL tab, explains again, and reports the delta to the agent that proposed it.

use gpui::Window;
use gpui_component::input::TextareaState;

use super::*;
use crate::state::db::analyzer::{
    AnalyzeDialog, Applying, AskAbout, AskDialog, Before, DbPlanTab, PlanJob, PlanView, Step,
    loop_failed, loop_report, plan_docs,
};
use kubiq_db::pg::plan::{Engine, hypo};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::DbConnState;

/// A connection's SQL dialect.
fn conn_dialect(db: &DbState, conn: DbConnId) -> Dialect {
    db.connection(conn)
        .map_or(Dialect::Generic, |c| Dialect::from(c.config.kind))
}

/// A PostgreSQL connection's server version, while it is connected. It gates the PostgreSQL
/// options and the HypoPG probe, so any other server has none.
fn conn_version(db: &DbState, conn: DbConnId) -> Option<PgVersion> {
    if conn_dialect(db, conn) != Dialect::Postgres {
        return None;
    }
    match db.state_of(conn) {
        DbConnState::Connected { server } => PgVersion::from_server_version(server),
        _ => None,
    }
}
use crate::state::db::sql::ResultBody;
use crate::state::new_agent::NewAgentOpen;
use crate::state::workbench::FileDialog;
use kubiq_db::sql::Dialect;
use kubiq_proto::db::{DbOutcome, DbPlanAgentState, DbRun, DbRunOptions};
use kubiq_proto::ids::DbPlanId;

impl AppState {
    /// The plan tab a panel key names, looked up across every project the window holds, so the
    /// dock can ask for a tab's label without a context.
    pub fn db_plan_lookup(&self, key: &str) -> Option<&DbPlanTab> {
        self.projects
            .values()
            .find_map(|open| open.db.plan_tab(key))
    }

    /// A plan tab by key: the project's, else a `*.pgplan.md` document's.
    fn db_plan_mut<'a>(&'a mut self, key: &str, cx: &'a mut App) -> Option<&'a mut DbPlanTab> {
        if self.db(cx).is_some_and(|db| db.plan_tab(key).is_some()) {
            return self.db_mut(cx)?.plan_tab_mut(key);
        }
        plan_docs(cx).by_key_mut(key)
    }

    /// A plan tab by key in any project the window holds, else a `*.pgplan.md` document's: where
    /// a background read lands, whatever project is on screen by then.
    fn db_plan_any_mut<'a>(&'a mut self, key: &str, cx: &'a mut App) -> Option<&'a mut DbPlanTab> {
        if self.projects.values().any(|o| o.db.plan_tab(key).is_some()) {
            return self
                .projects
                .values_mut()
                .find_map(|o| o.db.plan_tab_mut(key));
        }
        plan_docs(cx).by_key_mut(key)
    }

    /// Run a plan tab's read on the background executor and hand the answer to the tab. An
    /// answer for a closed tab, or one a newer read replaced, is dropped.
    pub(crate) fn db_plan_spawn(
        &mut self,
        key: String,
        generation: u64,
        job: PlanJob,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let read = cx.background_spawn(async move { job.run() }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.db_plan_any_mut(&key, cx) {
                    tab.apply(generation, read);
                }
                this.db_plan_loop_report(&key, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Open a plan tab in the project on screen, and read `raw` into it off the window's thread.
    fn db_plan_open(&mut self, mut plan: DbPlanTab, raw: String, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let key = plan.key.clone();
        let job = (!raw.trim().is_empty()).then(|| plan.job(raw, Before::None));
        open.db.plans.push(plan);
        if let Some((generation, job)) = job {
            self.db_plan_spawn(key.clone(), generation, job, cx);
        }
        self.db_plan_probe(project, &key);
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::DbPlan(key.clone())));
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbPlan(key)));
        cx.notify();
    }

    /// "Analyze a plan…": the dialog of §11.6, over the clipboard's text when it holds some.
    /// The navigator's entry switches to DB mode first, where the plan tab is drawn.
    pub fn open_db_plan_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clip = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        let plan = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx)
                .auto_grow(6, 14)
                .placeholder("EXPLAIN output: JSON, XML, YAML or text");
            // A clipboard larger than the largest plan read is not loaded.
            if !clip.trim().is_empty() && clip.len() <= kubiq_db::pg::plan::read::MAX_PASTE {
                s.set_value(clip, window, cx);
            }
            s
        });
        let query = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .placeholder("Optional: the statement the plan belongs to")
        });
        let focus = plan.read(cx).focus_handle(cx);
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        db.plan_dialog = Some(AnalyzeDialog {
            plan,
            query,
            format: None,
            conn: None,
            line: Default::default(),
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Change the dialog's format or connection.
    pub fn edit_db_plan_dialog(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut AnalyzeDialog),
    ) {
        if let Some(dialog) = self.db_mut(cx).and_then(|db| db.plan_dialog.as_mut()) {
            edit(dialog);
        }
        cx.notify();
    }

    pub fn close_db_plan_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(db) = self.db_mut(cx) {
            db.plan_dialog = None;
        }
        cx.notify();
    }

    /// Analyze: a plan tab over the dialog's plan, read as its format, with its statement and,
    /// when one is picked, its connection for Re-explain. Nothing runs on the server.
    pub fn submit_db_plan_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let Some(dialog) = db.plan_dialog.take() else {
            return;
        };
        let raw = dialog.plan.read(cx).value().to_string();
        let sql = dialog.query.read(cx).value().to_string();
        let Some(db) = self.db(cx) else {
            return;
        };
        let conn = dialog.conn.filter(|c| db.connection(*c).is_some());
        let mut plan = DbPlanTab::empty(conn, None, sql.clone());
        plan.forced = dialog.format;
        if let Some(c) = conn {
            plan.read_only = db.is_read_only(c);
            plan.dialect = conn_dialect(db, c);
            plan.version = conn_version(db, c);
        }
        // A query and a connection without a plan: explain the query.
        if raw.trim().is_empty()
            && let Some(c) = conn
            && !sql.trim().is_empty()
        {
            self.db_plan_explain(c, None, sql, cx);
            return;
        }
        if sql.trim().is_empty() {
            plan.title = "Plan · pasted".into();
        }
        if raw.trim().is_empty() {
            plan.error = Some("The plan field is empty.".into());
        }
        self.db_plan_open(plan, raw, cx);
    }

    /// Open a plan tab on `conn` for `sql` and explain it at once: a plain plan, generic when
    /// the statement has a `$n` parameter and the server takes `GENERIC_PLAN`. Answers the tab's
    /// key. The "Analyze a plan" dialog uses it for a query with no plan, and an edition's panel
    /// for a query it lists.
    pub fn db_plan_explain(
        &mut self,
        conn: DbConnId,
        database: Option<String>,
        sql: String,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self.project(cx)?;
        let open = self.projects.get_mut(&project)?;
        open.db.connection(conn)?;
        let mut plan = DbPlanTab::empty(Some(conn), database, sql);
        plan.read_only = open.db.is_read_only(conn);
        plan.dialect = conn_dialect(&open.db, conn);
        plan.version = conn_version(&open.db, conn);
        plan.generic_plan = kubiq_db::pg::plan::capture::has_parameters(&plan.sql)
            && kubiq_db::pg::plan::capture::ExplainGates::of(plan.version, false).generic_plan;
        let key = plan.key.clone();
        open.db.plans.push(plan);
        self.db_plan_probe(project, &key);
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::DbPlan(key.clone())));
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbPlan(key.clone())));
        self.db_plan_send(project, &key, cx);
        Some(key)
    }

    /// A file dropped on the analyzer: its text is read and analyzed off the window's thread,
    /// in a new plan tab. The file is on this window's machine: the drop came from its desktop.
    pub fn db_plan_drop(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) {
        let Some(path) = paths.first().cloned() else {
            return;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let mut plan = DbPlanTab::pasted();
        plan.title = format!("Plan · {name}");
        // The job's text is the file's: an empty job marks the tab as reading.
        let (generation, job) = plan.job(String::new(), Before::None);
        let key = plan.key.clone();
        open.db.plans.push(plan);
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::DbPlan(key.clone())));
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbPlan(key.clone())));
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    use std::io::Read as _;
                    let max = kubiq_db::pg::plan::read::MAX_PASTE;
                    let too_big = || "the file is larger than the largest plan read".to_string();
                    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
                    if !meta.is_file() {
                        return Err("only a regular file can be read as a plan".to_string());
                    }
                    if meta.len() > max as u64 {
                        return Err(too_big());
                    }
                    // The read stops one byte past the bound, so a file that grew is refused.
                    let mut raw = Vec::new();
                    std::fs::File::open(&path)
                        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut raw))
                        .map_err(|e| e.to_string())?;
                    if raw.len() > max {
                        return Err(too_big());
                    }
                    let raw = kubiq_db::mssql::plan::xml::decode(&raw);
                    let raw = if kubiq_db::pg::plan::doc::is_plan_doc(&name) {
                        let doc = kubiq_db::pg::plan::doc::read(&raw);
                        doc.plans.first().map(|p| p.raw.clone()).unwrap_or_default()
                    } else {
                        raw
                    };
                    let loaded = PlanJob {
                        raw: raw.clone(),
                        ..job
                    }
                    .run();
                    Ok((raw, loaded))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.db_plan_any_mut(&key, cx) {
                    match read {
                        Ok((raw, loaded)) => {
                            tab.raw = raw;
                            tab.apply(generation, loaded);
                        }
                        Err(e) => tab.apply(generation, Err(e)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Show another plan of a paste that holds several.
    pub fn db_plan_pick(&mut self, key: &str, index: usize, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        // the loop's agent loses the plan here: it hears that before the plan's id goes
        let tell = tab
            .pick_drops_agents(index)
            .then(|| tab.end_loop("the user opened another statement of the batch"))
            .flatten();
        let job = tab.pick_job(index);
        if let Some((agent, text)) = tell {
            self.db_plan_tell(project, agent, text);
        }
        if let Some((generation, job)) = job {
            self.db_plan_spawn(key.to_string(), generation, job, cx);
        }
        cx.notify();
    }

    /// A plan tab's toggle or option, flipped.
    pub fn db_plan_toggle(&mut self, key: &str, flip: fn(&mut DbPlanTab), cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            flip(tab);
        }
        cx.notify();
    }

    /// "Save plan…": the plan as a `*.pgplan.md` document in an untitled tab, and the Save as
    /// question seeded with `plans/<title>.pgplan.md`. The host makes the folder. The tab's
    /// Redact option replaces the literals first.
    pub fn db_plan_save(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.db(cx) else {
            return;
        };
        let Some(tab) = db.plan_tab(key) else {
            return;
        };
        let name = tab
            .conn
            .and_then(|c| db.connection(c))
            .map(|c| c.config.name.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let text = tab.document(name, now);
        let file = tab.file_name();
        self.db_plan_save_as(&file, text, window, cx);
    }

    /// "Export…": the raw plan alone, verbatim, as `.json`, `.xml`, `.yaml` or `.txt`.
    pub fn db_plan_export(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        let (file, text) = tab.export();
        self.db_plan_save_as(&file, text, window, cx);
    }

    /// An untitled tab named `file` over `text`, and the Save as question in `plans/`.
    fn db_plan_save_as(
        &mut self,
        file: &str,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.open_untitled_named(file, text, cx) else {
            return;
        };
        let key = crate::state::editor::tab_key(&path, crate::state::editor::Subject::File);
        self.open_file_dialog(
            FileDialog::SaveAs { key },
            &format!("plans/{path}"),
            window,
            cx,
        );
    }

    /// "Ask agent" on a SQL tab's plan summary: the plan opens in the analyzer, and its send
    /// panel asks about the whole plan.
    pub fn db_sql_ask_agent(
        &mut self,
        session: DbSessionId,
        result: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = self.db_sql_open_analyzer(session, result, cx) {
            self.db_plan_ask(&key, AskAbout::Plan, window, cx);
        }
    }

    /// "Open in analyzer" on a SQL tab's plan result: a plan tab over that plan, on the SQL tab's
    /// connection, database and read-only lock. The new tab's key.
    pub fn db_sql_open_analyzer(
        &mut self,
        session: DbSessionId,
        result: usize,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let project = self.project(cx)?;
        let open = self.projects.get_mut(&project)?;
        let conn = open.db.sql_by_session(session).map(|tab| tab.conn)?;
        let locked = open.db.is_read_only(conn);
        let tab = open.db.sql_by_session(session)?;
        let Some(ResultBody::Plan(state)) = tab.results.get(result).map(|r| &r.body) else {
            return None;
        };
        let mut plan = DbPlanTab::new(
            Some(conn),
            tab.database.clone(),
            state.sql.clone(),
            state.plan.raw.clone(),
        );
        plan.read_only = tab.effective_read_only(locked);
        plan.source = Some(session);
        plan.dialect = conn_dialect(&open.db, conn);
        plan.version = conn_version(&open.db, conn);
        let key = plan.key.clone();
        open.db.plans.push(plan);
        self.db_plan_probe(project, &key);
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::DbPlan(key.clone())));
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbPlan(key.clone())));
        cx.notify();
        Some(key)
    }

    /// Ask the server whether HypoPG is in the plan's database, once, on the tab's own session
    /// and read-only. The answer decides whether **Try** is offered.
    pub(super) fn db_plan_probe(&mut self, project: ProjectId, key: &str) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        else {
            return;
        };
        // only on a connected PostgreSQL connection: the version says it is one
        let Some(conn) = tab
            .conn
            .filter(|_| tab.version.is_some() && tab.dialect == Dialect::Postgres)
        else {
            return;
        };
        if tab.hypopg.is_some() || tab.probe.is_some() {
            return;
        }
        let request = DbQueryRequest {
            conn,
            session: tab.session,
            database: tab.database.clone(),
            statements: vec![hypo::PROBE.into()],
            run: DbRun::Query,
            opts: DbRunOptions {
                read_only: true,
                timeout_ms: Some(10_000),
                row_limit: Some(1),
            },
        };
        let query = self.run_db_query(project, request);
        if let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        {
            tab.probe = Some(query);
        }
    }

    /// **Try** (§12.3): the plan of the tab's statement with `index` as a hypothetical index
    /// (HypoPG), shown in Compare against the plan on screen. Nothing is built, and the plan on
    /// screen stays. Read-only whatever the tab's lock says.
    pub fn db_plan_try(&mut self, key: &str, index: String, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        else {
            return;
        };
        if !tab.can_try() {
            return;
        }
        let Some(conn) = tab.conn else {
            return;
        };
        let index = match hypo::check_index(&index) {
            Ok(index) => index,
            Err(e) => {
                tab.error = Some(format!("Try failed: {e}"));
                cx.notify();
                return;
            }
        };
        let request = DbQueryRequest {
            conn,
            session: tab.session,
            database: tab.database.clone(),
            statements: vec![tab.sql.clone()],
            run: DbRun::WhatIf {
                index: index.clone(),
                buffers: tab.buffers,
                generic_plan: tab.generic_plan && tab.gates().generic_plan,
            },
            opts: DbRunOptions {
                read_only: true,
                timeout_ms: None,
                row_limit: None,
            },
        };
        tab.error = None;
        let query = self.run_db_query(project, request);
        if let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        {
            tab.trying = Some((query, index));
        }
        cx.notify();
    }

    /// The what-if plan arrived: compare it with the plan on screen, off the window's thread.
    fn db_plan_what_if(&mut self, key: String, index: String, raw: String, cx: &mut Context<Self>) {
        let Some(current) = self
            .db_plan_any_mut(&key, cx)
            .and_then(|tab| tab.analysis.clone())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let compared = cx
                .background_spawn(async move {
                    kubiq_db::pg::plan::analyze(&raw)
                        .map(|after| kubiq_db::pg::plan::compare::compare(&current, &after))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(tab) = this.db_plan_any_mut(&key, cx) {
                    match compared {
                        Ok(c) => {
                            tab.compare = Some((
                                c,
                                ["Current".to_string(), "Hypothetical index".to_string()],
                            ));
                            tab.what_if = Some(index);
                            tab.view = PlanView::Compare;
                        }
                        Err(e) => tab.error = Some(format!("Try failed: {e}")),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Re-explain on the tab's connection and database, with its toggles. An analyze of a
    /// statement that is not read-only asks first.
    pub fn db_plan_reexplain(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.db_plan_read_lock(project, key);
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        if tab.is_running() || tab.conn.is_none() {
            return;
        }
        if tab.analyze && !tab.read_only {
            let check = kubiq_db::pg::plan::classify(&tab.sql, tab.dialect);
            if check.needs_confirm() {
                tab.confirm = Some(check);
                cx.notify();
                return;
            }
        }
        self.db_plan_send(project, key, cx);
    }

    /// Stop the plan or the **Try** that runs. Its error reply clears it.
    pub fn db_plan_stop(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        let (session, Some(query)) = (tab.session, tab.running()) else {
            return;
        };
        self.cancel_db_query(project, session, query);
    }

    /// The answer to the analyze confirm.
    pub fn db_plan_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        if tab.confirm.take().is_some() && yes {
            self.db_plan_read_lock(project, key);
            self.db_plan_send_with(project, key, true, cx);
        }
        cx.notify();
    }

    /// Read the lock a Re-explain runs under again: the source SQL tab's lock, else the
    /// connection's. The SQL tab can have changed it since the plan tab opened.
    fn db_plan_read_lock(&mut self, project: ProjectId, key: &str) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some((Some(conn), source)) = open.db.plan_tab(key).map(|tab| (tab.conn, tab.source))
        else {
            return;
        };
        let locked = open.db.is_read_only(conn);
        let from_sql = source
            .and_then(|s| open.db.sql_by_session(s))
            .map(|sql| sql.effective_read_only(locked));
        let version = conn_version(&open.db, conn);
        if let Some(tab) = open.db.plan_tab_mut(key) {
            tab.read_only = from_sql.unwrap_or(locked || tab.read_only);
            tab.version = version.or(tab.version);
        }
    }

    fn db_plan_send(&mut self, project: ProjectId, key: &str, cx: &mut Context<Self>) {
        self.db_plan_send_with(project, key, false, cx);
    }

    /// `confirmed`: the user said yes to an analyze that may write.
    fn db_plan_send_with(
        &mut self,
        project: ProjectId,
        key: &str,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        else {
            return;
        };
        let Some(conn) = tab.conn else {
            return;
        };
        if tab.sql_redacted && tab.dialect != Dialect::Postgres {
            tab.confirm = None;
            tab.error =
                Some("The literals of this statement are redacted, so it cannot run again.".into());
            // the loop's Re-explain stops here: the agent hears that
            let ran = tab.applying.as_ref().is_some_and(|a| a.ran);
            let tell = ran
                .then(|| tab.end_loop("the plan's statement is redacted and cannot run again"))
                .flatten();
            if let Some((agent, text)) = tell {
                self.db_plan_tell(project, agent, text);
            }
            cx.notify();
            return;
        }
        let request = DbQueryRequest {
            conn,
            session: tab.session,
            database: tab.database.clone(),
            statements: vec![tab.sql.clone()],
            run: DbRun::Explain {
                analyze: tab.analyze,
                buffers: tab.buffers,
                confirmed,
                generic_plan: tab.generic_plan,
                memory: tab.memory,
                serialize: tab.serialize,
                timing_off: !tab.timing,
            },
            opts: DbRunOptions {
                read_only: tab.read_only,
                timeout_ms: None,
                row_limit: None,
            },
        };
        tab.confirm = None;
        tab.error = None;
        let query = self.run_db_query(project, request);
        if let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        {
            tab.query = Some(query);
        }
        cx.notify();
    }

    /// A `DbQueryResult` on a plan tab's session: the new plan, or why there is none.
    pub(super) fn on_db_plan_result(
        &mut self,
        project: ProjectId,
        reply: DbQueryReply,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.projects.get_mut(&project).and_then(|open| {
            open.db
                .plans
                .iter_mut()
                .find(|t| t.session == reply.session)
        }) else {
            return;
        };
        // the HypoPG probe: one row when the extension is there. A failure leaves it unknown.
        if tab.probe == Some(reply.query) {
            tab.probe = None;
            if let Ok(outcome) = &reply.result
                && let DbOutcome::Rows(rows) = &**outcome
            {
                tab.hypopg = Some(!rows.rows.is_empty());
            }
            cx.notify();
            return;
        }
        // a Try: the what-if plan goes to Compare, the plan on screen stays
        if let Some((query, index)) = tab.trying.clone()
            && query == reply.query
        {
            tab.trying = None;
            match reply.result.map(|outcome| *outcome) {
                Ok(DbOutcome::Plan(plan)) => {
                    let key = tab.key.clone();
                    self.db_plan_what_if(key, index, plan.raw, cx);
                }
                Ok(_) => tab.error = Some("Try failed: no plan in the answer".into()),
                Err(failure) => {
                    if failure.message.contains(hypo::NOT_INSTALLED) {
                        tab.hypopg = Some(false);
                    }
                    tab.error = Some(format!("Try failed: {}", failure.message));
                }
            }
            cx.notify();
            return;
        }
        if tab.query != Some(reply.query) {
            return;
        }
        tab.query = None;
        let mut tell = None;
        match reply.result.map(|outcome| *outcome) {
            // read off the window's thread, and compared with the plan it replaces
            Ok(DbOutcome::Plan(plan)) => {
                let before = match tab.analysis.clone() {
                    Some(old) => Before::Plan(Box::new(old)),
                    None => Before::None,
                };
                // the same statement of a SQL Server batch stays on screen, and is compared
                if tab.engine() != Engine::SqlServer {
                    tab.index = 0;
                }
                let key = tab.key.clone();
                let (generation, job) = tab.job(plan.raw, before);
                self.db_plan_spawn(key.clone(), generation, job, cx);
                self.db_plan_probe(project, &key);
            }
            Ok(_) => tab.error = Some("Re-explain failed: no plan in the answer".into()),
            // an analyze inside an open read-write transaction: nothing ran, the confirm asks
            Err(failure) if failure.kind == kubiq_proto::db::DbFailureKind::NeedsConfirm => {
                let check = kubiq_db::pg::plan::classify(&tab.sql, tab.dialect);
                tab.confirm = Some(check.in_transaction());
            }
            Err(failure) => {
                tab.error = Some(format!("Re-explain failed: {}", failure.message));
                // the loop's Re-explain failed: the agent hears that, not a delta
                if let (Some(applying), Some(plan)) = (tab.applying.take_if(|a| a.ran), tab.plan_id)
                {
                    let why = format!(
                        "the statement ran, but explaining it again failed: {}",
                        failure.message
                    );
                    tell = Some((applying.agent, loop_failed(&applying, plan, &why)));
                }
            }
        }
        if let Some((agent, text)) = tell {
            self.db_plan_tell(project, agent, text);
        }
        cx.notify();
    }

    /// Send `text` to an agent of the project as a prompt, queued while its turn runs. Nothing
    /// when there is no agent or it is gone.
    fn db_plan_tell(&mut self, project: ProjectId, agent: Option<AgentId>, text: String) {
        let Some(agent) = agent else {
            return;
        };
        let Some(conversation) = self
            .projects
            .get(&project)
            .and_then(|open| open.conversations.get(&agent))
        else {
            return;
        };
        if self.holds_prompts(conversation) {
            if let Some(conversation) = self
                .projects
                .get_mut(&project)
                .and_then(|open| open.conversations.get_mut(&agent))
            {
                conversation.enqueue(text);
            }
        } else {
            self.send_prompt(agent, text);
        }
    }

    /// A plan read landed: when it is the loop's Re-explain, the new plan goes to the host under
    /// the plan's id and the delta goes to the agent (§12.3).
    fn db_plan_loop_report(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self
            .projects
            .iter()
            .find_map(|(id, open)| open.db.plan_tab(key).map(|_| *id))
        else {
            return;
        };
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plan_tab_mut(key))
        else {
            return;
        };
        if tab.reading.is_some() || !tab.applying.as_ref().is_some_and(|a| a.ran) {
            return;
        }
        let (Some(applying), Some(plan)) = (tab.applying.take(), tab.plan_id) else {
            return;
        };
        let text = match &tab.compare {
            Some((c, _)) => loop_report(&applying, plan, c),
            None => loop_failed(&applying, plan, "the plan could not be compared"),
        };
        if tab.raw.len() <= kubiq_proto::db::MAX_SHARED_PLAN {
            let shared = tab.shared(plan);
            self.bus.send(Message::DbPlanPublish {
                project_id: project,
                plan: Box::new(shared),
            });
        }
        self.db_plan_tell(project, applying.agent, text);
        cx.notify();
    }

    /// A SQL tab's run ended: when it is the run of an applied proposal (§12.3), the plan tab
    /// explains again on success, and reports the failure otherwise. `error` is the failure.
    pub(super) fn db_plan_applied_ran(
        &mut self,
        project: ProjectId,
        session: DbSessionId,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(tab) = open.db.plans.iter_mut().find(|t| {
            t.applying
                .as_ref()
                .is_some_and(|a| a.session == session && !a.ran)
        }) else {
            return;
        };
        let key = tab.key.clone();
        match error {
            Some(e) => {
                let (Some(applying), Some(plan)) = (tab.applying.take(), tab.plan_id) else {
                    return;
                };
                let text = loop_failed(&applying, plan, &e);
                self.db_plan_tell(project, applying.agent, text);
            }
            None => {
                if let Some(a) = tab.applying.as_mut() {
                    a.ran = true;
                }
                // an analyze that asks first keeps the loop waiting on the confirm
                self.db_plan_reexplain(&key, cx);
            }
        }
        cx.notify();
    }

    pub fn db_plan_set_view(&mut self, key: &str, view: PlanView, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.view = view;
        }
        cx.notify();
    }

    pub fn db_plan_toggle_analyze(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.analyze = !tab.analyze;
        }
        cx.notify();
    }

    pub fn db_plan_toggle_buffers(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.buffers = !tab.buffers;
        }
        cx.notify();
    }

    /// Select a node and show its detail.
    pub fn db_plan_select(&mut self, key: &str, node: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.selected = node;
            tab.detail = true;
        }
        cx.notify();
    }

    pub fn db_plan_step(&mut self, key: &str, step: Step, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.step(step);
        }
        cx.notify();
    }

    /// Enter: open the node detail, or close it when it is open.
    pub fn db_plan_toggle_detail(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.detail = !tab.detail;
        }
        cx.notify();
    }

    /// Ask agent (§12.2), from the toolbar, a node's context menu or a finding. The agent bound
    /// to the plan gets the prompt at once (queued while its turn runs). Else the send panel opens
    /// on the tab: it says the plan goes to the agent's provider, lists the running agents, and
    /// offers a new agent. A plan on a connection closed to agents sends nothing: the panel opens
    /// the connection's settings instead.
    pub fn db_plan_ask(
        &mut self,
        key: &str,
        about: AskAbout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let targets: Vec<(AgentId, String)> = self
            .projects
            .get(&project)
            .map(|open| {
                open.agents
                    .live_agents(&open.work)
                    .into_iter()
                    .map(|a| (a.id, a.title_or_handle().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let conn = self.db(cx).and_then(|db| {
            let id = db.plan_tab(key).and_then(|t| t.conn)?;
            let c = db.connection(id)?;
            Some((
                id,
                c.config.name.clone(),
                c.agent.access != kubiq_proto::db::DbAgentAccess::None,
            ))
        });
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        tab.menu = None;
        if tab.analysis.is_none() {
            return;
        }
        if tab.raw.len() > kubiq_proto::db::MAX_SHARED_PLAN {
            tab.error = Some("This plan is too large to send to an agent.".into());
            cx.notify();
            return;
        }
        let bound = tab.agent.filter(|a| targets.iter().any(|(id, _)| id == a));
        match bound {
            Some(agent) => self.db_plan_send_ask(key, about, Some(agent), window, cx),
            None => {
                let pick = targets.first().map(|(id, _)| *id);
                tab.ask = Some(AskDialog {
                    about,
                    targets,
                    pick,
                    conn,
                });
                cx.notify();
            }
        }
    }

    /// The send panel's pick: a running agent, or `None` for a new agent.
    pub fn db_plan_ask_pick(&mut self, key: &str, pick: Option<AgentId>, cx: &mut Context<Self>) {
        if let Some(ask) = self.db_plan_mut(key, cx).and_then(|t| t.ask.as_mut()) {
            ask.pick = pick;
        }
        cx.notify();
    }

    pub fn db_plan_ask_cancel(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            tab.ask = None;
        }
        cx.notify();
    }

    /// The send panel's "Open connection settings": the connection's form, where its Agents
    /// section gives access. Nothing is granted here.
    pub fn db_plan_ask_access(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        let conn = tab.ask.take().and_then(|a| a.conn).map(|(id, _, _)| id);
        if let Some(conn) = conn {
            self.open_db_conn_form(Some(conn), window, cx);
        }
        cx.notify();
    }

    /// The send panel's Send.
    pub fn db_plan_ask_send(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.db_plan_mut(key, cx).and_then(|t| t.ask.take()) else {
            return;
        };
        if ask.no_access() {
            return;
        }
        self.db_plan_send_ask(key, ask.about, ask.pick, window, cx);
    }

    /// The plan goes to the host for the agents' plan tools, redacted when Redact literals is on,
    /// and a short prompt with its link goes to `agent`. With no agent the new-agent dialog opens
    /// with the prompt and the SQL read server ticked. The first agent that reads the plan binds
    /// it.
    fn db_plan_send_ask(
        &mut self,
        key: &str,
        about: AskAbout,
        agent: Option<AgentId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        let id = *tab.plan_id.get_or_insert_with(DbPlanId::generate);
        let shared = tab.shared(id);
        let prompt = tab.ask_prompt(project, id, about);
        self.bus.send(Message::DbPlanPublish {
            project_id: project,
            plan: Box::new(shared),
        });
        if agent.is_some() {
            self.db_plan_tell(project, agent, prompt);
            cx.notify();
            return;
        }
        self.open_new_agent(
            NewAgentOpen {
                tags: None,
                autostart: false,
                initial_prompt: Some(prompt),
                mcps: vec!["kubiq-sql-read".into()],
            },
            window,
            cx,
        );
    }

    /// A node's context menu, opened where the pointer went down; `None` closes it.
    pub fn db_plan_menu(
        &mut self,
        key: &str,
        menu: Option<(usize, (f32, f32))>,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_plan_mut(key, cx) {
            if let Some((node, _)) = menu {
                tab.selected = node;
            }
            tab.menu = menu;
        }
        cx.notify();
    }

    /// An agent showed, annotated or proposed on a plan (`DbPlanAgent`). The plan's tab takes
    /// what the agent left. A plan with no tab here opens one, read off the window's thread. The
    /// tab is revealed only when `reveal` says so, and never takes focus.
    pub(super) fn on_db_plan_agent(
        &mut self,
        project: ProjectId,
        state: DbPlanAgentState,
        reveal: bool,
        node: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self.project(cx) == Some(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let id = state.plan.id;
        let key = match open.db.plans.iter_mut().find(|t| t.plan_id == Some(id)) {
            Some(tab) => {
                tab.adopt(&state);
                if let Some(n) = node {
                    tab.selected = n as usize;
                    tab.detail = true;
                }
                tab.key.clone()
            }
            // A plan the user closed opens again only on `show_plan`. A message with no plan text
            // (the host sends it once) cannot open one.
            None if (!reveal && open.db.dismissed_plans.contains(&id))
                || state.plan.raw.is_empty() =>
            {
                return;
            }
            None => {
                open.db.dismissed_plans.remove(&id);
                let p = &state.plan;
                let mut tab = DbPlanTab::empty(p.conn, p.database.clone(), p.sql.clone());
                tab.title = format!("Plan · {}", p.title);
                tab.redact = p.redacted;
                tab.sql_redacted = p.redacted;
                if let Some(c) = p.conn {
                    tab.dialect = conn_dialect(&open.db, c);
                }
                tab.version = p.conn.and_then(|c| conn_version(&open.db, c));
                tab.read_only = p.conn.is_none_or(|c| open.db.is_read_only(c));
                tab.adopt(&state);
                let key = tab.key.clone();
                let (generation, mut job) = tab.job(p.raw.clone(), Before::None);
                if let Some(n) = node {
                    tab.selected = n as usize;
                    job.keep_place = true;
                }
                open.db.plans.push(tab);
                self.db_plan_spawn(key.clone(), generation, job, cx);
                self.db_plan_probe(project, &key);
                key
            }
        };
        if on_screen {
            let kind = PanelKind::DbPlan(key);
            if !self.panels.contains_key(&kind) {
                self.pending_panels.push(PanelEdit::Open(kind.clone()));
            }
            if reveal {
                self.pending_panels.push(PanelEdit::Reveal(kind));
            }
        }
        cx.notify();
    }

    /// A proposal card's Apply or Dismiss. Apply opens the SQL in a SQL tab on the plan's
    /// connection, where the user runs it under the tab's own lock and write confirm. It needs
    /// the connection: a plan without one offers Dismiss only. Either way the host drops the card
    /// and tells the agent that proposed it. After Apply the loop (§12.3) waits for that SQL tab's
    /// next run ([`Self::db_plan_applied_ran`]).
    pub fn db_plan_proposal(
        &mut self,
        key: &str,
        proposal: u32,
        apply: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        let Some(plan) = tab.plan_id else {
            return;
        };
        if apply && tab.conn.is_none() {
            return;
        }
        let Some(at) = tab.proposals.iter().position(|p| p.id == proposal) else {
            return;
        };
        let card = tab.proposals.remove(at);
        let (conn, database) = (tab.conn, tab.database.clone());
        let agent = card.agent_id.or(tab.agent);
        self.bus.send(Message::DbPlanProposalDone {
            project_id: project,
            plan,
            proposal,
            applied: apply,
        });
        if apply && let Some(conn) = conn {
            let session = self.open_db_sql_text(conn, database, card.sql.clone(), cx);
            if let (Some(session), Some(tab)) = (session, self.db_plan_mut(key, cx)) {
                tab.applying = Some(Applying {
                    proposal,
                    kind: card.kind.label(),
                    sql: card.sql,
                    agent,
                    session,
                    ran: false,
                });
            }
        }
        cx.notify();
    }

    /// Close the plan tabs of one connection.
    pub(super) fn close_db_plans_of(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let gone: Vec<(String, DbSessionId)> = open
            .db
            .plans
            .iter()
            .filter(|tab| tab.conn == Some(conn))
            .map(|tab| (tab.key.clone(), tab.session))
            .collect();
        open.db.plans.retain(|tab| tab.conn != Some(conn));
        for (key, session) in gone {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbPlan(key)));
            self.close_db_session(project, session);
        }
    }
}
