//! Code navigation: go to definition, find occurrences, the popover both draw into, the References
//! panel and the navigator's project symbols.
//!
//! The component drives the `secondary` gestures through the `DefinitionProvider` in
//! `ui/editor.rs`. This module answers the things it cannot do: a list of places rather than one,
//! a history entry for every jump, and a name the buffer does not define. That last one is asked of
//! the host with the nav family (`FindDefinition`, `FindReferences`, `ProjectSymbols`), and the
//! replies come back through [`AppState::receive_nav`].

use super::*;

use std::ops::Range;

use gpui::Point;
use gpui_component::input::{RopeExt as _, ShowDocumentHandler};
use kubiq_proto::ids::NavId;
use kubiq_proto::nav::{KindHint, NavRole};

use crate::state::editor::{CodeNav, NAV_POPOVER_ROWS, NavList};
use crate::state::references::{OutlineMenu, PendingDefinition, ProjectHits};
use crate::ui::editor::{NAV_DEFINITIONS, NAV_OCCURRENCES, NAV_PROJECT};
use crate::ui::search::SHOWN_HITS;

/// How long the navigator's `#` query must stay unchanged before the symbols are asked for.
const SYMBOLS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(120);

/// What a `kubiq:nav/…` target asks for.
#[derive(Clone, Copy)]
enum Ask {
    Occurrences,
    Definitions,
    Project,
}

/// The name at a gesture, ready for a project request.
struct NameAt {
    project: ProjectId,
    /// Project-relative.
    path: String,
    name: String,
    word: Range<usize>,
    text: String,
    ext: String,
    scroll: Point<Pixels>,
}

impl AppState {
    /// The buffer's `show_document` hook. A `kubiq:nav/…` target opens the popover or asks the
    /// host, and keeps the caret where it is. Any other target is a jump the component makes
    /// itself, and is recorded once it has moved the caret.
    ///
    /// The hook names its buffer, not a tab key: the key is looked up when the hook runs, so a
    /// rename of the file does not leave the hook on the old key.
    ///
    /// The hook runs inside the buffer's own update, so every answer waits for the end of it.
    pub(super) fn code_nav_show_document(
        app: WeakEntity<AppState>,
        buffer: WeakEntity<EditorState>,
    ) -> ShowDocumentHandler {
        Rc::new(move |params, window, cx| {
            let ask = match params.uri.as_str() {
                NAV_OCCURRENCES => Ask::Occurrences,
                NAV_DEFINITIONS => Ask::Definitions,
                NAV_PROJECT => Ask::Project,
                _ => {
                    let app = app.clone();
                    window.defer(cx, move |_, cx| {
                        _ = app.update(cx, |this, cx| {
                            this.cancel_nav_pending();
                            this.record_jump(cx)
                        });
                    });
                    return false;
                }
            };
            let Some(word) = params.selection else {
                return true;
            };
            let (app, buffer) = (app.clone(), buffer.clone());
            window.defer(cx, move |_, cx| {
                _ = app.update(cx, |this, cx| {
                    let Some(key) = this.key_of_buffer(&buffer, cx) else {
                        return;
                    };
                    let offset = this
                        .file(&key, cx)
                        .and_then(|file| file.buffer())
                        .map(|buffer| buffer.read(cx).text().position_to_offset(&word.start));
                    if let Some(offset) = offset {
                        match ask {
                            Ask::Occurrences => _ = this.open_occurrences(&key, offset, false, cx),
                            Ask::Definitions => _ = this.open_code_nav(&key, offset, false, cx),
                            Ask::Project => _ = this.find_definition_in_project(&key, offset, cx),
                        }
                    }
                    cx.notify();
                });
            });
            true
        })
    }

    /// The key of the open tab whose buffer is `buffer`.
    fn key_of_buffer(&self, buffer: &WeakEntity<EditorState>, cx: &App) -> Option<String> {
        let id = buffer.entity_id();
        self.editor(cx)?
            .open
            .iter()
            .find(|file| file.buffer().is_some_and(|b| b.entity_id() == id))
            .map(|file| file.key())
    }

    /// Open the popover for the name at `offset` in the tab `key`: its occurrences, or its
    /// definitions. For an offset on no name the file defines, nothing opens and a popover already
    /// up closes. Returns whether one opened.
    pub fn open_code_nav(&mut self, key: &str, offset: usize, occurrences: bool, cx: &App) -> bool {
        self.cancel_popover_nav();
        self.code_nav = self.code_nav_for(key, offset, occurrences, cx);
        self.code_nav.is_some()
    }

