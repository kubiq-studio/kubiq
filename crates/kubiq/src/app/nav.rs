use super::*;

use crate::state::navigator::{self, NavAction, NavRow, NavigatorState, kept_recents};

impl AppState {
    /// The place the window is drawing, if it is drawing one.
    ///
    /// A screen pointed at nothing — the graph with no selection, the board with no task — is not
    /// a place and answers `None`, and neither is the sink: it is the test bench and has no
    /// project behind it.
    pub fn current_destination(&self, cx: &App) -> Option<Destination> {
        let mut project = self.project(cx)?;
        // The mode's own, rather than a match written here (`D184`): a mode with no `destination`
        // is not a place — the sink is the base's one — and neither is one pointed at nothing.
        // A teams destination also moves `project`, which is why it is handed a `&mut`.
        let view = (self.workbench.rail_mode.spec()?.destination?)(self, &mut project, cx)?;
        let locus = self.where_locus(&view, cx);
        Some(Destination {
            project,
            view,
            lens: None,
            workspace: None,
            locus,
        })
    }

    /// Go somewhere. The one call every link, card, bookmark and history press ends in.
    ///
    /// A project another window holds is not taken from it: that window arrives instead and comes
    /// to the front, so nothing moves between windows and this one's place is untouched.
    pub fn navigate(&mut self, dest: Destination, cx: &mut Context<Self>) {
        self.navigate_as(dest, false, cx);
    }

    /// [`Self::navigate`]. With `keep_markdown_view`, a line does not turn a markdown tab to its
    /// source: the tab keeps its layout, and a new tab opens in the default one.
    fn navigate_as(
        &mut self,
        mut dest: Destination,
        keep_markdown_view: bool,
        cx: &mut Context<Self>,
    ) {
        // A go to definition still waiting would jump after this one.
        self.cancel_nav_pending();
        // The system project shows its board and its wiki. Everything else of it is on the page of
        // its agent.
        if WindowRegistry::read(cx).is_system(dest.project) {
            let shown = match (&dest.view, rail_of(&dest.view, self.workbench.rail_mode)) {
                (View::Tasks { .. } | View::Kb, Some(mode)) => self.show_kubiq_place(mode, cx),
                _ => false,
            };
            match (shown, &dest.view) {
                (true, View::Tasks { task }) => self.select_task(*task, cx),
                (true, _) => {}
                (false, _) => self.show_kubiq_agent(cx),
            }
            return;
        }
        if self.project(cx) != Some(dest.project) {
            let holder = WindowRegistry::read(cx)
                .holder(dest.project)
                .map(|slot| slot.id)
                .filter(|id| *id != self.window_id);
            if let Some(id) = holder {
                if let Some(view) = OpenWindows::get(cx, id) {
                    view.update(cx, |state, cx| {
                        state.navigate_as(dest, keep_markdown_view, cx)
                    });
                    focus_window(id, cx);
                }
                return;
            }
        }
        // The workspace the link names, else the one on screen (§11). From here the destination
        // names the root it lands in, as the window's own destinations do.
        let root = self.link_root(&dest, cx);
        // A workspace no open root answers to lands in the one on screen, and says so.
        let unknown = dest
            .workspace
            .take()
            .filter(|name| self.resolve_workspace(dest.project, name, cx).is_none());
        if let Some(name) = unknown {
            let shown = self.root_label(root, cx);
            self.toast(
                crate::state::settings::Status::Warning,
                &format!("\u{2387} {name} is not open. Kubiq shows \u{2387} {shown}."),
                cx,
            );
        }
        dest.project = root;
        if self.project(cx) != Some(root) {
            let shown = WindowRegistry::read(cx).shown_root(self.window_id, root);
            match shown {
                Some(shown) if shown != root => self.switch_workspace(root, cx),
                _ => self.activate_project(root, cx),
            }
        }

        // A project file opens in the lens the §8.2 rule chooses, every other view in its mode.
        let mode = match &dest.view {
            View::Ide { key } => {
                let path = from_tab_key(key).0;
                Some(self.lens_for_file(&path, false, dest.lens.as_deref(), cx))
            }
            View::Explorer { path } => {
                let is_dir = self.open_project(cx).is_some_and(|open| {
                    crate::state::explorer::is_listed_dir(&open.explorer.root, path)
                });
                Some(self.lens_for_file(path, is_dir, dest.lens.as_deref(), cx))
            }
            view => rail_of(view, self.workbench.rail_mode),
        };
        if let Some(mode) = mode {
            self.set_rail_mode(mode, cx);
        }
        match &dest.view {
            View::Control | View::Kb | View::Git | View::Db | View::Storage | View::Api => {}
            View::Ide { key } => self.reveal_ide(key, dest.locus.as_ref(), keep_markdown_view, cx),
            View::Explorer { path } => self.reveal_explorer(path.clone(), cx),
            View::Query { path } => self.open_query_file(&path.clone(), cx),
            View::Terminal { pane } => {
                self.pending_panels
                    .push(PanelEdit::Reveal(PanelKind::Terminal(*pane)));
                self.focus_pane(*pane, cx);
            }
            View::Logs => self.pending_panels.push(PanelEdit::Reveal(PanelKind::Logs)),
            View::Help { page } => self.reveal_help_page(&page.clone(), cx),
            View::Chat { chat } => self
                .pending_panels
                .push(PanelEdit::Reveal(PanelKind::Chat(*chat))),
            View::Teams { selection, tab } => {
                self.reveal_teams(selection.clone(), *tab, dest.locus.as_ref(), cx)
            }
            View::Agents { agent } => self.reveal_agent(*agent, cx),
            View::Tasks { task } => self.select_task(*task, cx),
        }
        // The one arrival point, so the one place recents are kept.
        if dest.persistable()
            && let Some(open) = self.projects.get_mut(&dest.project)
        {
            navigator::remember(&mut open.prefs.recents, &dest);
            self.store_prefs(dest.project);
        }
        cx.notify();
    }

