//! A document tab's handlers: opening one, the query bar's Run, Load more and Stop, the column
//! sample, the selection, the lower pane's Edit, Insert, Save and Delete, Explain, and the four
//! replies.
//!
//! Every reply is looked up by session and checked against the request id the tab waits for
//! (`state::db::docs`), so a reply for a closed tab or an earlier run is dropped. The widgets are
//! built in [`AppState::build_db_docs_widgets`], from `render`, which also asks the first page of
//! a tab that has not asked yet and redraws the grid and the lower pane when their data changed.

use std::time::Duration;

use super::*;
use crate::state::db::docs::{
    DbDocsTab, DocMode, DocView, DocsNote, DocsWidgets, EDIT_HOLDS, Editing, Lower, RunKind,
    SCHEMA_SAMPLE, delete_edit, find_query, insert_edit, insert_template, parse_pipeline,
    replace_edit, result_set, sql_query,
};
use crate::state::db::{db_docs_from_key, db_docs_key};
use crate::ui::db::sql::results::GridDelegate;
use gpui::{App, Entity, Window};
use gpui_component::input::{EditorState, InputEvent, InputState};
use gpui_component::table::{TableEvent, TableState};
use kubiq_proto::db::{
    ApplyReport, CollRef, DbConnState, DbKind, Doc, DocEdit, DocPage, DocQuery, FieldStat,
};

/// How often the running timer redraws.
const TICK: Duration = Duration::from_millis(200);