    /// Open the occurrences popover for the name at `offset`. On a definition other files can
    /// name, the project answers, because the file alone would hide those references. A parameter,
    /// a local, or a use of a name the file defines stays in the file. A name the file does not
    /// define is asked of the project. Returns whether the popover opened.
    fn open_occurrences(&mut self, key: &str, offset: usize, caret: bool, cx: &App) -> bool {
        self.on_shared_definition(key, offset, cx)
            && self.find_occurrences_in_project(key, offset, caret, cx)
            || self.open_code_nav(key, offset, true, cx)
            || self.find_occurrences_in_project(key, offset, caret, cx)
    }

    /// Whether `offset` is on the name of a definition the project's symbol table also holds.
    fn on_shared_definition(&self, key: &str, offset: usize, cx: &App) -> bool {
        self.file(key, cx).is_some_and(|file| {
            file.buffer().is_some_and(|buffer| {
                let text = buffer.read(cx).text().to_string();
                shared_definition(&text, &kubiq_code::extension(&file.path), offset)
            })
        })
    }

    fn code_nav_for(
        &self,
        key: &str,
        offset: usize,
        occurrences: bool,
        cx: &App,
    ) -> Option<CodeNav> {
        let project = self.project(cx)?;
        let file = self.file(key, cx)?;
        let state = file.buffer()?.read(cx);
        let ext = kubiq_code::extension(&file.path);
        let text = state.text().to_string();
        let local = kubiq_code::resolve_local(&text, &ext, offset)?;
        let word = local
            .occurrence_at(offset)
            .map_or(offset..offset, |o| o.range.clone());
        let list = match occurrences {
            true => local.occurrences.clone(),
            false => local.definition_occurrences(),
        };
        let defs = kubiq_code::extract(&text, &ext);
        let rows = kubiq_code::nav_lines(&text, &local.name, &list, &defs, NAV_POPOVER_ROWS);
        let what = match occurrences {
            true => "Occurrences",
            false => "Definitions",
        };
        let title = match list.len() > NAV_POPOVER_ROWS {
            true => format!(
                "{what} of {}: first {NAV_POPOVER_ROWS} of {}",
                local.name,
                list.len()
            ),
            false => format!("{what} of {}: {}", local.name, list.len()),
        };
        Some(CodeNav {
            project,
            key: key.to_string(),
            title,
            list: NavList::Local(rows),
            selected: 0,
            word,
            scroll: state.scroll_offset(),
        })
    }

    /// The popover of the tab `key`, when it is still good for what the buffer shows: the same
    /// project, and the scroll it opened at. A stale popover is not drawn and binds no key.
    pub fn code_nav_live(&self, key: &str, buffer: &EditorState, cx: &App) -> Option<&CodeNav> {
        let project = self.project(cx);
        self.code_nav.as_ref().filter(|nav| {
            nav.key == key && Some(nav.project) == project && nav.scroll == buffer.scroll_offset()
        })
    }

    /// Close the popover, and stop a definition lookup still waiting, when `stale` says so of the
    /// project and tab key it belongs to. The tab, project and edit hooks call this.
    pub(super) fn drop_code_nav_if(&mut self, stale: impl Fn(ProjectId, &str) -> bool) {
        if self
            .code_nav
            .as_ref()
            .is_some_and(|nav| stale(nav.project, &nav.key))
        {
            self.cancel_popover_nav();
            self.code_nav = None;
        }
        if self
            .nav_pending
            .as_ref()
            .is_some_and(|pending| stale(pending.project, &pending.key))
        {
            self.cancel_nav_pending();
        }
    }

    /// Stop a definition lookup not answered yet. Any other navigation calls this, so a late
    /// answer never jumps unasked.
    pub(crate) fn cancel_nav_pending(&mut self) {
        if let Some(pending) = self.nav_pending.take() {
            self.cancel_nav(pending.project, pending.nav_id);
        }
    }

    /// The window's project is now `project` (or none): every nav request and list of another
    /// project goes — the popover, a pending lookup, the References panel's query and the
    /// navigator's symbols request.
    pub(super) fn drop_nav_off_project(&mut self, project: Option<ProjectId>) {
        self.drop_code_nav_if(|of, _| Some(of) != project);
        if let Some(query) = self
            .references
            .query
            .take_if(|query| Some(query.project) != project)
            && !query.finished
        {
            self.cancel_nav(query.project, query.nav_id);
        }
        if let Some((nav_id, of, _)) = self
            .symbols
            .asked
            .take_if(|(_, of, _)| Some(*of) != project)
        {
            self.cancel_nav(of, nav_id);
        }
    }

    /// Stop what the popover is waiting on: a references search still streaming into it, and a
    /// definition lookup not answered yet. A new gesture and a closed popover both end them.
    fn cancel_popover_nav(&mut self) {
        let running = self
            .code_nav
            .as_ref()
            .and_then(|nav| nav.list.running())
            .map(|hits| (hits.project, hits.nav_id));
        let pending = self
            .nav_pending
            .take()
            .map(|pending| (pending.project, pending.nav_id));
        for (project, nav_id) in running.into_iter().chain(pending) {
            self.cancel_nav(project, nav_id);
        }
    }