    /// Follow a search result: go there, then give the opened editor the keyboard. The click is a
    /// decision to read the file, so the tab takes focus once it has a buffer to hold it. A
    /// markdown file keeps the user's view mode.
    pub fn open_search_hit(&mut self, dest: Destination, cx: &mut Context<Self>) {
        let focus = match &dest.view {
            View::Ide { key } => Some(key.clone()),
            _ => None,
        };
        self.navigate_as(dest, true, cx);
        if focus.is_some() {
            self.pending_editor_focus = focus;
        }
        cx.notify();
    }

    /// Put a place on the clipboard as its `kubiq://` text — the one form that survives a
    /// document, a chat message and tomorrow.
    pub fn copy_link(&self, dest: &Destination, cx: &mut App) {
        let text = self.link_text(dest, cx);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
    }

    /// A destination as the link the window hands out. A project file or folder in a linked
    /// workspace is written `<project>@<root id>`, so the link names its workspace (§11).
    pub fn link_text(&self, dest: &Destination, cx: &App) -> String {
        let mut dest = dest.clone();
        if dest.workspace.is_none()
            && matches!(dest.view, View::Ide { .. } | View::Explorer { .. })
            && self.is_workspace(dest.project, cx)
        {
            dest.workspace = Some(dest.project.to_string());
            dest.project = self.project_of(dest.project, cx);
        }
        dest.to_string()
    }

    /// The root a destination lands in (§11). A workspace the link names wins. A linked
    /// workspace's own id names that workspace. A project's id names the workspace this window
    /// shows for it. A workspace name no root answers to is the workspace on screen.
    fn link_root(&self, dest: &Destination, cx: &App) -> ProjectId {
        if let Some(root) = dest
            .workspace
            .as_deref()
            .and_then(|name| self.resolve_workspace(dest.project, name, cx))
        {
            return root;
        }
        if self.is_workspace(dest.project, cx) {
            return dest.project;
        }
        self.shown_root_of(dest.project, cx)
    }

