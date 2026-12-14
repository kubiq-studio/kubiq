//! The Activity panel's handlers (PostgreSQL advanced mode): opening it, the poll, the rounds
//! arriving, the toolbar, the selection, Cancel and Terminate, and Ask agent.
//!
//! **The poll is the panel's own.** Each panel starts one loop when its widgets are built. The
//! loop ticks every [`TICK`] and sends `DbActivity` only when [`DbActivityTab::due`] says so: the
//! panel was drawn since its last request, it is not paused, nothing is in flight and its
//! interval passed. The loop ends when the panel is gone.

use std::time::{Duration, Instant};

use super::*;
use crate::state::db::activity::{ActivityMenu, ActivityView, INTERVALS};
use crate::state::db::tree::AdminPanel;
use crate::state::db::{DbActivityTab, db_activity_from_key, db_activity_key};
use crate::state::new_agent::NewAgentOpen;
use crate::state::settings::Status;
use crate::ui::db::activity::ActivityWidgets;
use gpui::{App, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::pg::activity::PgActivity;
use kubiq_proto::db::DbConnState;

/// How often the poll loop looks at its panel.
const TICK: Duration = Duration::from_millis(500);

impl AppState {
    pub(crate) fn db_activity_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbActivityTab> {
        self.db_mut(cx)?.activity_tab_mut(key)
    }

    /// The panel `key` in whichever project holds it, with that project.
    fn db_activity_anywhere(&mut self, key: &str) -> Option<(ProjectId, &mut DbActivityTab)> {
        self.projects
            .iter_mut()
            .find_map(|(id, open)| open.db.activity_tab_mut(key).map(|tab| (*id, tab)))
    }

    /// Open a connection's Activity panel, or bring forward the one already open.
    pub fn open_db_activity(&mut self, conn: DbConnId, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_activity_key(conn);
        if db.activity_tab(&key).is_none() {
            db.activity.push(DbActivityTab::new(conn));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::DbActivity(key.clone())));
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbActivity(key)));
        cx.notify();
    }

    /// One tick of a panel's poll. Answers whether the panel still exists.
    fn db_activity_tick(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let now = Instant::now();
        let Some((project, tab)) = self.db_activity_anywhere(key) else {
            return false;
        };
        let held = (tab.request, tab.signal_request);
        tab.expire(now);
        if held != (tab.request, tab.signal_request) {
            cx.notify();
        }
        if !tab.due(now) {
            return true;
        }
        let request = DbQueryId::generate();
        let (conn, database) = (tab.conn, tab.database.clone());
        tab.asked(request, now);
        self.bus.send(Message::DbActivity {
            project_id: project,
            conn,
            request,
            database,
        });
        cx.notify();
        true
    }

    fn start_db_activity_poll(&mut self, key: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
            loop {
                let alive = this.update(cx, |this, cx| this.db_activity_tick(&key, cx));
                if !matches!(alive, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        })
        .detach();
    }

    /// A `DbActivityResult`. The explorer's Activity row shows the session count.
    pub(super) fn on_db_activity_result(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        request: DbQueryId,
        result: Result<Box<PgActivity>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let count = result.as_ref().ok().map(|a| a.sessions.len());
        let Some(tab) = open.db.activity_tab_mut(&db_activity_key(conn)) else {
            return;
        };
        if !tab.accept(request, result) {
            return;
        }
        if let Some(count) = count {
            open.db
                .tree
                .set_admin_count(conn, AdminPanel::Activity, count);
        }
        cx.notify();
    }

    /// A `DbConnectionState`: a connection that went down answers nothing still in flight, so
    /// its Activity panel stops waiting.
    pub(super) fn on_db_activity_conn_state(&mut self, project: ProjectId, conn: DbConnId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let why = match open.db.state_of(conn) {
            DbConnState::Idle => None,
            DbConnState::NeedsPassword => Some("The connection needs its password.".to_string()),
            DbConnState::Failed(failure) => {
                Some(crate::state::db::table::describe_failure(failure))
            }
            DbConnState::Connecting | DbConnState::Connected { .. } => return,
        };
        if let Some(tab) = open.db.activity_tab_mut(&db_activity_key(conn)) {
            tab.connection_lost(why);
        }
    }

    /// A `DbBackendSignaled`: say how it went, and read the activity again.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_db_backend_signaled(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        request: DbQueryId,
        pid: i32,
        terminate: bool,
        result: Result<bool, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let key = db_activity_key(conn);
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.activity_tab_mut(&key))
        else {
            return;
        };
        if tab.signal_request != Some(request) {
            return;
        }
        tab.signal_request = None;
        tab.asked_at = None;
        tab.mark_drawn();
        let verb = if terminate { "Terminate" } else { "Cancel" };
        match result {
            Ok(true) if terminate => {
                self.toast(Status::Ok, &format!("Ended the session of pid {pid}."), cx)
            }
            Ok(true) => self.toast(
                Status::Ok,
                &format!("Cancelled the query of pid {pid}."),
                cx,
            ),
            Ok(false) => self.toast(
                Status::Warning,
                &format!("{verb} pid {pid}: no such session."),
                cx,
            ),
            Err(failure) => self.toast(
                Status::Error,
                &format!(
                    "{verb} pid {pid} failed: {}",
                    crate::state::db::table::describe_failure(&failure)
                ),
                cx,
            ),
        }
        cx.notify();
    }

    // ── Gestures ────────────────────────────────────────────────────

    pub(crate) fn db_activity_set_view(
        &mut self,
        key: &str,
        view: ActivityView,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.view = view;
            cx.notify();
        }
    }

    pub(crate) fn db_activity_toggle_idle(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.hide_idle = !tab.hide_idle;
            cx.notify();
        }
    }

    pub(crate) fn db_activity_toggle_pause(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.paused = !tab.paused;
            cx.notify();
        }
    }

    /// Read again now, whatever the interval says.
    pub(crate) fn db_activity_refresh(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.asked_at = None;
            tab.mark_drawn();
        }
        self.db_activity_tick(key, cx);
    }

    /// Open a toolbar choice list. A trigger opens, never toggles.
    pub(crate) fn db_activity_open_menu(
        &mut self,
        key: &str,
        menu: ActivityMenu,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.menu = Some(menu);
            cx.notify();
        }
    }

    pub(crate) fn db_activity_close_menu(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.menu = None;
            cx.notify();
        }
    }

    /// The database choice: 0 is every database, then the databases in the order listed.
    pub(crate) fn db_activity_pick_database(
        &mut self,
        key: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.db_activity_mut(key, cx) else {
            return;
        };
        tab.menu = None;
        let database = match index {
            0 => None,
            n => tab
                .activity
                .as_ref()
                .and_then(|a| a.databases.get(n - 1).cloned()),
        };
        tab.set_database(database);
        self.db_activity_refresh(key, cx);
    }

    pub(crate) fn db_activity_pick_interval(
        &mut self,
        key: &str,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_activity_mut(key, cx) {
            tab.menu = None;
            tab.interval = INTERVALS.get(index).copied().unwrap_or(INTERVALS[1]);
            cx.notify();
        }
    }

    /// Select a session. A pid the filters hide clears them, so it shows. A pid the round does not
    /// list (a prepared transaction, a session of another database) changes nothing.
    pub(crate) fn db_activity_select(
        &mut self,
        key: &str,
        pid: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.db_activity_mut(key, cx) else {
            return;
        };
        if tab.session(pid).is_none() {
            let text = match pid {
                0 => "A prepared transaction holds this lock. It has no session.".to_string(),
                _ => format!("pid {pid} is not a listed session."),
            };
            self.toast(Status::Warning, &text, cx);
            return;
        }
        tab.selected = Some(pid);
        tab.view = ActivityView::Sessions;
        let mut clear = None;
        if !tab.visible_sessions().iter().any(|s| s.pid == pid) {
            tab.hide_idle = false;
            tab.filter.clear();
            clear = ActivityWidgets::of(tab).map(|w| w.filter.clone());
        }
        if let Some(filter) = clear {
            filter.update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    /// Cancel or Terminate on a row: raise the question naming the session.
    pub(crate) fn db_activity_ask_signal(
        &mut self,
        key: &str,
        pid: i32,
        terminate: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_activity_mut(key, cx)
            && tab.ask_signal(pid, terminate)
        {
            cx.notify();
        }
    }

    /// The answer to the Cancel or Terminate question.
    pub(crate) fn db_activity_confirm(&mut self, key: &str, yes: bool, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_activity_mut(key, cx) else {
            return;
        };
        let Some(ask) = tab.confirm.take() else {
            return;
        };
        if yes && !tab.still_listed(&ask) {
            // A round arrived while the question was open, and the session is gone.
            self.toast(
                Status::Warning,
                &format!(
                    "pid {} has ended or now names another session. Nothing was signalled.",
                    ask.pid
                ),
                cx,
            );
        } else if yes {
            let request = DbQueryId::generate();
            tab.signalled(request, Instant::now());
            let conn = tab.conn;
            self.bus.send(Message::DbSignalBackend {
                project_id: project,
                conn,
                request,
                pid: ask.pid,
                terminate: ask.terminate,
                backend_start: ask.backend_start,
                database: Some(ask.database).filter(|d| !d.is_empty()),
            });
        }
        cx.notify();
    }

    /// Ask agent: open the new-agent dialog with a prompt about the selected session, the SQL
    /// read server ticked.
    pub(crate) fn db_activity_ask_agent(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(db) = self.db(cx) else {
            return;
        };
        let Some(tab) = db.activity_tab(key) else {
            return;
        };
        let name = db
            .connection(tab.conn)
            .map(|c| c.config.name.clone())
            .unwrap_or_default();
        let Some(prompt) = tab.agent_prompt(&name) else {
            return;
        };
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

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build the filter field of each new panel, start its poll, and give a restored panel its
    /// state once the connection list is known.
    pub(super) fn build_db_activity_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.restore_db_activity(project);
        let Some(db) = self.projects.get(&project).map(|open| &open.db) else {
            return;
        };
        let unbuilt: Vec<String> = db
            .activity
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        for key in unbuilt {
            let filter = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Filter pid, user, query\u{2026}")
            });
            let tab_key = key.clone();
            let subscription = cx.subscribe_in(
                &filter,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        if let Some(tab) = this.db_activity_mut(&tab_key, cx) {
                            tab.filter = text;
                            cx.notify();
                        }
                    }
                },
            );
            if let Some(tab) = self.db_activity_mut(&key, cx) {
                tab.widgets = Some(Box::new(ActivityWidgets {
                    filter,
                    _subscriptions: vec![subscription],
                }));
            }
            self.start_db_activity_poll(key, cx);
        }
    }

    /// A saved layout names Activity panels this process has no state for: give each its state
    /// once the connection list is known.
    fn restore_db_activity(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.db.loaded {
            return;
        }
        let restored: Vec<DbConnId> = self
            .panels
            .keys()
            .filter_map(|kind| match kind {
                PanelKind::DbActivity(key) if open.db.activity_tab(key).is_none() => {
                    db_activity_from_key(key)
                }
                _ => None,
            })
            .filter(|conn| {
                open.db
                    .connection(*conn)
                    .is_some_and(|c| c.serves(kubiq_proto::db::AdminFeature::Activity))
            })
            .collect();
        if let Some(open) = self.projects.get_mut(&project) {
            for conn in restored {
                open.db.activity.push(DbActivityTab::new(conn));
            }
        }
    }
}