impl AppState {
    /// Open a collection in a document tab, or bring forward the one already open. Its first page
    /// and its column sample are asked when its widgets are built.
    pub fn open_db_docs(
        &mut self,
        conn: DbConnId,
        coll: CollRef,
        partition_key: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(kind) = open.db.connection(conn).map(|c| c.config.kind) else {
            return;
        };
        let key = db_docs_key(conn, &coll);
        match open.db.docs_tab_mut(&key) {
            Some(tab) => {
                if partition_key.is_some() {
                    tab.partition_key = partition_key;
                }
            }
            None => {
                let mut tab = DbDocsTab::new(conn, coll, kind);
                tab.partition_key = partition_key;
                open.db.docs.push(tab);
                self.pending_panels
                    .push(PanelEdit::Open(PanelKind::DbDocs(key.clone())));
            }
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::DbDocs(key)));
        cx.notify();
    }

    // ── Lookups ─────────────────────────────────────────────────────

    fn docs_tab_mut(&mut self, key: &str, cx: &App) -> Option<&mut DbDocsTab> {
        let project = self.project(cx)?;
        self.projects.get_mut(&project)?.db.docs_tab_mut(key)
    }

    fn docs_tab(&self, key: &str, cx: &App) -> Option<&DbDocsTab> {
        self.db(cx)?.docs_tab(key)
    }

    /// Whether the tab's connection is read-only.
    fn docs_conn_read_only(&self, key: &str, cx: &App) -> bool {
        let Some(db) = self.db(cx) else {
            return true;
        };
        db.docs_tab(key).is_none_or(|tab| db.is_read_only(tab.conn))
    }

    // ── Widgets ─────────────────────────────────────────────────────

    /// Build what the document tabs need a `Window` for, restore the tabs a saved layout names,
    /// ask a first page that is due, and push changed data into the grid and the lower pane.
    pub(super) fn build_db_docs_widgets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        self.restore_db_docs(project);
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let unbuilt: Vec<String> = open
            .db
            .docs
            .iter()
            .filter(|tab| tab.widgets.is_none())
            .map(|tab| tab.key.clone())
            .collect();
        for key in unbuilt {
            let (widgets, grid) = self.make_db_docs_widgets(&key, window, cx);
            if let Some(tab) = self.docs_tab_mut(&key, cx) {
                tab.widgets = Some(widgets);
                tab.grid = Some(grid);
                tab.grid_stale = true;
                tab.editor_stale = true;
            }
        }

        let Some(db) = self.projects.get(&project).map(|open| &open.db) else {
            return;
        };
        // The first page, once the connection list is known. A tab that waited on a password
        // runs again once the connection is up.
        let due: Vec<String> = db
            .docs
            .iter()
            .filter(|tab| tab.widgets.is_some() && db.loaded && db.connection(tab.conn).is_some())
            .filter(|tab| {
                !tab.requested
                    || (tab.retry
                        && !tab.is_running()
                        && matches!(db.state_of(tab.conn), DbConnState::Connected { .. }))
            })
            .map(|tab| tab.key.clone())
            .collect();
        for key in due {
            self.db_docs_run(&key, cx);
        }

        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        for tab in &mut open.db.docs {
            if tab.grid_stale
                && let Some(grid) = tab.grid.clone()
            {
                tab.grid_stale = false;
                let set = result_set(&tab.columns(), &tab.docs);
                let selected = tab.selected;
                grid.update(cx, |grid, cx| {
                    *grid.delegate_mut() = GridDelegate::new(set);
                    grid.refresh(cx);
                    match selected {
                        Some(row) => grid.set_selected_row(row, cx),
                        None => grid.clear_selection(cx),
                    }
                    cx.notify();
                });
            }
            if tab.editor_stale
                && tab.editing.is_none()
                && let Some(editor) = tab.widgets.as_ref().map(|w| w.editor.clone())
            {
                tab.editor_stale = false;
                let text = tab.lower_text();
                editor.update(cx, |editor, cx| {
                    editor.set_value(text, window, cx);
                    editor.set_readonly(true, cx);
                });
            }
        }
    }

    /// A saved layout names document tabs this process has no state for: give each its state once
    /// the connection it reads is known. A tab whose connection is gone stays hidden.
    fn restore_db_docs(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        if !open.db.loaded {
            return;
        }
        let restored: Vec<(DbConnId, CollRef, DbKind)> = self
            .panels
            .keys()
            .filter_map(|kind| match kind {
                PanelKind::DbDocs(key) if open.db.docs_tab(key).is_none() => db_docs_from_key(key),
                _ => None,
            })
            .filter_map(|(conn, coll)| {
                let kind = open.db.connection(conn)?.config.kind;
                kind.is_document().then_some((conn, coll, kind))
            })
            .collect();
        if let Some(open) = self.projects.get_mut(&project) {
            for (conn, coll, kind) in restored {
                open.db.docs.push(DbDocsTab::new(conn, coll, kind));
            }
        }
    }

    fn make_db_docs_widgets(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (DocsWidgets, Entity<TableState<GridDelegate>>) {
        let input = |placeholder: &str, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_string();
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let filter = input("{ \"status\": \"open\" }", window, cx);
        let projection = input("{ \"name\": 1 }", window, cx);
        let sort = input("{ \"_id\": -1 }", window, cx);
        let sql = input("SELECT * FROM c", window, cx);
        let pipeline = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(false)
                .soft_wrap(true)
        });
        pipeline.update(cx, |editor, cx| {
            editor.set_value("[\n  { \"$match\": {} }\n]", window, cx)
        });
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(true)
        });
        let grid = cx.new(|cx| {
            TableState::new(GridDelegate::default(), window, cx)
                .sortable(false)
                .col_resizable(true)
        });
        let mut subscriptions = Vec::new();
        for field in [&filter, &projection, &sort, &sql] {
            let tab_key = key.to_string();
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => this.db_docs_check_inputs(&tab_key, cx),
                    InputEvent::PressEnter { .. } => this.db_docs_run(&tab_key, cx),
                    _ => {}
                },
            ));
        }
        let tab_key = key.to_string();
        subscriptions.push(cx.subscribe_in(
            &pipeline,
            window,
            move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.db_docs_check_inputs(&tab_key, cx);
                }
            },
        ));
        let tab_key = key.to_string();
        subscriptions.push(cx.subscribe_in(
            &editor,
            window,
            move |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.db_docs_edit_changed(&tab_key, cx);
                }
            },
        ));
        let tab_key = key.to_string();
        subscriptions.push(cx.subscribe_in(
            &grid,
            window,
            move |this, _, event: &TableEvent, _, cx| match event {
                TableEvent::SelectRow(row) | TableEvent::SelectCell(row, _) => {
                    this.db_docs_select(&tab_key, Some(*row), cx)
                }
                TableEvent::ClearSelection => this.db_docs_select(&tab_key, None, cx),
                _ => {}
            },
        ));
        (
            DocsWidgets {
                filter,
                projection,
                sort,
                sql,
                pipeline,
                editor,
                _subscriptions: subscriptions,
            },
            grid,
        )
    }

    // ── The query bar ───────────────────────────────────────────────

    /// The query the bar holds now, or what is wrong with it.
    fn db_docs_query(&self, key: &str, cx: &App) -> Option<Result<DocQuery, String>> {
        let tab = self.docs_tab(key, cx)?;
        let widgets = tab.widgets.as_ref()?;
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Some(match tab.mode {
            DocMode::Find => find_query(
                &text(&widgets.filter),
                &text(&widgets.projection),
                &text(&widgets.sort),
            ),
            DocMode::Aggregate => parse_pipeline(&widgets.pipeline.read(cx).value())
                .map(|pipeline| DocQuery::Aggregate { pipeline }),
            DocMode::Sql => Ok(sql_query(&text(&widgets.sql))),
        })
    }

    /// Parse the inputs as they are typed: an error shows under the bar and blocks Run.
    fn db_docs_check_inputs(&mut self, key: &str, cx: &mut Context<Self>) {
        let error = self.db_docs_query(key, cx).and_then(Result::err);
        if let Some(tab) = self.docs_tab_mut(key, cx)
            && tab.input_error != error
        {
            tab.input_error = error;
            cx.notify();
        }
    }

    /// Run the bar's query: its first page replaces the documents. The first run also asks the
    /// column sample.
    pub fn db_docs_run(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let query = match self.db_docs_query(key, cx) {
            Some(Ok(query)) => query,
            Some(Err(error)) => {
                if let Some(tab) = self.docs_tab_mut(key, cx) {
                    tab.input_error = Some(error);
                    tab.requested = true;
                }
                cx.notify();
                return;
            }
            None => return,
        };
        let read_only = self.docs_conn_read_only(key, cx);
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        if tab.is_running() || Self::db_docs_edit_holds(tab, cx) {
            return;
        }
        tab.input_error = None;
        let (conn, session, coll) = (tab.conn, tab.session, tab.coll.clone());
        let lock = tab.read_only(read_only);
        let sample = tab.fields.is_empty() && tab.schema_request.is_none();
        let request = DbQueryId::generate();
        tab.begin_run(request, RunKind::First, query.clone());
        self.bus.send(Message::DbDocQuery {
            project_id: project,
            conn,
            session,
            request,
            coll: coll.clone(),
            query: Box::new(query),
            page: DbDocsTab::first_page(),
            read_only: lock,
        });
        if sample {
            self.db_docs_sample(key, cx);
        }
        self.tick_db_docs(project, key.to_string(), request, cx);
        cx.notify();
    }

    /// Ask the column sample again.
    fn db_docs_sample(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        let request = DbQueryId::generate();
        tab.schema_request = Some(request);
        let (conn, session, coll) = (tab.conn, tab.session, tab.coll.clone());
        self.bus.send(Message::DbDocSchema {
            project_id: project,
            conn,
            session,
            request,
            coll,
            sample: SCHEMA_SAMPLE,
        });
    }

    /// Refresh: sample the columns again and run the bar's query.
    pub fn db_docs_refresh(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            if tab.is_running() || Self::db_docs_edit_holds(tab, cx) {
                return;
            }
            tab.fields.clear();
        }
        self.db_docs_run(key, cx);
    }

    /// The next page of the shown query, appended.
    pub fn db_docs_more(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let read_only = self.docs_conn_read_only(key, cx);
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        if tab.is_running() || !tab.has_more {
            return;
        }
        let Some(query) = tab.shown.clone() else {
            return;
        };
        let page = tab.next_page();
        let (conn, session, coll) = (tab.conn, tab.session, tab.coll.clone());
        let lock = tab.read_only(read_only);
        let request = DbQueryId::generate();
        tab.begin_run(request, RunKind::More, query.clone());
        self.bus.send(Message::DbDocQuery {
            project_id: project,
            conn,
            session,
            request,
            coll,
            query: Box::new(query),
            page,
            read_only: lock,
        });
        self.tick_db_docs(project, key.to_string(), request, cx);
        cx.notify();
    }

    /// Stop the run in flight.
    pub fn db_docs_stop(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.docs_tab(key, cx) else {
            return;
        };
        let Some((query, _)) = tab.run else {
            return;
        };
        let session = tab.session;
        self.cancel_db_query(project, session, query);
        cx.notify();
    }

    /// Redraw the running timer until the run ends.
    fn tick_db_docs(
        &mut self,
        project: ProjectId,
        key: String,
        request: DbQueryId,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let alive = this.update(cx, |this, cx| {
                    let running = this
                        .projects
                        .get(&project)
                        .and_then(|open| open.db.docs_tab(&key))
                        .is_some_and(|tab| tab.run.is_some_and(|(id, _)| id == request));
                    if running {
                        cx.notify();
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

    /// Choose the query language.
    pub fn db_docs_set_mode(&mut self, key: &str, mode: DocMode, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            tab.mode = mode;
            tab.input_error = None;
        }
        self.db_docs_check_inputs(key, cx);
        cx.notify();
    }

    /// Grid or JSON.
    pub fn db_docs_set_view(&mut self, key: &str, view: DocView, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            tab.view = view;
        }
        cx.notify();
    }

    /// The per-tab lock. Turning it on drops an edit in progress.
    pub fn db_docs_toggle_lock(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            if Self::db_docs_edit_holds(tab, cx) {
                return;
            }
            tab.locked = !tab.locked;
            if tab.locked {
                tab.editing = None;
                tab.confirm_delete = false;
                tab.editor_stale = true;
            }
        }
        cx.notify();
    }

    /// Select a document, from the grid or the JSON list.
    pub fn db_docs_select(&mut self, key: &str, ix: Option<usize>, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            // A click in the grid while editing keeps the edit: the selection follows only when
            // nothing is being edited.
            if tab.editing.is_some() {
                return;
            }
            tab.select(ix);
            cx.notify();
        }
    }

    // ── The lower pane ──────────────────────────────────────────────

    /// Edit the selected document in the lower pane.
    pub fn db_docs_edit(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.docs_conn_read_only(key, cx) {
            return;
        }
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        let (Some(ix), false) = (tab.selected, tab.locked) else {
            return;
        };
        let shown = std::mem::replace(&mut tab.lower, Lower::Document);
        let text = tab.lower_text();
        if !tab.begin_edit(Editing::Replace(ix), text.clone()) {
            tab.lower = shown;
            cx.notify();
            return;
        }
        let Some(editor) = tab.widgets.as_ref().map(|w| w.editor.clone()) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.set_readonly(false, cx);
        });
        cx.notify();
    }

    /// Write a new document in the lower pane.
    pub fn db_docs_insert(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.docs_conn_read_only(key, cx) {
            return;
        }
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        if tab.locked {
            return;
        }
        let text = insert_template(tab.caps);
        if !tab.begin_edit(Editing::Insert, text.clone()) {
            cx.notify();
            return;
        }
        tab.confirm_delete = false;
        let Some(editor) = tab.widgets.as_ref().map(|w| w.editor.clone()) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.set_value(text, window, cx);
            editor.set_readonly(false, cx);
        });
        cx.notify();
    }

    /// The lower pane's text changed: the tab is dirty while an edit differs from where it began.
    fn db_docs_edit_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(text) = self
            .docs_tab(key, cx)
            .filter(|tab| tab.editing.is_some())
            .and_then(|tab| tab.widgets.as_ref())
            .map(|w| w.editor.read(cx).value().to_string())
        else {
            return;
        };
        if let Some(tab) = self.docs_tab_mut(key, cx)
            && tab.note_edit_text(&text)
        {
            cx.notify();
        }
    }

    /// A run, a refresh or the lock would drop an unsaved edit, so they refuse while there is
    /// one, as a table tab refuses to leave its page with pending rows.
    fn db_docs_edit_holds(tab: &mut DbDocsTab, cx: &mut Context<Self>) -> bool {
        if !tab.edit_dirty() {
            return false;
        }
        tab.note = Some(DocsNote::error(EDIT_HOLDS));
        cx.notify();
        true
    }

    /// Drop the edit: the lower pane shows the selected document again.
    pub fn db_docs_cancel_edit(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            tab.editing = None;
            tab.editor_stale = true;
        }
        cx.notify();
    }

    /// Save the edit: a replace by id, or an insert.
    pub fn db_docs_save(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.docs_tab(key, cx) else {
            return;
        };
        let Some(editing) = tab.editing else {
            return;
        };
        let Some(text) = tab
            .widgets
            .as_ref()
            .map(|w| w.editor.read(cx).value().to_string())
        else {
            return;
        };
        let edit = match editing {
            Editing::Insert => insert_edit(&text),
            Editing::Replace(ix) => match tab.docs.get(ix) {
                Some(original) => replace_edit(original, &text, tab.partition_key()),
                None => Err("Document: it is no longer loaded".to_string()),
            },
        };
        self.db_docs_apply(key, edit, cx);
    }

    /// Delete the selected document: the first press asks, the second sends.
    pub fn db_docs_ask_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx)
            && tab.selected.is_some()
        {
            tab.confirm_delete = true;
        }
        cx.notify();
    }

    pub fn db_docs_keep(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            tab.confirm_delete = false;
        }
        cx.notify();
    }

    pub fn db_docs_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.docs_tab(key, cx) else {
            return;
        };
        let Some(doc) = tab.selected_doc() else {
            return;
        };
        let edit = delete_edit(doc, tab.partition_key());
        self.db_docs_apply(key, edit, cx);
    }

    /// Send one edit, or say what is wrong with it.
    fn db_docs_apply(&mut self, key: &str, edit: Result<DocEdit, String>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if self.docs_conn_read_only(key, cx) {
            return;
        }
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        let edit = match edit {
            Ok(edit) => edit,
            Err(error) => {
                tab.note = Some(DocsNote::error(error));
                cx.notify();
                return;
            }
        };
        if tab.locked || tab.apply_request.is_some() {
            return;
        }
        let request = DbQueryId::generate();
        tab.apply_request = Some(request);
        tab.note = None;
        let (conn, session, coll) = (tab.conn, tab.session, tab.coll.clone());
        self.bus.send(Message::DbDocApply {
            project_id: project,
            conn,
            session,
            request,
            coll,
            edits: vec![edit],
        });
        cx.notify();
    }

    /// The server's plan of the bar's query, in the lower pane.
    pub fn db_docs_explain(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let query = match self.db_docs_query(key, cx) {
            Some(Ok(query)) => query,
            Some(Err(error)) => {
                if let Some(tab) = self.docs_tab_mut(key, cx) {
                    tab.input_error = Some(error);
                }
                cx.notify();
                return;
            }
            None => return,
        };
        let Some(tab) = self.docs_tab_mut(key, cx) else {
            return;
        };
        let request = DbQueryId::generate();
        if !tab.begin_explain(request) {
            cx.notify();
            return;
        }
        let (conn, session, coll) = (tab.conn, tab.session, tab.coll.clone());
        self.bus.send(Message::DbDocExplain {
            project_id: project,
            conn,
            session,
            request,
            coll,
            query: Box::new(query),
        });
        cx.notify();
    }

    /// Back from the plan to the selected document.
    pub fn db_docs_show_document(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.docs_tab_mut(key, cx) {
            tab.lower = Lower::Document;
            tab.editor_stale = true;
        }
        cx.notify();
    }

    // ── Replies ─────────────────────────────────────────────────────

    pub(super) fn on_db_doc_page(
        &mut self,
        project: ProjectId,
        session: DbSessionId,
        request: DbQueryId,
        result: Result<Box<DocPage>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.docs_by_session(session))
        else {
            return;
        };
        if tab.accept_page(request, result) {
            cx.notify();
        }
    }

    pub(super) fn on_db_doc_schema(
        &mut self,
        project: ProjectId,
        session: DbSessionId,
        request: DbQueryId,
        result: Result<Vec<FieldStat>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.docs_by_session(session))
        else {
            return;
        };
        if tab.accept_schema(request, result) {
            cx.notify();
        }
    }

    pub(super) fn on_db_doc_applied(
        &mut self,
        project: ProjectId,
        session: DbSessionId,
        request: DbQueryId,
        result: Result<ApplyReport, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.docs_by_session(session))
        else {
            return;
        };
        let Some(landed) = tab.accept_applied(request, result) else {
            return;
        };
        let key = tab.key.clone();
        if landed {
            // What was saved is read back: the shown page runs again, its note kept.
            let note = tab.note.take();
            tab.editor_stale = true;
            self.db_docs_run(&key, cx);
            if let Some(tab) = self
                .projects
                .get_mut(&project)
                .and_then(|open| open.db.docs_tab_mut(&key))
            {
                tab.note = note;
            }
        }
        cx.notify();
    }

    pub(super) fn on_db_doc_explained(
        &mut self,
        project: ProjectId,
        session: DbSessionId,
        request: DbQueryId,
        result: Result<Box<Doc>, DbFailure>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.db.docs_by_session(session))
        else {
            return;
        };
        if tab.accept_explained(request, result) {
            cx.notify();
        }
    }
}