    /// Remember where the window is drawing, once a frame.
    ///
    /// One push site rather than one per departure: a rail switch, a file open and a project
    /// change all change the drawn destination and push, while a caret move, a pan and a zoom
    /// change only the locus and update the entry in place. **No `cx.notify()`** — this runs
    /// inside `Render` and a notify from there spins the frame.
    pub(super) fn settle_nav(&mut self, cx: &mut Context<Self>) {
        let Some(dest) = self.current_destination(cx) else {
            return;
        };
        // A back or forward press is a return to an entry, not an arrival at a new place: the
        // spot it landed on is the one the user left, so it replaces what was recorded.
        if std::mem::take(&mut self.nav_settling) {
            if let Some(current) = self.nav.current_mut() {
                current.locus = dest.locus;
            }
            return;
        }
        self.nav.record(dest);
    }

    pub fn back(&mut self, _: &NavBack, _: &mut Window, cx: &mut Context<Self>) {
        let fate = self.fate_fn(cx);
        if let Some(dest) = self.nav.back(fate.as_ref()) {
            self.nav_settling = true;
            self.navigate(dest, cx);
        }
    }

    pub fn forward(&mut self, _: &NavForward, _: &mut Window, cx: &mut Context<Self>) {
        let fate = self.fate_fn(cx);
        if let Some(dest) = self.nav.forward(fate.as_ref()) {
            self.nav_settling = true;
            self.navigate(dest, cx);
        }
    }

    /// What history should make of each remembered place, as this window sees the registry now.
    ///
    /// Boxed and owning its two lists: the walk it is handed to needs `&mut self`, so it may not
    /// hold a borrow of either the registry or the window.
    fn fate_fn(&self, cx: &App) -> Box<dyn Fn(&Destination) -> Fate> {
        let registry = WindowRegistry::read(cx);
        let known: Vec<ProjectId> = registry.all().map(|snapshot| snapshot.record.id).collect();
        let elsewhere: Vec<ProjectId> = registry
            .windows
            .iter()
            .filter(|slot| slot.id != self.window_id)
            .flat_map(|slot| slot.projects.iter().copied())
            .collect();
        Box::new(move |dest: &Destination| {
            if !known.contains(&dest.project) {
                Fate::Gone
            } else if elsewhere.contains(&dest.project) {
                Fate::Elsewhere
            } else {
                Fate::Here
            }
        })
    }

    /// Where in the drawn screen the user is. Only the two screens that have an inside answer.
    fn where_locus(&self, view: &View, cx: &App) -> Option<Locus> {
        match view {
            View::Ide { .. } => self
                .cursor_line_column(cx)
                .map(|(line, _)| Locus::Line { line }),
            View::Teams { .. } => {
                let teams = self.teams(cx)?;
                Some(Locus::Viewport {
                    x: teams.pan.0,
                    y: teams.pan.1,
                    scale: teams.zoom,
                })
            }
            _ => None,
        }
    }