    /// Stop one request. It names its project, which is how the window reaches the host serving it.
    fn cancel_nav(&self, project: ProjectId, nav_id: NavId) {
        self.bus.send(Message::CancelNav {
            pane_id: self.nav_pane,
            nav_id,
            project_id: project,
        });
    }

    /// `secondary`+`shift`+click: the occurrences of the name under the pointer — in the file
    /// when the file defines it, across the project otherwise. Returns whether the popover opened.
    /// Only then does the buffer take the keyboard, which the popover's keys need, and only then
    /// is the click kept from the buffer.
    pub fn code_nav_click(
        &mut self,
        key: &str,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(buffer) = self.file(key, cx).and_then(|file| file.buffer()).cloned() else {
            return false;
        };
        let opened = offset_at(buffer.read(cx), position)
            .is_some_and(|offset| self.open_occurrences(key, offset, false, cx));
        if opened {
            buffer.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
        opened
    }

    /// `shift-F12`: the occurrences of the name at the caret.
    pub fn code_nav_at_caret(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(offset) = self
            .file(key, cx)
            .and_then(|file| file.buffer())
            .map(|buffer| buffer.read(cx).cursor())
        else {
            return;
        };
        self.open_occurrences(key, offset, true, cx);
        cx.notify();
    }

    /// The identifier at `offset` in the tab `key`, when it can be asked about across the
    /// project: the tab is a project file, and the offset is on a name. A pointer counts only on a
    /// character of the name, a caret also just after it.
    fn name_at(&self, key: &str, offset: usize, caret: bool, cx: &App) -> Option<NameAt> {
        let project = self.project(cx)?;
        let file = self.file(key, cx)?;
        if file.guest || file.untitled {
            return None;
        }
        let state = file.buffer()?.read(cx);
        let text = state.text().to_string();
        let ext = kubiq_code::extension(&file.path);
        let token = kubiq_code::symbol_at(&text, &ext, offset)?;
        let on = token.start <= offset && (offset < token.end || caret && offset == token.end);
        if !on {
            return None;
        }
        Some(NameAt {
            project,
            path: file.path.clone(),
            name: token.name,
            word: token.start..token.end,
            text,
            ext,
            scroll: state.scroll_offset(),
        })
    }

    /// Go to definition of a name the buffer does not define: ask the host. The answer lands in
    /// [`Self::receive_nav`]. Returns whether a request went out.
    pub fn find_definition_in_project(&mut self, key: &str, offset: usize, cx: &App) -> bool {
        self.cancel_popover_nav();
        self.code_nav = None;
        let Some(at) = self.name_at(key, offset, true, cx) else {
            return false;
        };
        let (kind_hint, receiver, qualifier) = hints(&at.text, &at.ext, at.word.clone());
        let caret = self.caret_of(key, cx);
        let nav_id = NavId::generate();
        self.bus.send(Message::FindDefinition {
            pane_id: self.nav_pane,
            nav_id,
            project_id: at.project,
            path: at.path,
            name: at.name.clone(),
            kind_hint,
            receiver,
            qualifier,
        });
        self.nav_pending = Some(PendingDefinition {
            nav_id,
            project: at.project,
            key: key.to_string(),
            name: at.name,
            word: at.word,
            caret,
        });
        true
    }

    /// The caret offset in the tab `key`, or 0 for a tab with no buffer.
    fn caret_of(&self, key: &str, cx: &App) -> usize {
        self.file(key, cx)
            .and_then(|file| file.buffer())
            .map_or(0, |buffer| buffer.read(cx).cursor())
    }

    /// The occurrences of a name the buffer does not define, across the project: the popover
    /// opens at once and fills as the batches arrive. Returns whether it opened.
    pub fn find_occurrences_in_project(
        &mut self,
        key: &str,
        offset: usize,
        caret: bool,
        cx: &App,
    ) -> bool {
        self.cancel_popover_nav();
        self.code_nav = None;
        let Some(at) = self.name_at(key, offset, caret, cx) else {
            return false;
        };
        let nav_id = NavId::generate();
        self.bus.send(Message::FindReferences {
            pane_id: self.nav_pane,
            nav_id,
            project_id: at.project,
            name: at.name.clone(),
            text_matches: false,
        });
        let mut hits = ProjectHits::new(nav_id, at.project, at.name, false);
        hits.lead_with(at.path);
        self.code_nav = Some(CodeNav {
            project: at.project,
            key: key.to_string(),
            title: occurrences_title(&hits),
            list: NavList::Occurrences(hits),
            selected: 0,
            word: at.word,
            scroll: at.scroll,
        });
        true
    }

    pub fn code_nav_move(&mut self, down: bool, cx: &mut Context<Self>) {
        if let Some(nav) = self.code_nav.as_mut()
            && nav.list.picks() > 0
        {
            let last = nav.list.picks() - 1;
            nav.selected = match down {
                true => (nav.selected + 1).min(last),
                false => nav.selected.saturating_sub(1),
            };
            cx.notify();
        }
    }

    pub fn close_code_nav(&mut self, cx: &mut Context<Self>) {
        self.cancel_popover_nav();
        if self.code_nav.take().is_some() {
            cx.notify();
        }
    }

    /// Go to one row. A row in the same buffer selects its range there. A row in the project goes
    /// through [`Self::navigate`]. Either way the jump is recorded.
    pub fn code_nav_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_popover_nav();
        let Some(nav) = self.code_nav.take() else {
            return;
        };
        cx.notify();
        match nav.list {
            NavList::Local(rows) => {
                let Some(row) = rows.get(index) else {
                    return;
                };
                let Some(buffer) = self
                    .file(&nav.key, cx)
                    .and_then(|file| file.buffer())
                    .cloned()
                else {
                    return;
                };
                buffer.update(cx, |state, cx| {
                    state.set_selected_range(row.range.clone(), cx);
                    state.focus(window, cx);
                });
                self.record_jump(cx);
            }
            NavList::Definitions(targets) => {
                if let Some(target) = targets.get(index) {
                    let len = target.name.len();
                    self.goto_nav_place(
                        nav.project,
                        &target.path,
                        target.line,
                        target.col,
                        len,
                        cx,
                    );
                }
            }
            NavList::Occurrences(hits) => {
                if let Some(hit) = hits.shown(NAV_POPOVER_ROWS).nth(index) {
                    let len = hit.range.1.saturating_sub(hit.range.0) as usize;
                    self.goto_nav_place(nav.project, &hit.path, hit.line, hit.col, len, cx);
                }
            }
        }
    }

