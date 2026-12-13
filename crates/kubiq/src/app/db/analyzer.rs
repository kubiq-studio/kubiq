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

use gpui::Window;
use gpui_component::input::TextareaState;

use super::*;
use crate::state::db::analyzer::{
    AnalyzeDialog, Before, DbPlanTab, PlanJob, PlanView, Step, plan_docs,
};
use kubiq_db::pg::version::PgVersion;
use kubiq_proto::db::DbConnState;

/// A connection's server version, while it is connected.
fn conn_version(db: &DbState, conn: DbConnId) -> Option<PgVersion> {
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
            plan.version = conn_version(db, c);
        }
        if sql.trim().is_empty() {
            plan.title = "Plan · pasted".into();
        }
        if raw.trim().is_empty() {
            plan.error = Some("The plan field is empty.".into());
        }
        self.db_plan_open(plan, raw, cx);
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
                    let raw = String::from_utf8_lossy(&raw).into_owned();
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
        let job = self
            .db_plan_mut(key, cx)
            .and_then(|tab| tab.pick_job(index));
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
        let file = kubiq_db::pg::plan::doc::file_name(tab.short_title());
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
            Some(conn),
            tab.database.clone(),
            state.sql.clone(),
            state.plan.raw.clone(),
        );
        plan.read_only = tab.effective_read_only(locked);
        plan.source = Some(session);
        plan.version = conn_version(&open.db, conn);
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
        if tab.is_running() || tab.conn.is_none() {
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
        if tab.query != Some(reply.query) {
            return;
        }
        tab.query = None;
        match reply.result.map(|outcome| *outcome) {
            // read off the window's thread, and compared with the plan it replaces
            Ok(DbOutcome::Plan(plan)) => {
                let before = match tab.analysis.clone() {
                    Some(old) => Before::Plan(Box::new(old)),
                    None => Before::None,
                };
                tab.index = 0;
                let key = tab.key.clone();
                let (generation, job) = tab.job(plan.raw, before);
                self.db_plan_spawn(key, generation, job, cx);
            }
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

    /// Ask agent (§12.2): the plan goes to the host for the agents' plan tools, redacted when
    /// Redact literals is on, and a short prompt with its link goes to an agent. The agent bound
    /// to the plan gets it (queued while its turn runs). Else the new-agent dialog opens with the
    /// prompt and the SQL read server ticked, and the first agent that reads the plan binds it.
    pub fn db_plan_ask_agent(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_plan_mut(key, cx) else {
            return;
        };
        if tab.analysis.is_none() {
            return;
        }
        let id = *tab.plan_id.get_or_insert_with(DbPlanId::generate);
        let shared = tab.shared(id);
        let prompt = tab.ask_prompt(project, id);
        let bound = tab.agent;
        self.bus.send(Message::DbPlanPublish {
            project_id: project,
            plan: Box::new(shared),
        });
        if let Some(agent) = bound
            && let Some(open) = self.projects.get(&project)
            && let Some(conversation) = open.conversations.get(&agent)
        {
            if self.holds_prompts(conversation) {
                if let Some(conversation) = self
                    .projects
                    .get_mut(&project)
                    .and_then(|open| open.conversations.get_mut(&agent))
                {
                    conversation.enqueue(prompt);
                }
            } else {
                self.send_prompt(agent, prompt);
            }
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
            None => {
                let p = &state.plan;
                let mut tab = DbPlanTab::empty(p.conn, p.database.clone(), p.sql.clone());
                tab.title = format!("Plan · {}", p.title);
                tab.redact = p.redacted;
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
    /// connection, where the user runs it under the tab's own lock and write confirm. Either way
    /// the host drops the card and tells the agent.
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
        let Some(at) = tab.proposals.iter().position(|p| p.id == proposal) else {
            return;
        };
        let card = tab.proposals.remove(at);
        let (conn, database) = (tab.conn, tab.database.clone());
        self.bus.send(Message::DbPlanProposalDone {
            project_id: project,
            plan,
            proposal,
            applied: apply,
        });
        if apply && let Some(conn) = conn {
            self.open_db_sql_text(conn, database, card.sql, cx);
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
