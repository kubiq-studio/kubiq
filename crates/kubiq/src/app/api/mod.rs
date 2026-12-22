//! The API mode's wire: what a gesture asks of the host, and where each answer lands.
//!
//! Every `Message::Api` is sent from this module and its children, through [`AppState::ask_api`],
//! and [`AppState::receive_api`] is the one place the answers arrive. The screens in `ui/api/` call
//! the methods here and never reach `self.bus`.

use super::*;
use crate::state::api::tab::{FileLoad, Viewing};
use crate::state::api::{
    ApiAction, ApiDialog, ApiMenu, ApiState, MenuOwner, NameFor, Node, Restoring, api_key, body,
    moved_path,
};
use crate::state::settings::Status;
use gpui::ClipboardItem;
use kubiq_http::edit::Edit;
use kubiq_proto::api::{ApiEvent, ApiFile, ApiRequest, NewItem};
use kubiq_proto::ids::ApiSourceId;

mod settings;
mod tab;
mod widgets;

/// A one-line input with its text in it.
fn text_input(
    window: &mut Window,
    cx: &mut Context<AppState>,
    placeholder: &str,
    value: &str,
) -> Entity<InputState> {
    let placeholder = placeholder.to_string();
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    if !value.is_empty() {
        let value = value.to_string();
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    state
}

impl AppState {
    /// The API sources of the project on screen.
    pub fn api(&self, cx: &App) -> Option<&ApiState> {
        self.open_project(cx).map(|open| &open.api)
    }

    pub fn api_mut(&mut self, cx: &App) -> Option<&mut ApiState> {
        let id = self.project(cx)?;
        self.projects.get_mut(&id).map(|open| &mut open.api)
    }

    fn ask_api(&self, project: ProjectId, request: ApiRequest) {
        self.bus.send(Message::Api {
            project_id: project,
            request: Box::new(request),
        });
    }

    /// Ask for a new item. `restoring` is the tab whose text it takes.
    fn ask_api_create(
        &mut self,
        project: ProjectId,
        request: ApiRequest,
        restoring: Option<Restoring>,
    ) {
        if let Some(open) = self.projects.get_mut(&project) {
            open.api.creating.push_back(restoring);
        }
        self.ask_api(project, request);
    }

    // ── Arrival ─────────────────────────────────────────────────────

    /// Ask for a project's sources, once.
    fn ask_api_sources(&mut self, project: ProjectId) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if !open.api.requested {
            open.api.requested = true;
            self.ask_api(project, ApiRequest::Sources);
        }
    }

    /// Ask again for what a root that waited in the background did not hear.
    pub(super) fn refresh_api(&mut self, root: ProjectId) {
        let Some(open) = self.projects.get(&root).filter(|open| open.api.requested) else {
            return;
        };
        let sources: Vec<ApiSourceId> = open.api.sources.iter().map(|source| source.id).collect();
        self.ask_api(root, ApiRequest::Sources);
        for source in sources {
            self.ask_api(root, ApiRequest::Tree(source));
        }
    }

    /// The API mode's `on_enter`.
    pub(crate) fn ask_api_on_arrival(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.ask_api_sources(project);
        }
    }

    /// The APIs settings section's `on_show`: the section works in a project that has not opted
    /// into the mode, so nothing else will have asked. It looks for collections again.
    pub(crate) fn on_show_project_apis(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = self.editing_project() {
            self.ask_api_sources(project);
            self.ask_api(project, ApiRequest::Find);
        }
        cx.notify();
    }

    // ── The environment ─────────────────────────────────────────────

    /// The environment the project's requests use. A name that no source has any more is no
    /// environment.
    pub fn api_environment(&self, project: ProjectId) -> Option<String> {
        let open = self.projects.get(&project)?;
        let chosen = open.prefs.api_environment.as_ref()?;
        open.api
            .environments()
            .iter()
            .any(|choice| choice.name == *chosen)
            .then(|| chosen.clone())
    }

    /// Choose the environment, and keep the choice with the project.
    pub fn choose_api_environment(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(open) = self.projects.get_mut(&project) {
            open.prefs.api_environment = name;
        }
        self.store_prefs(project);
        self.api_ask_variables_of_all(project, None, cx);
        cx.notify();
    }

    // ── The tree ────────────────────────────────────────────────────

    /// Open or shut a row.
    pub fn toggle_api_node(&mut self, node: Node, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx)
            && !api.open.remove(&node)
        {
            api.open.insert(node);
        }
        cx.notify();
    }

    /// A press on a row: a request or an environment opens its tab, another row opens or shuts.
    pub fn click_api_row(&mut self, node: Node, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.selected = Some(node.clone());
        }
        match node {
            Node::Request(file) | Node::Environment(file) => {
                self.open_api_file(file, cx);
            }
            node => self.toggle_api_node(node, cx),
        }
    }

    pub fn dismiss_api_problem(&mut self, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.problem = None;
        }
        cx.notify();
    }

    // ── Menus ───────────────────────────────────────────────────────

    pub fn open_api_menu(&mut self, owner: MenuOwner, at: (f32, f32), cx: &mut Context<Self>) {
        let Some(api) = self.api_mut(cx) else {
            return;
        };
        if let MenuOwner::Row(node) = &owner {
            api.selected = Some(node.clone());
        }
        api.popover = None;
        api.menu_epoch = api.menu_epoch.wrapping_add(1);
        api.menu = Some(ApiMenu {
            epoch: api.menu_epoch,
            at,
            owner,
            cursor: None,
        });
        self.workbench.open_menu = Some(MenuId::Api);
        cx.notify();
    }

    /// Take the menu and the value popover down with the window's own `close_menu`.
    pub(crate) fn drop_api_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.menu = None;
            api.popover = None;
        }
    }

    /// The menu's own outside click, carrying the menu it was drawn for.
    pub fn dismiss_api_menu(&mut self, epoch: u64, cx: &mut Context<Self>) {
        let gone = self.api_mut(cx).is_some_and(|api| {
            if api.menu.as_ref().is_some_and(|menu| menu.epoch == epoch) {
                api.menu = None;
            }
            api.menu.is_none() && api.popover.is_none()
        });
        if gone && self.workbench.open_menu == Some(MenuId::Api) {
            self.workbench.open_menu = None;
        }
        cx.notify();
    }

    /// The keys of an open menu: the arrows move, Enter and Space pick, Escape closes. The button
    /// that opened it keeps the focus. `false` when no menu is open, or the key is not the menu's.
    pub fn api_menu_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.workbench.open_menu != Some(MenuId::Api) {
            return false;
        }
        let Some(api) = self.api_mut(cx) else {
            return false;
        };
        let Some(owner) = api.menu.as_ref().map(|menu| menu.owner.clone()) else {
            return false;
        };
        let entries = api.entries(&owner);
        let Some(menu) = api.menu.as_mut() else {
            return false;
        };
        let stop = |at: &usize| entries[*at] != ApiAction::Separator;
        match key {
            "down" => {
                let from = menu.cursor.map_or(0, |at| at + 1);
                menu.cursor = (from..entries.len()).find(stop).or(menu.cursor);
            }
            "up" => {
                // The entries can be fewer than when the cursor was put.
                let to = menu.cursor.unwrap_or(entries.len()).min(entries.len());
                menu.cursor = (0..to).rev().find(stop).or(menu.cursor);
            }
            "enter" | "space" => {
                if let Some(at) = menu.cursor {
                    self.pick_api_action(at, window, cx);
                }
            }
            "escape" => self.close_menu(cx),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Act on the entry the menu drew at `index`.
    pub fn pick_api_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.api_mut(cx) else {
            return;
        };
        let Some(menu) = api.menu.take() else {
            return;
        };
        let entries = api.entries(&menu.owner);
        self.workbench.open_menu = None;
        cx.notify();
        let Some(action) = entries.into_iter().nth(index) else {
            return;
        };
        match menu.owner {
            MenuOwner::Tab(key)
            | MenuOwner::Method(key)
            | MenuOwner::Example(key)
            | MenuOwner::Body(key)
            | MenuOwner::Auth(key) => self.act_on_api_tab(&key, action, window, cx),
            MenuOwner::Add => {
                let node = self.api(cx).and_then(|api| {
                    api.selected
                        .clone()
                        .or_else(|| api.sources.first().map(|source| Node::Source(source.id)))
                });
                self.act_on_api_node(node, action, window, cx);
            }
            MenuOwner::Row(node) => self.act_on_api_node(Some(node), action, window, cx),
        }
    }

    /// An entry of the section's menus. `node` is the row it writes beside.
    fn act_on_api_node(
        &mut self,
        node: Option<Node>,
        action: ApiAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if action == ApiAction::AddSource {
            self.open_api_settings(cx);
            self.open_api_form(None, window, cx);
            return;
        }
        let (Some(project), Some(node)) = (self.project(cx), node) else {
            return;
        };
        match action {
            ApiAction::Open => self.click_api_row(node, cx),
            ApiAction::New(item) => {
                self.ask_api_name(
                    NameFor::New {
                        source: node.source(),
                        folder: node.folder().to_string(),
                        item,
                        text: None,
                    },
                    "",
                    window,
                    cx,
                );
            }
            ApiAction::PasteCurl => self.paste_api_curl(node, window, cx),
            ApiAction::Clone => {
                if let Some(file) = node.file().cloned() {
                    self.clone_api_request(file, cx);
                }
            }
            ApiAction::Rename => {
                let Some(file) = node.file().cloned() else {
                    return;
                };
                // The host writes the name into the file, and the tab has other changes for it.
                let dirty = matches!(node, Node::Environment(_))
                    && self
                        .api(cx)
                        .and_then(|api| api.tab(&api_key(&file)))
                        .is_some_and(|tab| tab.dirty());
                if dirty {
                    self.toast(
                        Status::Warning,
                        "Save the environment before you rename it.",
                        cx,
                    );
                    return;
                }
                let label = self.api_label(&node, cx);
                self.ask_api_name(NameFor::Rename(file), &label, window, cx);
            }
            ApiAction::Delete => {
                let label = self.api_label(&node, cx);
                if let Some(file) = node.file().cloned() {
                    self.raise_api_dialog(
                        ApiDialog::Delete {
                            file,
                            label,
                            folder: matches!(node, Node::Folder(_)),
                        },
                        cx,
                    );
                }
            }
            ApiAction::CopyPath => {
                if let Some(file) = node.file() {
                    cx.write_to_clipboard(ClipboardItem::new_string(file.path.clone()));
                    self.toast(Status::Ok, "Path copied.", cx);
                }
            }
            ApiAction::Refresh => self.ask_api(project, ApiRequest::Tree(node.source())),
            ApiAction::SourceSettings => {
                self.open_api_settings(cx);
                self.open_api_form(Some(node.source()), window, cx);
            }
            _ => {}
        }
    }

    /// Make a copy of a request beside it and open it. An open tab's text is copied as it is, with
    /// the changes that are not saved. Any other file is read first.
    pub fn clone_api_request(&mut self, file: ApiFile, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(api) = self.api_mut(cx) else {
            return;
        };
        let text = api
            .tab_of(&file)
            .filter(|tab| tab.request().is_some())
            .map(|tab| tab.text.clone());
        match text {
            Some(text) => self.create_api_clone(project, file, text, cx),
            None => {
                api.cloning = Some(file.clone());
                self.ask_api(project, ApiRequest::Open(file));
            }
        }
    }

    fn create_api_clone(
        &mut self,
        project: ProjectId,
        file: ApiFile,
        text: String,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get(&project) else {
            return;
        };
        let name = match kubiq_http::read::request(&text) {
            Ok(request) if !request.name.trim().is_empty() => request.name.trim().to_string(),
            Ok(_) => crate::state::api::file_stem(&file.path).to_string(),
            Err(reason) => {
                self.toast(
                    Status::Error,
                    &format!("The request cannot be cloned: {reason}"),
                    cx,
                );
                return;
            }
        };
        let request = ApiRequest::Create {
            source: file.source,
            folder: crate::state::api::folder_of(&file.path).to_string(),
            item: NewItem::Request,
            name: open.api.free_copy_name(&file, &name),
            text: Some(text),
        };
        self.ask_api_create(project, request, None);
    }

    /// The name a row shows.
    fn api_label(&self, node: &Node, cx: &App) -> String {
        self.api(cx)
            .and_then(|api| {
                api.rows()
                    .into_iter()
                    .find(|row| row.node == *node)
                    .map(|row| row.label)
            })
            .unwrap_or_default()
    }

    /// Make a request of the curl command on the clipboard.
    fn paste_api_curl(&mut self, node: Node, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = self.curl_on_clipboard(cx) else {
            return;
        };
        let name = request.name.clone();
        self.ask_api_name(
            NameFor::New {
                source: node.source(),
                folder: node.folder().to_string(),
                item: NewItem::Request,
                text: Some(kubiq_http::edit::write_request(&request)),
            },
            &name,
            window,
            cx,
        );
    }

    /// The curl command on the clipboard, parsed. A notice says why there is none.
    fn curl_on_clipboard(&mut self, cx: &mut Context<Self>) -> Option<kubiq_http::model::Request> {
        let text = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default();
        if !kubiq_http::curl::is_curl(&text) {
            self.toast(Status::Warning, "The clipboard has no curl command.", cx);
            return None;
        }
        match kubiq_http::curl::parse(&text) {
            Ok(request) => Some(request),
            Err(reason) => {
                self.toast(Status::Error, &reason, cx);
                None
            }
        }
    }

    // ── The dialog ──────────────────────────────────────────────────

    pub(super) fn raise_api_dialog(&mut self, dialog: ApiDialog, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.dialog = Some(dialog);
        }
        cx.notify();
    }

    pub fn close_api_dialog(&mut self, cx: &mut Context<Self>) {
        if let Some(api) = self.api_mut(cx) {
            api.dialog = None;
        }
        cx.notify();
    }

    /// Ask for a name, with `name` in the field.
    pub(super) fn ask_api_name(
        &mut self,
        what: NameFor,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = text_input(window, cx, "Name", name);
        cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => this.confirm_api_dialog(cx),
                // The button follows whether there is a name.
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        )
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.raise_api_dialog(ApiDialog::Name { what, input }, cx);
    }

    /// The dialog's yes.
    pub fn confirm_api_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(dialog) = self.api(cx).and_then(|api| api.dialog.clone()) else {
            return;
        };
        if let ApiDialog::Name { input, .. } = &dialog
            && input.read(cx).value().trim().is_empty()
        {
            return;
        }
        self.close_api_dialog(cx);
        match dialog {
            ApiDialog::Origin {
                key,
                spec,
                confirmed,
                origin,
                secrets,
            } => {
                let Some(environment) = spec.environment.clone() else {
                    return;
                };
                self.ask_api(
                    project,
                    ApiRequest::AllowOrigin {
                        source: spec.file.source,
                        environment,
                        origin,
                        secrets,
                    },
                );
                self.start_api_send(&key, spec, confirmed, cx);
            }
            ApiDialog::Protected { key, spec, .. } => self.start_api_send(&key, spec, true, cx),
            ApiDialog::Name { what, input } => {
                let name = input.read(cx).value().trim().to_string();
                match what {
                    NameFor::New {
                        source,
                        folder,
                        item,
                        text,
                    } => self.ask_api_create(
                        project,
                        ApiRequest::Create {
                            source,
                            folder,
                            item,
                            name,
                            text,
                        },
                        None,
                    ),
                    NameFor::Rename(file) => {
                        self.ask_api(project, ApiRequest::Rename { file, name })
                    }
                    NameFor::RenameExample { key, at } => {
                        self.edit_api_tab(&key, &Edit::RenameExample { at, name }, cx)
                    }
                    NameFor::SaveExample { key } => {
                        if let Some(tab) = self.api_mut(cx).and_then(|api| api.tab_mut(&key)) {
                            tab.save_example(&name);
                        }
                        self.api_text_changed(&key, cx);
                    }
                }
            }
            ApiDialog::Delete { file, .. } => self.ask_api(project, ApiRequest::Delete(file)),
            ApiDialog::RemoveExample { key, at, .. } => {
                self.edit_api_tab(&key, &Edit::RemoveExample(at), cx);
                self.pick_api_example(&key, None, cx);
            }
        }
    }

    // ── Answers ─────────────────────────────────────────────────────

    /// The API family's answers. Answers with the message when it belongs to another family.
    pub(super) fn receive_api(
        &mut self,
        message: Message,
        cx: &mut Context<Self>,
    ) -> Option<Message> {
        match message {
            Message::ApiEvent { project_id, event } => {
                if self.projects.contains_key(&project_id) {
                    self.take_api_event(project_id, *event, cx);
                    cx.notify();
                }
                None
            }
            other => Some(other),
        }
    }

    fn take_api_event(&mut self, project: ProjectId, event: ApiEvent, cx: &mut Context<Self>) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let api = &mut open.api;
        match event {
            ApiEvent::Sources(sources) => {
                let wanted = api.take_sources(sources);
                let empty = api.sources.is_empty() && api.found.is_none();
                let gone: Vec<ApiFile> = api
                    .tabs
                    .iter()
                    .filter(|tab| api.source(tab.file.source).is_none())
                    .map(|tab| tab.file.clone())
                    .collect();
                for source in wanted {
                    self.ask_api(project, ApiRequest::Tree(source));
                }
                if empty {
                    self.ask_api(project, ApiRequest::Find);
                }
                for file in gone {
                    self.api_file_removed(project, &file, cx);
                }
                // Before the frame, because a tab with no state is not drawn. The panels are those
                // of the project on screen.
                if self.project(cx) == Some(project) {
                    self.restore_api_tabs(project);
                }
            }
            ApiEvent::Found(found) => api.found = Some(found),
            ApiEvent::Tree(tree) => {
                let source = tree.source;
                if api.source(source).is_none() {
                    return;
                }
                api.trees.insert(source, tree);
                // The tree follows every change of the files. A tab reads its own again.
                let files: Vec<ApiFile> = api
                    .tabs
                    .iter()
                    .filter(|tab| tab.file.source == source && !tab.gone && tab.saving.is_none())
                    .map(|tab| tab.file.clone())
                    .collect();
                for file in files {
                    self.ask_api(project, ApiRequest::Open(file));
                }
            }
            ApiEvent::Opened { file, result } => {
                if api.cloning.as_ref() == Some(&file) {
                    api.cloning = None;
                    match &result {
                        Ok(opened) => {
                            let text = opened.text.clone();
                            self.create_api_clone(project, file.clone(), text, cx);
                        }
                        Err(reason) => api.problem = Some(reason.clone()),
                    }
                }
                let Some(open) = self.projects.get_mut(&project) else {
                    return;
                };
                let api = &mut open.api;
                let Some(tab) = api.tab_of(&file) else {
                    return;
                };
                let before = tab.seq;
                tab.opened(result);
                let (key, moved) = (tab.key.clone(), tab.seq != before);
                if moved {
                    self.api_ask_variables_later(project, &key, cx);
                }
            }
            ApiEvent::Saved { file, result } => {
                if let Some(tab) = api.tab_of(&file) {
                    tab.save_answered(result);
                }
            }
            ApiEvent::Created { item, result, .. } => {
                let restoring = api.creating.pop_front().flatten();
                self.api_created(project, item, result, restoring, cx);
            }
            ApiEvent::Moved { from, to } => {
                let keys = api.moved(&from, &to);
                let on_screen = self.project(cx) == Some(project);
                for (old, new) in keys {
                    if on_screen {
                        self.pending_panels
                            .push(PanelEdit::Close(PanelKind::ApiRequest(old)));
                        self.pending_panels
                            .push(PanelEdit::Open(PanelKind::ApiRequest(new.clone())));
                    } else if let Some(open) = self.projects.get_mut(&project) {
                        open.api.left.remove(&new);
                        open.api.left.insert(old);
                    }
                    self.api_ask_variables_later(project, &new, cx);
                }
            }
            ApiEvent::Removed(file) => self.api_file_removed(project, &file, cx),
            ApiEvent::Started(_) => {}
            ApiEvent::Done { id, result } => {
                if api.tab_sending(id).is_none() {
                    return;
                }
                match result {
                    Err(failure) => self.api_send_failed(project, id, failure, cx),
                    Ok(exchange) => {
                        // A large body is parsed off the main thread. The send runs until then, so
                        // a Cancel in between still drops it.
                        let ready = cx.background_spawn(async move {
                            let body = body::prepare(&exchange.response);
                            (exchange, body)
                        });
                        cx.spawn(async move |this, cx| {
                            let answer = ready.await;
                            _ = this.update(cx, |this, cx| {
                                this.api_send_answered(project, id, answer, cx)
                            });
                        })
                        .detach();
                    }
                }
            }
            ApiEvent::Variables { spec, result } => {
                if let Some(tab) = api.tab_of(&spec.file) {
                    tab.take_variables(&spec, result);
                }
            }
            ApiEvent::Curl(Ok(command)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(command));
                self.toast(Status::Ok, "curl command copied.", cx);
            }
            ApiEvent::Curl(Err(reason)) => self.toast(Status::Error, &reason, cx),
            ApiEvent::ValuesChanged { source } => {
                self.api_ask_variables_of_all(project, Some(source), cx)
            }
            ApiEvent::History { file, rows } => {
                if let Some(tab) = api.tab_of(&file) {
                    tab.history = Some(rows);
                }
            }
            ApiEvent::HistoryEntry { file, id, result } => {
                let asked = api
                    .tab_of(&file)
                    .and_then(|tab| tab.viewing.as_ref())
                    .is_some_and(|viewing| viewing.id == id);
                if !asked {
                    return;
                }
                let ready = cx.background_spawn(async move {
                    result.map(|exchange| {
                        let body = body::prepare(&exchange.response);
                        (exchange, body)
                    })
                });
                cx.spawn(async move |this, cx| {
                    let result = ready.await;
                    _ = this.update(cx, |this, cx| {
                        let Some(tab) = this
                            .projects
                            .get_mut(&project)
                            .and_then(|open| open.api.tab_of(&file))
                        else {
                            return;
                        };
                        if tab.viewing.as_ref().is_some_and(|viewing| viewing.id == id) {
                            tab.viewing = Some(Viewing {
                                id,
                                result: Some(result),
                            });
                            tab.new_answer();
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ApiEvent::Refused { reason } => {
                api.refused(reason);
            }
        }
    }

    /// The host's answer about a new item. The tab whose text it took closes, unless its text
    /// changed since.
    fn api_created(
        &mut self,
        project: ProjectId,
        item: NewItem,
        result: Result<ApiFile, String>,
        restoring: Option<Restoring>,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self.project(cx) == Some(project);
        let Some(api) = self.projects.get_mut(&project).map(|open| &mut open.api) else {
            return;
        };
        let held = restoring.and_then(|held| Some((api.tab_mut(&held.key)?, held.text)));
        let file = match result {
            Ok(file) => file,
            Err(reason) => {
                match held {
                    Some((tab, _)) => tab.error = Some(reason),
                    None => api.problem = Some(reason),
                }
                return;
            }
        };
        if let Some((tab, text)) = held {
            let (key, unchanged) = (tab.key.clone(), tab.text == text);
            if tab.file == file {
                // The new file has the old one's path, so the tab is its tab.
                tab.gone = false;
                tab.saved = text;
                if unchanged {
                    tab.load = FileLoad::Idle;
                }
            } else if unchanged {
                self.end_api_tab(project, &key, on_screen);
            }
        }
        let Some(api) = self.projects.get_mut(&project).map(|open| &mut open.api) else {
            return;
        };
        api.reveal(&file);
        if item == NewItem::Folder {
            api.selected = Some(Node::Folder(file));
        } else if on_screen {
            self.open_api_file(file, cx);
        }
    }

    /// Drop a tab with its panel. The panels are those of the project on screen, so another
    /// project's is noted for its return.
    fn end_api_tab(&mut self, project: ProjectId, key: &str, on_screen: bool) {
        self.drop_api_tab(project, key);
        if on_screen {
            self.pending_panels
                .push(PanelEdit::Close(PanelKind::ApiRequest(key.to_string())));
        } else if let Some(open) = self.projects.get_mut(&project) {
            open.api.left.insert(key.to_string());
        }
    }

    /// A file or a folder is gone: its clean tabs close.
    fn api_file_removed(&mut self, project: ProjectId, file: &ApiFile, cx: &App) {
        let on_screen = self.project(cx) == Some(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        for key in open.api.removed(file) {
            self.end_api_tab(project, &key, on_screen);
        }
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if open
            .api
            .selected
            .as_ref()
            .and_then(Node::file)
            .is_some_and(|at| {
                at.source == file.source && moved_path(&at.path, &file.path, "").is_some()
            })
        {
            open.api.selected = None;
        }
    }

    /// Put back the tabs that a saved layout names: each reads its file again from its key. A panel
    /// whose source is gone closes.
    pub(super) fn restore_api_tabs(&mut self, project: ProjectId) {
        let named: Vec<String> = self
            .panels
            .keys()
            .filter_map(|kind| kind.api_key().map(str::to_string))
            .filter(|key| {
                self.projects
                    .get(&project)
                    .is_some_and(|open| open.api.tab(key).is_none())
            })
            .collect();
        if named.is_empty() {
            return;
        }
        self.ask_api_sources(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        if !open.api.loaded {
            return;
        }
        for key in named {
            let file = crate::state::api::file_from_key(&key)
                .filter(|file| open.api.source(file.source).is_some())
                .filter(|_| !open.api.left.contains(&key));
            match file {
                Some(file) => open.api.tabs.push(crate::state::api::ApiTab::new(file)),
                None => self
                    .pending_panels
                    .push(PanelEdit::Close(PanelKind::ApiRequest(key))),
            }
        }
    }

    /// Raise the project settings dialog open on the APIs section.
    pub fn open_api_settings(&mut self, cx: &mut Context<Self>) {
        self.open_edit_project(cx);
        let Some(settings) = self.workbench.project_settings.as_mut() else {
            return;
        };
        settings.nav = ProjectNav(ext_ids::PROJECT_API);
        self.on_show_project_apis(cx);
    }

    /// Open a file's tab, or bring it forward.
    pub fn open_api_file(&mut self, file: ApiFile, cx: &mut Context<Self>) {
        let Some(api) = self.api_mut(cx) else {
            return;
        };
        let key = api_key(&file);
        api.left.remove(&key);
        api.reveal(&file);
        let new = api.tab(&key).is_none();
        if new {
            api.tabs.push(crate::state::api::ApiTab::new(file));
        }
        if let Some(tab) = api.tab_mut(&key) {
            tab.wants_focus = true;
        }
        if new {
            self.pending_panels
                .push(PanelEdit::Open(PanelKind::ApiRequest(key.clone())));
        }
        self.pending_panels
            .push(PanelEdit::Reveal(PanelKind::ApiRequest(key)));
        cx.notify();
    }

    /// The sources that hold a found collection already, by its folder.
    pub fn api_source_of_folder(&self, path: &str, cx: &App) -> Option<ApiSourceId> {
        self.api(cx)?
            .sources
            .iter()
            .find(|source| {
                matches!(&source.collection,
                    kubiq_proto::api::CollectionPlace::Folder { path: at } if at == path)
            })
            .map(|source| source.id)
    }
}
