//! The Settings panel's handlers (PostgreSQL advanced mode): opening it, the settings arriving,
//! the filter and the category folds. The panel is read-only.

use super::*;
use crate::state::db::pg_settings::{DbSettingsTab, db_settings_key};
use crate::state::db::tree::AdminPanel;
use crate::ui::db::pg_settings::SettingsWidgets;
use gpui::{App, Window};
use gpui_component::input::{InputEvent, InputState};
use kubiq_db::pg::PgSetting;

impl AppState {
    fn db_pg_settings_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbSettingsTab> {
        self.db_mut(cx)?.settings_tab_mut(key)
    }

    /// Open a connection's Settings panel, or bring forward the one already open.
    pub fn open_db_settings_panel(&mut self, conn: DbConnId, cx: &mut Context<Self>) {
        let Some(db) = self.db_mut(cx) else {
            return;
        };
        let key = db_settings_key(conn);
        if db.settings_tab(&key).is_none() {
            db.settings.push(DbSettingsTab::new(conn));
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::DbSettings(key.clone())));
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbSettings(key)));
        cx.notify();
    }

    /// Read the settings again: on open and on Refresh.
    pub(crate) fn db_pg_settings_reload(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.db_pg_settings_mut(key, cx) else {
            return;
        };
        let request = DbQueryId::generate();
        tab.request = Some(request);
        tab.requested = true;
        let conn = tab.conn;
        self.bus.send(Message::DbSettings {
            project_id: project,
            conn,
            request,
        });
        cx.notify();
    }

    /// A `DbSettingsResult`. The explorer's row shows the count.
    pub(super) fn on_db_settings_result(
        &mut self,
        project: ProjectId,
        conn: DbConnId,
        request: DbQueryId,
        result: Result<Vec<PgSetting>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let count = result.as_ref().ok().map(Vec::len);
        let Some(tab) = open.db.settings_tab_mut(&db_settings_key(conn)) else {
            return;
        };
        if !tab.accept(request, result) {
            return;
        }
        if let Some(count) = count {
            open.db
                .tree
                .set_admin_count(conn, AdminPanel::Settings, count);
        }
        cx.notify();
    }

    /// Fold a category shut, or open it again.
    pub(crate) fn db_pg_settings_fold(
        &mut self,
        key: &str,
        category: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = self.db_pg_settings_mut(key, cx) {
            tab.toggle_fold(category);
            cx.notify();
        }
    }

    /// Build the filter field of every Settings panel that has none, and ask for every list not
    /// asked yet. A restored panel got its state in `restore_db_admin_panels`.
    pub(super) fn build_db_settings_widgets(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(db) = self.projects.get(&project).map(|open| &open.db) else {
            return;
        };
        let unbuilt: Vec<String> = db
            .settings
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        let due: Vec<String> = db
            .settings
            .iter()
            .filter(|tab| !tab.requested && db.loaded && db.connection(tab.conn).is_some())
            .map(|tab| tab.key.clone())
            .collect();
        for key in unbuilt {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter settings…"));
            let tab_key = key.clone();
            let subscription = cx.subscribe_in(
                &filter,
                window,
                move |this, input, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        let text = input.read(cx).value().to_string();
                        if let Some(tab) = this.db_pg_settings_mut(&tab_key, cx) {
                            tab.filter = text;
                            cx.notify();
                        }
                    }
                },
            );
            if let Some(tab) = self.db_pg_settings_mut(&key, cx) {
                tab.widgets = Some(Box::new(SettingsWidgets {
                    filter,
                    _subscriptions: vec![subscription],
                }));
            }
        }
        for key in due {
            self.db_pg_settings_reload(&key, cx);
        }
    }
}