    /// The popover's footer row (`alt-enter`): its occurrences, all of them, in the References
    /// panel. The stream keeps running into the panel.
    pub fn code_nav_show_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(nav) = self.code_nav.take() else {
            return;
        };
        let NavList::Occurrences(hits) = nav.list else {
            self.code_nav = Some(nav);
            return;
        };
        // The panel shows text matches and the popover did not ask for them: ask again.
        if self.references.show_text {
            if !hits.finished {
                self.cancel_nav(hits.project, hits.nav_id);
            }
            self.find_references(hits.project, hits.name, cx);
        } else {
            self.set_references_query(hits);
        }
        self.reveal_references(window, cx);
    }

    /// Give the spot the window is on now its own history entry, so `ctrl--` comes back to the
    /// spot before the jump. A jump stays in one file, which `settle_nav` alone would fold into
    /// the entry already there.
    fn record_jump(&mut self, cx: &App) {
        if let Some(dest) = self.current_destination(cx) {
            self.nav.jump(dest);
        }
    }

    /// Go to a place the host named: the file at the line, through [`Self::navigate`], which
    /// records it. When the file is open already, the name itself is selected too.
    pub fn goto_nav_place(
        &mut self,
        project: ProjectId,
        path: &str,
        line: u32,
        col: u32,
        len: usize,
        cx: &mut Context<Self>,
    ) {
        let key = tab_key(path, Subject::File);
        self.open_search_hit(
            Destination {
                project,
                view: View::Ide { key: key.clone() },
                lens: None,
                workspace: None,
                locus: Some(Locus::Line { line }),
            },
            cx,
        );
        // `navigate` sends a place in a project another window holds to that window. This
        // window's buffer of the same path is another project's file.
        if self.project(cx) != Some(project) {
            return;
        }
        let Some(buffer) = self.file(&key, cx).and_then(|file| file.buffer()).cloned() else {
            return;
        };
        let text = buffer.read(cx).value().to_string();
        let start = crate::state::nav::offset_of_line(&text, line) + col as usize;
        let end = start + len;
        if end <= text.len() && text.is_char_boundary(start) && text.is_char_boundary(end) {
            buffer.update(cx, |state, cx| state.set_selected_range(start..end, cx));
        }
    }

    // ── The References panel ────────────────────────────────────

    /// Ask for every occurrence of `name` in `project`, into the References panel. The query on
    /// screen before it is replaced, and stopped when it is still running.
    pub fn find_references(&mut self, project: ProjectId, name: String, cx: &mut Context<Self>) {
        let text_matches = self.references.show_text;
        let nav_id = NavId::generate();
        self.bus.send(Message::FindReferences {
            pane_id: self.nav_pane,
            nav_id,
            project_id: project,
            name: name.clone(),
            text_matches,
        });
        self.set_references_query(ProjectHits::new(nav_id, project, name, text_matches));
        cx.notify();
    }

    fn set_references_query(&mut self, query: ProjectHits) {
        if let Some(old) = self.references.query.as_ref().filter(|old| !old.finished) {
            self.cancel_nav(old.project, old.nav_id);
        }
        self.references.query = Some(query);
    }

    /// Bring the References panel on screen.
    pub fn reveal_references(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_presentation();
        let panel = self.panel(PanelKind::References, cx);
        dock::reveal(
            &self.dock.clone(),
            &panel,
            PanelKind::References.home(),
            window,
            cx,
        );
        cx.notify();
    }

    pub fn open_references(
        &mut self,
        _: &OpenReferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reveal_references(window, cx);
    }

    /// Flip one of the panel's role filters. Text matches turned on for a query that did not ask
    /// for them asks again.
    pub fn toggle_references_role(&mut self, role: NavRole, cx: &mut Context<Self>) {
        let refs = &mut self.references;
        match role {
            NavRole::Definition => refs.show_definitions = !refs.show_definitions,
            NavRole::Reference => refs.show_references = !refs.show_references,
            NavRole::Text => refs.show_text = !refs.show_text,
        }
        let again = self
            .references
            .query
            .as_ref()
            .filter(|query| self.references.show_text && !query.text_matches)
            .map(|query| (query.project, query.name.clone()));
        if let Some((project, name)) = again {
            self.find_references(project, name, cx);
        }
        cx.notify();
    }

    /// F4 and shift-F4: go to the next or previous hit in the References panel, in the order and
    /// under the filters the panel draws. The file opens through [`Self::goto_nav_place`], which
    /// records the jump, and the panel marks the row and scrolls to it. A no-op while the panel
    /// holds no hit. The Search panel binds no F4, so there is no tie to break.
    pub fn step_references(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(project) = self.references.query.as_ref().map(|query| query.project) else {
            return;
        };
        let Some(hit) = self.references.step(forward, SHOWN_HITS) else {
            return;
        };
        let (path, line, col) = (hit.path.clone(), hit.line, hit.col);
        let len = hit.range.1.saturating_sub(hit.range.0) as usize;
        self.references.current = Some((path.clone(), line, col));
        self.references.scroll_to_current.set(true);
        self.goto_nav_place(project, &path, line, col, len, cx);
        cx.notify();
    }

    // ── The outline's right-click menu ──────────────────────────

    pub fn open_outline_menu(&mut self, name: String, at: (f32, f32), cx: &mut Context<Self>) {
        self.outline_menu = Some(OutlineMenu {
            name,
            x: at.0,
            y: at.1,
        });
        self.open_menu(MenuId::OutlineRow, cx);
    }

    pub fn dismiss_outline_menu(&mut self, cx: &mut Context<Self>) {
        self.outline_menu = None;
        if self.workbench.open_menu == Some(MenuId::OutlineRow) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// The menu's one row, "Find occurrences": the References panel for that name.
    pub fn pick_outline_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.outline_menu.take();
        self.dismiss_outline_menu(cx);
        let (Some(menu), Some(project)) = (menu, self.project(cx)) else {
            return;
        };
        self.find_references(project, menu.name, cx);
        self.reveal_references(window, cx);
    }

    // ── The navigator's project symbols ─────────────────────────

    /// "Go to symbol in project": the navigator, on `#`.
    pub fn go_to_symbol(&mut self, _: &GoToSymbol, window: &mut Window, cx: &mut Context<Self>) {
        self.command_input
            .clone()
            .update(cx, |state, cx| state.set_value("#", window, cx));
        self.open_navigator(&OpenNavigator, window, cx);
        self.retype_navigator("#".to_string(), cx);
    }

    /// The project and the symbol query the navigator holds, when its query starts with `#`.
    pub(super) fn symbols_query(&self, cx: &App) -> Option<(ProjectId, String)> {
        let query = self
            .navigator
            .as_ref()?
            .query
            .trim_start()
            .strip_prefix('#')?
            .trim()
            .to_string();
        Some((self.project(cx)?, query))
    }

    /// Whether the symbols for this query are on hand or on their way.
    fn symbols_known(&self, project: ProjectId, query: &str) -> bool {
        let answered = self
            .symbols
            .answered
            .as_ref()
            .is_some_and(|(p, q)| *p == project && q == query);
        let asked = self
            .symbols
            .asked
            .as_ref()
            .is_some_and(|(_, p, q)| *p == project && q == query);
        answered || asked
    }

    /// Ask for the project's symbols when the navigator's query starts with `#`, once the typing
    /// has paused for [`SYMBOLS_DEBOUNCE`]. A query answered or in flight is not asked again.
    pub(super) fn ask_symbols(&mut self, cx: &mut Context<Self>) {
        self.symbols.generation = self.symbols.generation.wrapping_add(1);
        let Some((project, query)) = self.symbols_query(cx) else {
            return;
        };
        if self.symbols_known(project, &query) {
            return;
        }
        let token = self.symbols.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SYMBOLS_DEBOUNCE).await;
            let _ = this.update(cx, |this, cx| {
                if this.symbols.generation == token {
                    this.send_symbols(cx);
                }
            });
        })
        .detach();
    }

    /// Send the symbols request for the navigator's query now. A request still running for an
    /// older query is stopped.
    fn send_symbols(&mut self, cx: &App) {
        let Some((project, query)) = self.symbols_query(cx) else {
            return;
        };
        if self.symbols_known(project, &query) {
            return;
        }
        self.stop_symbols();
        let nav_id = NavId::generate();
        self.bus.send(Message::ProjectSymbols {
            pane_id: self.nav_pane,
            nav_id,
            project_id: project,
            query: query.clone(),
        });
        self.symbols.asked = Some((nav_id, project, query));
    }

    /// The navigator closed: a symbols request waiting on its pause or on the host is stopped.
    pub(super) fn stop_symbols(&mut self) {
        self.symbols.generation = self.symbols.generation.wrapping_add(1);
        if let Some((nav_id, project, _)) = self.symbols.asked.take() {
            self.cancel_nav(project, nav_id);
        }
    }

    // ── Replies ─────────────────────────────────────────────────

    /// The nav family's replies. Each one names the request it answers. A reply for a request the
    /// window no longer holds is dropped, on the search family's discipline.
    ///
    /// Answers with the message when it belongs to another family.
    pub(super) fn receive_nav(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::DefinitionsFound {
                nav_id,
                candidates,
                partial,
                ..
            } => {
                let pending = self.nav_pending.take_if(|p| p.nav_id == nav_id);
                match pending {
                    Some(pending) => self.definitions_found(pending, candidates, partial, cx),
                    None => tracing::debug!(nav = %nav_id, "definitions for no request; dropped"),
                }
            }
            Message::ReferencesBatch { nav_id, hits, .. } => {
                match self.hits_for(nav_id) {
                    Some(list) => list.extend(hits),
                    None => tracing::debug!(nav = %nav_id, "occurrences for no request; dropped"),
                }
                self.retitle_code_nav();
                cx.notify();
            }
            Message::ReferencesFinished {
                nav_id, truncated, ..
            } => {
                if let Some(list) = self.hits_for(nav_id) {
                    list.finished = true;
                    list.truncated = truncated;
                }
                self.retitle_code_nav();
                cx.notify();
            }
            Message::SymbolsListed {
                nav_id, symbols, ..
            } => {
                if let Some((_, project, query)) =
                    self.symbols.asked.take_if(|(id, ..)| *id == nav_id)
                {
                    self.symbols.answered = Some((project, query));
                    self.symbols.symbols = symbols;
                    cx.notify();
                }
            }
            other => return Some(other),
        }
        None
    }

    /// The occurrence list a reply belongs to: the popover's, or the References panel's.
    fn hits_for(&mut self, nav_id: NavId) -> Option<&mut ProjectHits> {
        let popover = self.code_nav.as_mut().and_then(|nav| match &mut nav.list {
            NavList::Occurrences(hits) if hits.nav_id == nav_id => Some(hits),
            _ => None,
        });
        match popover {
            Some(hits) => Some(hits),
            None => self.references.live(nav_id),
        }
    }

    fn retitle_code_nav(&mut self) {
        if let Some(nav) = self.code_nav.as_mut()
            && let NavList::Occurrences(hits) = &nav.list
        {
            nav.title = occurrences_title(hits);
        }
    }

    /// One candidate is a jump. Several are a popover to choose from. None is the same popover,
    /// saying so, which the next click or key takes away. `partial` (the host left files unread)
    /// is said in the title, because a definition may be missing.
    fn definitions_found(
        &mut self,
        pending: PendingDefinition,
        candidates: Vec<kubiq_proto::nav::NavTarget>,
        partial: bool,
        cx: &mut Context<Self>,
    ) {
        if self.project(cx) != Some(pending.project) {
            return;
        }
        // The answer is for the spot the gesture was made at. A tab switch, a caret move or an
        // edit that changed the name since then makes it stale: it is dropped, not jumped to.
        let active = self
            .editor(cx)
            .and_then(|editor| editor.active_file())
            .map(|file| file.key());
        let still = active.as_deref() == Some(pending.key.as_str())
            && self
                .file(&pending.key, cx)
                .and_then(|file| file.buffer())
                .is_some_and(|buffer| {
                    let state = buffer.read(cx);
                    state.cursor() == pending.caret
                        && state
                            .text()
                            .try_slice(pending.word.clone())
                            .is_ok_and(|word| word == pending.name.as_str())
                });
        if !still {
            tracing::debug!(nav = %pending.nav_id, "definitions for a spot that moved; dropped");
            return;
        }
        if let [one] = candidates.as_slice() {
            let len = one.name.len();
            self.goto_nav_place(pending.project, &one.path, one.line, one.col, len, cx);
            return;
        }
        let Some(scroll) = self
            .file(&pending.key, cx)
            .and_then(|file| file.buffer())
            .map(|buffer| buffer.read(cx).scroll_offset())
        else {
            return;
        };
        let mut title = match candidates.len() {
            0 => format!("No definition of {} found", pending.name),
            n => format!("Definitions of {}: {n}", pending.name),
        };
        if partial {
            title.push_str(" (project partly read)");
        }
        self.code_nav = Some(CodeNav {
            project: pending.project,
            key: pending.key,
            title,
            list: NavList::Definitions(candidates),
            selected: 0,
            word: pending.word,
            scroll,
        });
        cx.notify();
    }
}