    /// Bring a file forward and put the caret where the destination asked.
    ///
    /// A file with no buffer yet has nothing to put a caret in, so the spot is stashed and the
    /// arriving bytes take it, through the same `set_restore` a reload's caret uses.
    pub(super) fn reveal_ide(
        &mut self,
        key: &str,
        locus: Option<&Locus>,
        keep_markdown_view: bool,
        cx: &mut Context<Self>,
    ) {
        // A backing buffer has no panel yet, and `select_file` gives it one.
        let held = self
            .editor(cx)
            .and_then(|editor| editor.find_key(key))
            .is_some_and(|file| !file.backing);
        if held {
            self.activate_file(key, cx);
            // `activate_file` is what the dock calls when it displays a tab, so it moves no tab.
            // The dock must be told to display this one, in whichever group holds it.
            self.pending_panels
                .push(PanelEdit::Reveal(PanelKind::item(key.to_string())));
        } else {
            self.select_file(from_tab_key(key).0, cx);
        }
        let Some(locus) = locus else {
            return;
        };
        // A line is a fact about the bytes, and a preview draws none of them. A markdown file
        // opened at a line therefore turns its source half on, whatever the open-as setting says,
        // unless the caller keeps the view: the preview then scrolls to the block of the line.
        // An anchor is the other way round — it names a heading the preview does draw.
        let hidden_source = matches!(locus, Locus::Line { .. } | Locus::Span { .. })
            && self
                .editor(cx)
                .and_then(|editor| editor.open.get(editor.index_of_key(key)?))
                .is_some_and(|file| {
                    !file.layout.shows_source()
                        && !(keep_markdown_view && file.viewer == ViewerKind::Markdown)
                });
        if hidden_source {
            self.set_view_layout(key, ViewLayout::Source, cx);
        }
        let buffer = self
            .editor(cx)
            .and_then(|editor| editor.open.get(editor.index_of_key(key)?))
            .and_then(|file| file.buffer())
            .cloned();
        let Some(buffer) = buffer else {
            self.pending_goto = Some((key.to_string(), locus.clone()));
            return;
        };
        let text = buffer.read(cx).value().to_string();
        // `set_selected_range` scrolls the caret in, which is what every vim motion relies on too.
        if let Some(range) = range_for(&text, locus) {
            let offset = range.start;
            buffer.update(cx, |state, cx| state.set_selected_range(range, cx));
            if let Some(file) = self.file(key, cx) {
                super::editor::reveal_in_preview(file, offset, cx);
            }
        }
    }

    /// Point the tree at a path: the folders above it open, the cursor moves and the row scrolls
    /// into view — all of which [`Self::reveal_active_file`] already does for the selection.
    fn reveal_explorer(&mut self, path: String, cx: &mut Context<Self>) {
        // The explorer comes out if it was put away, and its project files section unfolds.
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::Explorer));
        let lens = crate::state::explorer::sections::lens_key(self.workbench.rail_mode);
        self.workbench
            .explorer_sections
            .unfold(lens, crate::state::node::RootKind::Files);
        if let Some(open) = self.open_project_mut(cx) {
            open.explorer.selected = Some(path);
        }
        self.reveal_active_file(cx);
    }

    /// Point the Teams canvas at a selection, on the tab the destination named, over its own
    /// state and its own scroll.
    ///
    /// The selection goes through [`Self::select_in_teams`] rather than being written here,
    /// because arriving at a delegate has to point the conversation at it too — a link that put
    /// the canvas on a subagent and left the thread on the parent would arrive half way.
    fn reveal_teams(
        &mut self,
        selection: TeamsSelection,
        tab: TeamsInspectorTab,
        locus: Option<&Locus>,
        cx: &mut Context<Self>,
    ) {
        if let Some(teams) = self.teams_mut(cx) {
            teams.tab = tab;
            if let Some(Locus::Viewport { x, y, scale }) = locus {
                teams.zoom = *scale;
                teams.pan = (*x, *y);
            }
        }
        self.select_in_teams(selection, cx);
        cx.notify();
    }
}

