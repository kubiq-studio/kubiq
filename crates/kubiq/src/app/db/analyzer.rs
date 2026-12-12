//! The plan analyzer tab's handlers (`PanelKind::DbPlan`): opening one from a SQL tab's plan,
//! Re-explain and its confirm, the reply, the toolbar toggles, the selection and the key walk, and
//! Ask agent.
//!
//! Re-explain is a `DbQuery` on the tab's own session with `DbRun::Explain`, so the host's explain
//! path (and its rollback of an analyze) is the SQL tab's. An analyze of a statement that is not
//! read-only asks first, with the class `kubiq_db::pg::plan::classify` gives.

use gpui::Window;

use super::*;
use crate::state::db::analyzer::{DbPlanTab, PlanView, Step};
use crate::state::db::sql::ResultBody;
use crate::state::new_agent::NewAgentOpen;
use kubiq_db::sql::Dialect;
use kubiq_proto::db::{DbOutcome, DbRun, DbRunOptions};

impl AppState {
    /// The plan tab a panel key names, looked up across every project the window holds, so the
    /// dock can ask for a tab's label without a context.
    pub fn db_plan_lookup(&self, key: &str) -> Option<&DbPlanTab> {
        self.projects.values().find_map(|open| open.db.plan_tab(key))
    }

    fn db_plan_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbPlanTab> {
        self.db_mut(cx)?.plan_tab_mut(key)
    }

    /// "Open in analyzer" on a SQL tab's plan result: a plan tab over that plan, on the SQL tab's
    /// connection, database and read-only lock.
    pub fn db_sql_open_analyzer(
        &mut self,
        session: DbSessionId,
        result: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(conn) = open.db.sql_by_session(session).map(|tab| tab.conn) else {
            return;
        };
        let locked = open.db.is_read_only(conn);
        let Some(tab) = open.db.sql_by_session(session) else {
            return;
        };
        let Some(ResultBody::Plan(state)) = tab.results.get(result).map(|r| &r.body) else {
            return;
        };
        let mut plan = DbPlanTab::new(
            conn,
            tab.database.clone(),
            state.sql.clone(),
            state.plan.raw.clone(),
        );
        plan.read_only = tab.effective_read_only(locked);
        plan.source = Some(session);
        let key = plan.key.clone();
        open.db.plans.push(plan);
        self.pending_panels
            .push(PanelEdit::Open(PanelKind::DbPlan(key.clone())));
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbPlan(key)));
        cx.notify();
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
        if tab.is_running() {
            return;
        }
        if tab.analyze && !tab.read_only {
            let check = kubiq_db::pg::plan::classify(&tab.sql, Dialect::Postgres);
            if check.needs_confirm() {
                tab.confirm = Some(check);
                cx.notify();
                return;
            }
        }
        self.db_plan_send(project, key, cx);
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
        let Some((conn, source)) = open.db.plan_tab(key).map(|tab| (tab.conn, tab.source)) else {
            return;
        };
        let locked = open.db.is_read_only(conn);
        let from_sql = source
            .and_then(|s| open.db.sql_by_session(s))
            .map(|sql| sql.effective_read_only(locked));
        if let Some(tab) = open.db.plan_tab_mut(key) {
            tab.read_only = from_sql.unwrap_or(locked || tab.read_only);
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
        let request = DbQueryRequest {
            conn: tab.conn,
            session: tab.session,
            database: tab.database.clone(),
            statements: vec![tab.sql.clone()],
            run: DbRun::Explain {
                analyze: tab.analyze,
                buffers: tab.buffers,
                confirmed,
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
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.plans.iter_mut().find(|t| t.session == reply.session))
        else {
            return;
        };
        if tab.query != Some(reply.query) {
            return;
        }
        tab.query = None;
        match reply.result.map(|outcome| *outcome) {
            Ok(DbOutcome::Plan(plan)) => tab.set_plan(plan.raw),
            Ok(_) => tab.error = Some("Re-explain failed: no plan in the answer".into()),
            // an analyze inside an open read-write transaction: nothing ran, the confirm asks
            Err(failure) if failure.kind == kubiq_proto::db::DbFailureKind::NeedsConfirm => {
                let check = kubiq_db::pg::plan::classify(&tab.sql, Dialect::Postgres);
                tab.confirm = Some(check.in_transaction());
            }
            Err(failure) => tab.error = Some(format!("Re-explain failed: {}", failure.message)),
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

    /// Ask agent: the new-agent dialog with the statement, the plan summary and the findings as
    /// its first prompt, and the SQL read server ticked.
    pub fn db_plan_ask_agent(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(db) = self.db(cx) else {
            return;
        };
        let Some(tab) = db.plan_tab(key) else {
            return;
        };
        let Some(analysis) = &tab.analysis else {
            return;
        };
        let name = db
            .connection(tab.conn)
            .map(|c| c.config.name.clone())
            .unwrap_or_default();
        let prompt = kubiq_db::pg::plan::brief(&tab.sql, &name, analysis);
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

    /// Close the plan tabs of one connection.
    pub(super) fn close_db_plans_of(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let gone: Vec<(String, DbSessionId)> = open
            .db
            .plans
            .iter()
            .filter(|tab| tab.conn == conn)
            .map(|tab| (tab.key.clone(), tab.session))
            .collect();
        open.db.plans.retain(|tab| tab.conn != conn);
        for (key, session) in gone {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::DbPlan(key)));
            self.close_db_session(project, session);
        }
    }
}