/// The popover's title over a streamed list.
fn occurrences_title(hits: &ProjectHits) -> String {
    let n = hits.len();
    let name = &hits.name;
    if n == 0 && !hits.finished {
        return format!("Occurrences of {name}: searching\u{2026}");
    }
    let tail = match (hits.finished, hits.truncated) {
        (false, _) => "\u{2026}",
        (true, true) => ", truncated",
        (true, false) => "",
    };
    match n > NAV_POPOVER_ROWS {
        true => format!("Occurrences of {name}: first {NAV_POPOVER_ROWS} of {n}{tail}"),
        false => format!("Occurrences of {name}: {n}{tail}"),
    }
}

/// Whether `offset` is on the name of a definition [`kubiq_code::symbols`] lists: a function, a
/// type, a method, a constant. A parameter or a local variable is not one.
fn shared_definition(text: &str, ext: &str, offset: usize) -> bool {
    let Some(token) = kubiq_code::symbol_at(text, ext, offset) else {
        return false;
    };
    let before = &text[..token.start];
    let line = before.matches('\n').count() as u32 + 1;
    let col = (token.start - before.rfind('\n').map_or(0, |at| at + 1)) as u32;
    kubiq_code::symbols(text, ext)
        .iter()
        .any(|symbol| symbol.line == line && symbol.col == col)
}