/// Which rail mode a view is drawn in, arriving from `from`. `None` for the three that are panels
/// rather than screens: they are revealed where they already sit, whatever mode is up.
/// `navigate` does not ask this for a file or an explorer view: `AppState::lens_for_file` chooses
/// their lens.
pub fn rail_of(view: &View, from: RailMode) -> Option<RailMode> {
    Some(match view {
        View::Control => RailMode::CONTROL,
        View::Kb => RailMode::KB,
        View::Git => RailMode::GIT,
        View::Db | View::Query { .. } => RailMode::DB,
        View::Storage => RailMode::STORAGE,
        View::Api => RailMode::API,
        View::Ide { .. } | View::Explorer { .. } => RailMode::IDE,
        // A teams link names the project of what it points at, but the span is not part of the
        // address: the same card is the same card on a canvas showing one project and on one
        // showing six. So a window already on `TeamsAll` stays there rather than being yanked to
        // the project span by every link it follows.
        View::Teams { .. } if from.spans_window() => RailMode::TEAMS_ALL,
        View::Teams { .. } => RailMode::TEAMS,
        // The same rule for the columns, where the window is on them.
        View::Agents { .. } if from == RailMode::AGENTS_ALL => RailMode::AGENTS_ALL,
        View::Agents { .. } => RailMode::AGENTS,
        View::Tasks { .. } => RailMode::TASKS,
        View::Terminal { .. } | View::Logs | View::Chat { .. } | View::Help { .. } => return None,
    })
}

impl AppState {
    /// Open or shut the explorer's bookmarks section. Furniture: nothing is written down.
    pub fn toggle_bookmarks_section(&mut self, cx: &mut Context<Self>) {
        self.workbench.bookmarks_open = !self.workbench.bookmarks_open;
        cx.notify();
    }

    /// The places this project has written down.
    pub fn bookmarks(&self, cx: &App) -> &[Bookmark] {
        self.project(cx)
            .and_then(|project| self.projects.get(&project))
            .map(|open| open.prefs.bookmarks.as_slice())
            .unwrap_or_default()
    }

    /// How many bookmarks one file holds, for the count its tab wears.
    pub fn bookmark_count(&self, key: &str, cx: &App) -> usize {
        self.bookmarks(cx)
            .iter()
            .filter(|mark| matches!(&mark.dest.view, View::Ide { key: held } if held == key))
            .count()
    }

    /// Write down where the user is, or take it away if it is already written down.
    ///
    /// A place that will not survive a restart is not offered one — see
    /// [`Destination::persistable`] — and a line in an open file takes its own text with it, so
    /// the mark can find the line again after the file has been edited above it.
    pub fn toggle_bookmark(&mut self, _: &ToggleBookmark, _: &mut Window, cx: &mut Context<Self>) {
        let Some(dest) = self.current_destination(cx) else {
            return;
        };
        if !dest.persistable() {
            return;
        }
        let anchor = self.anchor_text(&dest, cx);
        let mark = Bookmark {
            name: dest.label(),
            dest: dest.clone(),
            note: String::new(),
            anchor,
            adrift: false,
        };
        if let Some(open) = self.projects.get_mut(&dest.project) {
            toggle_mark(&mut open.prefs.bookmarks, mark);
        }
        self.store_prefs(dest.project);
        if let View::Ide { key } = &dest.view {
            self.mark_bookmarks(&key.clone(), cx);
        }
        cx.notify();
    }

    /// The bookmarked line's own text, where the place is a line in a file whose bytes are here.
    fn anchor_text(&self, dest: &Destination, cx: &App) -> Option<String> {
        let View::Ide { key } = &dest.view else {
            return None;
        };
        let line = dest.line()?;
        let buffer = self.file(key, cx)?.buffer()?;
        let text = buffer.read(cx).value();
        let found: String = text
            .lines()
            .nth(line.checked_sub(1)? as usize)?
            .trim()
            .chars()
            .take(crate::state::nav::ANCHOR_CHARS)
            .collect();
        (!found.is_empty()).then_some(found)
    }