/// What the syntax around a name says to the host's definition lookup, best effort and from the
/// text alone: the kind of position, the receiver and the qualifier.
///
/// - **Kind.** A name followed by `(` or `!` is a call. A capitalised name, or one after a single
///   `:` or a return type's `->`, is a type. Anything else is `Any`.
/// - **Qualifier.** The name before `::` in `Foo::bar`, or a capitalised name before `.` or `->`
///   (`Foo.bar`, `Foo->bar`). A lower-case name before `.` is a value of an unknown type, and says
///   nothing.
/// - **Receiver.** For `self.bar`, `this.bar`, `Self::bar` or `$this->bar`, the type the gesture
///   is inside of.
fn hints(text: &str, ext: &str, word: Range<usize>) -> (KindHint, Option<String>, Option<String>) {
    let name = &text[word.clone()];
    let after = text[word.end..].trim_start_matches([' ', '\t']);
    let before = text[..word.start].trim_end_matches([' ', '\t']);
    let name_char = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // The separator before the name, and the name before the separator.
    let (sep, owner) = ["::", "?.", "->", "."]
        .iter()
        .find_map(|sep| {
            let head = before.strip_suffix(sep)?.trim_end_matches([' ', '\t']);
            let start = head
                .char_indices()
                .rev()
                .take_while(|(_, c)| name_char(*c))
                .last()
                .map_or(head.len(), |(i, _)| i);
            Some((*sep, &head[start..]))
        })
        .unwrap_or(("", ""));
    let capital = |s: &str| s.chars().next().is_some_and(char::is_uppercase);
    let return_type = sep == "->" && owner.is_empty();
    let call = after.starts_with('(') || after.starts_with('!') && !after.starts_with("!=");
    let kind = if call {
        KindHint::Call
    } else if capital(name) || return_type || before.ends_with(':') && !before.ends_with("::") {
        KindHint::Type
    } else {
        KindHint::Any
    };
    let this = matches!(owner, "self" | "this" | "Self" | "$this");
    let receiver = this
        .then(|| enclosing_type(text, ext, word.start))
        .flatten();
    let qualifier = match sep {
        _ if this || owner.is_empty() => None,
        "::" => Some(owner.to_string()),
        _ if capital(owner) => Some(owner.to_string()),
        _ => None,
    };
    (kind, receiver, qualifier)
}