    /// Find one file's bookmarks in the bytes as they now read, and light the lines they landed on.
    ///
    /// A line found somewhere else is re-stamped and stored; **a line that cannot be found writes
    /// nothing** and is left marked adrift, because a bookmark quietly pointing at the wrong line
    /// is worse than one that says it has lost its place.
    pub(super) fn mark_bookmarks(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(buffer) = self.file(key, cx).and_then(|file| file.buffer()).cloned() else {
            return;
        };
        let text = buffer.read(cx).value().to_string();

        let mut lit: Vec<u32> = Vec::new();
        let mut moved = false;
        if let Some(open) = self.projects.get_mut(&project) {
            for mark in &mut open.prefs.bookmarks {
                let View::Ide { key: held } = &mark.dest.view else {
                    continue;
                };
                if held != key {
                    continue;
                }
                let Some(line) = mark.dest.line() else {
                    continue;
                };
                let found = match &mark.anchor {
                    Some(anchor) => resolve_anchor(&text, line, anchor),
                    // Nothing to look for: the number is all the bookmark ever had.
                    None => Anchored::Exact(line),
                };
                mark.adrift = matches!(found, Anchored::Adrift(_));
                if let Anchored::Moved(to) = found {
                    restamp(&mut mark.dest.locus, to);
                    moved = true;
                }
                if !mark.adrift {
                    lit.push(found.line());
                }
            }
        }
        if moved {
            self.store_prefs(project);
        }

        let marks: Vec<TextDecoration> = lit
            .into_iter()
            .map(|line| {
                TextDecoration::new(
                    crate::state::nav::line_range(&text, line, line),
                    gpui::HighlightStyle {
                        background_color: Some(crate::theme::accent_soft().into()),
                        ..Default::default()
                    },
                )
            })
            .collect();
        // One collection per buffer, kept: the library hands a collection out once and it lives
        // as long as the buffer it was made from. A reload is a new buffer and so a new one.
        let id = buffer.entity_id();
        let collection = match self.bookmark_marks.get(&id) {
            Some(collection) => collection.clone(),
            None => {
                let collection = buffer.update(cx, |state, cx| {
                    state.create_decorations_collection(Vec::new(), cx)
                });
                self.bookmark_marks.insert(id, collection.clone());
                collection
            }
        };
        collection.set(marks, cx);
    }
}

/// Move a locus onto a line, a span keeping its length.
fn restamp(locus: &mut Option<Locus>, line: u32) {
    match locus {
        Some(Locus::Line { line: at }) => *at = line,
        Some(Locus::Span { from, to }) => {
            let span = to.saturating_sub(*from);
            *from = line;
            *to = line + span;
        }
        _ => {}
    }
}

impl AppState {
    /// Raise the navigator over the titlebar's field, with the caret in it. Whatever is already
    /// typed there is the query it opens on.
    pub fn open_navigator(
        &mut self,
        _: &OpenNavigator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.command_input.read(cx).value().to_string();
        self.navigator = Some(NavigatorState { query, cursor: 0 });
        self.ask_symbols(cx);
        let field = self.command_input.read(cx).focus_handle(cx);
        window.focus(&field, cx);
        cx.notify();
    }

    /// Take the list away. **The text is left alone**: closing the list is not undoing the typing,
    /// and the field is the project search again the moment the navigator is shut.
    pub fn close_navigator(&mut self, cx: &mut Context<Self>) {
        self.navigator = None;
        self.stop_symbols();
        cx.notify();
    }

    /// The field changed under an open navigator: new answers, and the cursor back to the top.
    pub(super) fn retype_navigator(&mut self, query: String, cx: &mut Context<Self>) {
        let Some(nav) = &mut self.navigator else {
            return;
        };
        nav.query = query;
        nav.cursor = 0;
        self.ask_symbols(cx);
        cx.notify();
    }

    /// Walk the list. It is flat, so there is nothing but up and down.
    pub fn move_navigator(&mut self, down: bool, cx: &mut Context<Self>) {
        let last = self.navigator_rows(cx).len().saturating_sub(1);
        if let Some(nav) = &mut self.navigator {
            nav.cursor = match down {
                true => (nav.cursor + 1).min(last),
                false => nav.cursor.saturating_sub(1),
            };
        }
        cx.notify();
    }

    /// Act on one row. A row that names no place — a link to a project the catalogue does not
    /// hold — says so and does nothing, so the list stays up rather than closing on a dead press.
    pub fn press_navigator(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // An action is checked first: a row that carries one never carries a destination too, and
        // the navigator only knows how to navigate.
        if let Some(action) = self
            .navigator_rows(cx)
            .get(index)
            .and_then(|row| row.action.clone())
        {
            self.navigator = None;
            self.stop_symbols();
            self.command_input
                .clone()
                .update(cx, |state, cx| state.set_value("", window, cx));
            match action {
                NavAction::Clone(url) => self.open_clone(Some(url), window, cx),
                NavAction::Search(term) => self.search_for(term, window, cx),
                NavAction::OpenProject => self.open_project_picker(window, cx),
                // The plan tab it opens is drawn in DB mode.
                NavAction::AnalyzePlan => {
                    self.set_rail_mode(crate::state::RailMode::DB, cx);
                    self.open_db_plan_dialog(window, cx);
                }
                NavAction::OpenTests => self.reveal_tests(window, cx),
                NavAction::Discover => self.open_discovery_form(None, cx),
                // With no project provider, the tab says how to add one.
                NavAction::BrowseItems if self.trackers().is_empty() => {
                    self.set_rail_mode(crate::state::RailMode::TASKS, cx);
                    self.show_work_tab(crate::state::items::WorkTab::Items, cx);
                }
                NavAction::BrowseItems => {
                    self.browse_items(crate::state::items_dialogs::BrowseFor::Open, window, cx)
                }
                NavAction::OpenBrowser(url) => {
                    self.open_browser(&url, true, cx);
                }
            }
            return;
        }
        let Some(dest) = self
            .navigator_rows(cx)
            .get(index)
            .and_then(|row| row.dest.clone())
        else {
            return;
        };
        self.navigator = None;
        self.stop_symbols();
        self.command_input
            .clone()
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.navigate(dest, cx);
    }

    /// What the navigator is offering, as the window's own lists read now.
    ///
    /// **Files are the explorer's own answer**, filtered on the frame over what the host has
    /// already named — with the panel's three-character floor, and deepening as the host's
    /// background walk lands, exactly as the panel does. Only the tree that is loaded can match,
    /// which is the honest answer for a folder nobody has opened.
    pub fn navigator_rows(&self, cx: &App) -> Vec<NavRow> {
        let (Some(nav), Some(project), Some(open)) =
            (&self.navigator, self.project(cx), self.open_project(cx))
        else {
            return Vec::new();
        };

        let recents = kept_recents(&open.prefs.recents);
        let files: Vec<(String, String, bool)> =
            match nav.query.trim().chars().count() < crate::app::MIN_QUERY {
                true => Vec::new(),
                false => open
                    .explorer
                    .rows(&nav.query)
                    .into_iter()
                    // The project's own row carries the empty path and is not a place to go.
                    .filter(|row| !row.path.is_empty())
                    .map(|row| (row.name, row.path, row.is_dir))
                    .collect(),
            };
        let tasks: Vec<(TaskId, String)> = open
            .work
            .tasks
            .iter()
            .map(|task| (task.id, task.title.clone()))
            .collect();
        let agents: Vec<(AgentId, String, String)> = open
            .work
            .agents
            .iter()
            .map(|agent| {
                let label = self.agent_label(agent);
                (
                    agent.id,
                    label.title.to_string(),
                    label.identity.to_string(),
                )
            })
            .collect();

        let registry = WindowRegistry::read(cx);
        let name_of = |id: ProjectId| {
            registry
                .project(id)
                .map(|snapshot| snapshot.record.name.clone())
        };
        // Only the answer to the query typed now: an answer to an earlier one is not shown.
        let symbols = match self.symbols_query(cx) {
            Some((_, query)) => self.symbols.for_query(project, &query),
            None => &[],
        };
        navigator::rows(
            &nav.query,
            project,
            symbols,
            &recents,
            &open.prefs.bookmarks,
            &files,
            &tasks,
            &agents,
            &name_of,
        )
    }
}