/// The type a byte offset is inside of: the innermost class, interface or type around it, or the
/// container of the method or function around it (a Rust `impl` block's type).
fn enclosing_type(text: &str, ext: &str, offset: usize) -> Option<String> {
    use kubiq_code::DefKind;
    let line = text[..offset].matches('\n').count() as u32 + 1;
    let defs = kubiq_code::extract(text, ext);
    // Parsed only when a method or function needs its container. The two lists are cut under
    // different limits, so a symbol is matched by name and line, not by index.
    let mut symbols: Option<Vec<kubiq_code::Symbol>> = None;
    let mut at = kubiq_code::enclosing_index(&defs, line)?;
    loop {
        let def = defs.get(at)?;
        match def.kind {
            DefKind::Class | DefKind::Interface | DefKind::Type => return Some(def.name.clone()),
            DefKind::Method | DefKind::Function => {
                let container = symbols
                    .get_or_insert_with(|| kubiq_code::symbols(text, ext))
                    .iter()
                    .find(|s| s.name == def.name && s.line == def.line)
                    .and_then(|s| s.container.clone());
                if container.is_some() {
                    return container;
                }
            }
            _ => {}
        }
        at = def.parent?;
    }
}

/// The byte offset of the character under `position`, in window coordinates. `None` for a point
/// on no character: the gutter, past the end of a line, below the text.
///
/// The component's own mapping is private, and `character_index_for_point` is an input method
/// helper that ignores the line offsets and the scroll. So this asks `range_to_bounds` where each
/// caret position of the lines on screen is painted. That answer already holds the scroll, the
/// gutter, soft wrap and folds. Only the one line under the pointer is walked character by
/// character.
fn offset_at(state: &EditorState, position: Point<Pixels>) -> Option<usize> {
    let line_height = state.line_height()?;
    let text = state.text();
    let caret = |offset: usize| state.range_to_bounds(&(offset..offset)).map(|b| b.origin);
    let on_row = |top: Pixels| top <= position.y && position.y < top + line_height;
    for row in state.visible_row_range()? {
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);
        let (Some(first), Some(last)) = (caret(start), caret(end)) else {
            continue;
        };
        // A line inside a fold is not laid out, and both its ends land on the next line drawn.
        if start < end && first == last {
            continue;
        }
        if position.y < first.y || position.y >= last.y + line_height {
            continue;
        }
        let mut at = start;
        for c in text.slice_line(row).chars() {
            let next = at + c.len_utf8();
            if let (Some(left), Some(right)) = (caret(at), caret(next))
                && on_row(left.y)
                && left.x <= position.x
                // The last character of a wrapped row ends where the next row starts.
                && (position.x < right.x || right.y != left.y)
            {
                return Some(at);
            }
            at = next;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, needle: &str) -> Range<usize> {
        let start = text.find(needle).unwrap();
        start..start + needle.len()
    }

    #[test]
    fn a_call_and_a_type_are_told_apart() {
        let text = "fn f(p: Point) -> Size { area(p); p.len() }";
        assert_eq!(hints(text, "rs", at(text, "area")).0, KindHint::Call);
        assert_eq!(hints(text, "rs", at(text, "Point")).0, KindHint::Type);
        assert_eq!(hints(text, "rs", at(text, "Size")).0, KindHint::Type);
        assert_eq!(hints(text, "rs", at(text, "p)")).0, KindHint::Any);
    }

    #[test]
    fn a_qualifier_is_a_path_or_a_capitalised_owner() {
        let text = "fn f() { Point::new(); Geom.area(); shape.area(); }";
        let new = at(text, "new");
        assert_eq!(hints(text, "rs", new).2.as_deref(), Some("Point"));
        let start = text.find(".area").unwrap() + 1;
        assert_eq!(
            hints(text, "rs", start..start + 4).2.as_deref(),
            Some("Geom")
        );
        let start = text.rfind(".area").unwrap() + 1;
        assert_eq!(hints(text, "rs", start..start + 4).2, None);
    }

    #[test]
    fn a_definition_other_files_can_name_is_told_from_a_local() {
        let text = "fn area(width: u32) -> u32 {\n    let dx = width;\n    dx\n}\nfn main() {\n    area(2);\n}\n";
        let on = |needle| shared_definition(text, "rs", at(text, needle).start);
        assert!(on("area"));
        assert!(on("main"));
        assert!(!on("width"), "a parameter");
        assert!(!on("dx"), "a local");
        assert!(!on("area(2)"), "a reference");
        // A caret just after the name is on it.
        assert!(shared_definition(text, "rs", at(text, "area").end));
    }

    #[test]
    fn self_is_the_impl_type() {
        let text = "struct Point;\nimpl Point {\n    fn a(&self) {\n        self.b();\n    }\n}\n";
        let (kind, receiver, qualifier) =
            hints(text, "rs", at(text, "b()").start..at(text, "b()").start + 1);
        assert_eq!(kind, KindHint::Call);
        assert_eq!(receiver.as_deref(), Some("Point"));
        assert_eq!(qualifier, None);
    }
}
