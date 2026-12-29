//! What a request tab does: its text, its file, its variables and its sends.

use std::time::Duration;
use web_time::Instant;

use super::*;
use crate::state::api::body::BodyView;
use crate::state::api::tab::{Answer, Facet, FileLoad, Outcome, Pane, auth_of, body_as};
use crate::state::api::{Restoring, ValuePopover, folder_of};
use kubiq_http::edit::Field;
use kubiq_http::model::{Auth, Body};
use kubiq_proto::api::{Exchange, SendFailure, SendSpec};
use kubiq_proto::ids::{ApiHistoryId, ApiSendId};
use kubiq_proto::messages::Secret;

/// How long after the last change the variables are asked for.
const ASK_DELAY: Duration = Duration::from_millis(300);

impl AppState {
    fn api_tab_mut(&mut self, key: &str, cx: &App) -> Option<&mut crate::state::api::ApiTab> {
        self.api_mut(cx)?.tab_mut(key)
    }

    // ── The panel ───────────────────────────────────────────────────

    /// A request tab's × (or a removal by the dock). A tab with changes comes back, and the
    /// Unsaved-changes question is raised; [`Self::discard_api_tab`] answers it.
    pub fn closed_api_panel(&mut self, kind: &PanelKind, cx: &mut Context<Self>) {
        let (Some(project), Some(key)) = (self.project(cx), kind.api_key().map(str::to_string))
        else {
            return;
        };
        let dirty = self
            .api(cx)
            .and_then(|api| api.tab(&key))
            .is_some_and(|tab| tab.dirty());
        if dirty {
            self.workbench.file_dialog = Some(FileDialog::DiscardChanges { key });
            self.pending_panels.push(PanelEdit::Open(kind.clone()));
            cx.notify();
            return;
        }
        self.drop_api_tab(project, &key);
        self.panels.remove(kind);
        cx.notify();
    }

    /// ⌘W with a request tab in front. A tab with changes asks first.
    pub fn close_api_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let dirty = self
            .api(cx)
            .and_then(|api| api.tab(key))
            .is_some_and(|tab| tab.dirty());
        let key = key.to_string();
        match dirty {
            true => self.workbench.file_dialog = Some(FileDialog::DiscardChanges { key }),
            false => self
                .pending_panels
                .push(PanelEdit::Close(PanelKind::ApiRequest(key))),
        }
        cx.notify();
    }

    /// The request tab in front that a window's own shortcut is for. `None` when the caret is in
    /// the text of a file, which can stand beside the tab.
    pub(in crate::app) fn api_tab_in_front(&self, window: &Window, cx: &App) -> Option<String> {
        use gpui::Focusable as _;
        let kind = self.workbench.active_panel.as_ref()?;
        let key = kind.api_key()?.to_string();
        let in_file = self
            .editor(cx)
            .and_then(|editor| editor.active_file()?.buffer())
            .is_some_and(|buffer| buffer.read(cx).focus_handle(cx).is_focused(window));
        (!in_file && self.kind_on_screen(kind, cx)).then_some(key)
    }

    /// Close a tab and lose its changes.
    pub fn discard_api_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.drop_api_tab(project, key);
        }
        self.pending_panels
            .push(PanelEdit::Close(PanelKind::ApiRequest(key.to_string())));
        cx.notify();
    }

    pub(super) fn drop_api_tab(&mut self, project: ProjectId, key: &str) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let running = open
            .api
            .tab(key)
            .and_then(|tab| tab.running.as_ref())
            .map(|running| running.id);
        open.api.tabs.retain(|tab| tab.key != key);
        if let Some(id) = running {
            self.ask_api(project, ApiRequest::Cancel(id));
        }
    }

    // ── The text ────────────────────────────────────────────────────

    /// Make one change to a tab's text, from a control that is not a text input.
    pub fn edit_api_tab(&mut self, key: &str, edit: &Edit, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.edit(edit);
        }
        self.api_text_changed(key, cx);
    }

    /// Set one field of the request or of the chosen example.
    pub fn set_api_field(&mut self, key: &str, field: Field, cx: &mut Context<Self>) {
        let Some(edit) = self.api_tab_mut(key, cx).map(|tab| tab.field(field)) else {
            return;
        };
        self.edit_api_tab(key, &edit, cx);
    }

    /// Make one change that a form input made. The form shows it already.
    pub(super) fn api_form_edit(&mut self, key: &str, edit: &Edit, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.edit_from_form(edit);
        }
        self.api_text_changed(key, cx);
    }

    /// After any change of a tab's text: the variables may differ.
    pub(super) fn api_text_changed(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(project) = self.project(cx) {
            self.api_ask_variables_later(project, key, cx);
        }
        cx.notify();
    }

    pub fn show_api_facet(&mut self, key: &str, facet: Facet, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.facet = facet;
        }
        cx.notify();
    }

    pub fn show_api_pane(&mut self, key: &str, pane: Pane, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.pane = pane;
        }
        cx.notify();
    }

    pub fn dismiss_api_error(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.error = None;
        }
        cx.notify();
    }

    pub fn pick_api_example(&mut self, key: &str, at: Option<usize>, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.example = at;
            // The form shows other fields now.
            tab.form_seq = 0;
        }
        self.api_text_changed(key, cx);
    }

    pub fn add_api_example(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.add_example();
        }
        self.api_text_changed(key, cx);
    }

    /// Raise the name question for the chosen example.
    pub fn rename_api_example(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, name)) = self.chosen_example(key, cx) else {
            return;
        };
        let key = key.to_string();
        self.ask_api_name(NameFor::RenameExample { key, at }, &name, window, cx);
    }

    pub fn ask_remove_api_example(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some((at, name)) = self.chosen_example(key, cx) {
            let key = key.to_string();
            self.raise_api_dialog(ApiDialog::RemoveExample { key, at, name }, cx);
        }
    }

    fn chosen_example(&self, key: &str, cx: &App) -> Option<(usize, String)> {
        let tab = self.api(cx)?.tab(key)?;
        let at = tab.example?;
        Some((at, tab.request()?.examples.get(at)?.name.clone()))
    }

    /// Raise the question that writes the answer on screen into a new example.
    pub fn ask_save_api_example(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self
            .api(cx)
            .and_then(|api| api.tab(key))
            .map(|tab| tab.free_example_name())
        else {
            return;
        };
        let key = key.to_string();
        self.ask_api_name(NameFor::SaveExample { key }, &name, window, cx);
    }

    pub fn set_api_body_kind(&mut self, key: &str, kind: usize, cx: &mut Context<Self>) {
        let Some(body) = self
            .api_tab_mut(key, cx)
            .and_then(|tab| tab.shown())
            .map(|request| body_as(&request.body, kind))
        else {
            return;
        };
        self.set_api_field(key, Field::Body(body), cx);
    }

    pub fn set_api_auth(&mut self, key: &str, auth: Auth, cx: &mut Context<Self>) {
        self.edit_api_tab(key, &Edit::Auth(auth), cx);
    }

    /// Fill a tab from a curl command. `false` when the text is not one.
    pub fn api_take_curl(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> bool {
        if !kubiq_http::curl::is_curl(text) {
            return false;
        }
        match kubiq_http::curl::parse(text) {
            Ok(request) => {
                if let Some(tab) = self.api_tab_mut(key, cx) {
                    tab.take_curl(request);
                    // The URL field still holds the command.
                    tab.form_seq = 0;
                }
                self.api_text_changed(key, cx);
            }
            Err(reason) => {
                if let Some(tab) = self.api_tab_mut(key, cx) {
                    tab.error = Some(reason);
                }
                cx.notify();
            }
        }
        true
    }

    /// An entry of a tab's own menus.
    pub(super) fn act_on_api_tab(
        &mut self,
        key: &str,
        action: ApiAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        match action {
            ApiAction::Method(method) => {
                self.set_api_field(key, Field::Method(method.to_string()), cx)
            }
            ApiAction::Example { at, .. } => self.pick_api_example(key, at, cx),
            ApiAction::AddExample => self.add_api_example(key, cx),
            ApiAction::RenameExample => self.rename_api_example(key, window, cx),
            ApiAction::RemoveExample => self.ask_remove_api_example(key, cx),
            ApiAction::Body { kind, chosen } if !chosen => self.set_api_body_kind(key, kind, cx),
            // The kind that is chosen keeps what is typed in it.
            ApiAction::Auth { kind, chosen } if !chosen => {
                self.set_api_auth(key, auth_of(kind), cx)
            }
            ApiAction::Clone => {
                if let Some(file) = self.api_tab_mut(key, cx).map(|tab| tab.file.clone()) {
                    self.clone_api_request(file, cx);
                }
            }
            ApiAction::CopyCurl => {
                let environment = self.api_environment(project);
                if let Some(tab) = self.api_tab_mut(key, cx) {
                    let spec = tab.spec(environment);
                    self.ask_api(project, ApiRequest::Curl(spec));
                }
            }
            ApiAction::PasteCurl => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .filter(|text| kubiq_http::curl::is_curl(text))
                {
                    self.api_take_curl(key, &text, cx);
                } else {
                    self.toast(Status::Warning, "The clipboard has no curl command.", cx);
                }
            }
            ApiAction::Reload => {
                // A clean tab takes the file. A tab with changes gets the conflict's two answers
                // when the file differs.
                if let Some(file) = self.api_tab_mut(key, cx).map(|tab| tab.file.clone()) {
                    self.ask_api(project, ApiRequest::Open(file));
                }
            }
            _ => {}
        }
    }

    // ── The file ────────────────────────────────────────────────────

    pub fn save_api_tab(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        if tab.load != FileLoad::Ready || tab.saving.is_some() || tab.gone || !tab.dirty() {
            return;
        }
        tab.saving = Some(tab.text.clone());
        let request = ApiRequest::Save {
            file: tab.file.clone(),
            text: tab.text.clone(),
            base: tab.revision.clone(),
        };
        self.ask_api(project, request);
        cx.notify();
    }

    /// The conflict's two answers: take the file and lose the changes, or write over the file.
    pub fn settle_api_conflict(&mut self, key: &str, overwrite: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        let Some(opened) = tab.conflict.take() else {
            return;
        };
        if overwrite {
            tab.saved = opened.text;
            tab.revision = opened.revision;
            self.save_api_tab(key, cx);
        } else {
            tab.take_file(opened);
            tab.form_seq = 0;
        }
        self.api_text_changed(key, cx);
    }

    /// Write the text of a tab whose file is gone into a new request. The tab stays until the host
    /// says that the file is there. A folder that is gone too leaves the collection's own.
    pub fn restore_api_file(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(api) = self.api(cx) else {
            return;
        };
        let Some(tab) = api.tab(key) else {
            return;
        };
        // One press makes one file.
        if api.creating.iter().flatten().any(|held| held.key == key) {
            return;
        }
        let folder = folder_of(&tab.file.path);
        let request = ApiRequest::Create {
            source: tab.file.source,
            folder: match api.has_folder(tab.file.source, folder) {
                true => folder.to_string(),
                false => String::new(),
            },
            item: NewItem::Request,
            name: tab.title(),
            text: Some(tab.text.clone()),
        };
        let restoring = Restoring {
            key: tab.key.clone(),
            text: tab.text.clone(),
        };
        self.ask_api_create(project, request, Some(restoring));
    }

    // ── Variables ───────────────────────────────────────────────────

    /// Ask for a tab's variables when its text has been quiet for a moment.
    pub(super) fn api_ask_variables_later(
        &mut self,
        project: ProjectId,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.api.tab_mut(key))
        else {
            return;
        };
        tab.ask_epoch += 1;
        let (epoch, key) = (tab.ask_epoch, key.to_string());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ASK_DELAY).await;
            _ = this.update(cx, |this, _| {
                let current = this
                    .projects
                    .get(&project)
                    .and_then(|open| open.api.tab(&key))
                    .is_some_and(|tab| tab.ask_epoch == epoch);
                if current {
                    this.api_ask_variables(project, &key);
                }
            });
        })
        .detach();
    }

    fn api_ask_variables(&mut self, project: ProjectId, key: &str) {
        let environment = self.api_environment(project);
        let Some(tab) = self
            .projects
            .get_mut(&project)
            .and_then(|open| open.api.tab_mut(key))
            .filter(|tab| tab.load == FileLoad::Ready)
        else {
            return;
        };
        let spec = match tab.is_environment() {
            true => tab.machine_values_spec(),
            false => Some(tab.spec(environment)),
        };
        tab.asked = spec.clone();
        match spec {
            Some(spec) => self.ask_api(project, ApiRequest::Variables(spec)),
            None => tab.variables.clear(),
        }
    }

    /// Ask again for every tab, or for the tabs of one source.
    pub(super) fn api_ask_variables_of_all(
        &mut self,
        project: ProjectId,
        source: Option<ApiSourceId>,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<String> = self
            .projects
            .get(&project)
            .map(|open| {
                open.api
                    .tabs
                    .iter()
                    .filter(|tab| source.is_none_or(|source| tab.file.source == source))
                    .map(|tab| tab.key.clone())
                    .collect()
            })
            .unwrap_or_default();
        for key in keys {
            self.api_ask_variables_later(project, &key, cx);
        }
    }

    /// Raise the popover that sets a variable with no value.
    pub fn open_api_value(
        &mut self,
        key: &str,
        name: &str,
        secret: bool,
        at: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = text_input(window, cx, "Value", "");
        if secret {
            input.update(cx, |state, cx| state.set_masked(true, window, cx));
        }
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.save_api_value(cx);
            }
        })
        .detach();
        input.update(cx, |state, cx| state.focus(window, cx));
        self.close_menu(cx);
        if let Some(api) = self.api_mut(cx) {
            api.popover = Some(ValuePopover {
                key: key.to_string(),
                name: name.to_string(),
                secret,
                at,
                input,
            });
        }
        self.workbench.open_menu = Some(MenuId::Api);
        cx.notify();
    }

    /// The popover's Save.
    pub fn save_api_value(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(popover) = self.api(cx).and_then(|api| api.popover.clone()) else {
            return;
        };
        let value = popover.input.read(cx).value().to_string();
        let source = self
            .api(cx)
            .and_then(|api| api.tab(&popover.key))
            .map(|tab| tab.file.source);
        let (Some(source), Some(environment)) = (source, self.api_environment(project)) else {
            return;
        };
        if value.is_empty() {
            return;
        }
        self.close_menu(cx);
        self.set_api_value(
            source,
            environment,
            popover.name,
            popover.secret,
            Some(value),
            cx,
        );
    }

    /// Keep this machine's value of a variable, or its secret. `None` forgets it.
    pub fn set_api_value(
        &mut self,
        source: ApiSourceId,
        environment: String,
        name: String,
        secret: bool,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let request = match secret {
            true => ApiRequest::SetSecret {
                source,
                environment,
                name,
                value: value.map(Secret::new),
            },
            false => ApiRequest::SetValue {
                source,
                environment,
                name,
                value,
            },
        };
        self.ask_api(project, request);
        cx.notify();
    }

    // ── The environment form ────────────────────────────────────────

    pub fn set_api_protected(&mut self, key: &str, protected: bool, cx: &mut Context<Self>) {
        let Some((project, source, environment)) = self.api_environment_of(key, cx) else {
            return;
        };
        self.ask_api(
            project,
            ApiRequest::SetProtected {
                source,
                environment,
                protected,
            },
        );
    }

    /// Set the certificate check and the CA file. `None` keeps the one that is set.
    pub fn set_api_tls(
        &mut self,
        key: &str,
        verify_off: Option<bool>,
        ca_file: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some((project, source, environment)) = self.api_environment_of(key, cx) else {
            return;
        };
        let Some(now) = self
            .api(cx)
            .and_then(|api| api.environment(source, &environment))
        else {
            return;
        };
        let ca_file = match ca_file {
            Some(path) => Some(path.trim().to_string()).filter(|path| !path.is_empty()),
            None => now.ca_file.clone(),
        };
        let verify_off = verify_off.unwrap_or(now.verify_off);
        if (verify_off, &ca_file) == (now.verify_off, &now.ca_file) {
            return;
        }
        self.ask_api(
            project,
            ApiRequest::SetTls {
                source,
                environment,
                verify_off,
                ca_file,
            },
        );
    }

    /// The project, the source and the name of the environment a tab edits. The marks are filed by
    /// the name in the tree, which is the name in the file on disk.
    pub(super) fn api_environment_of(
        &self,
        key: &str,
        cx: &App,
    ) -> Option<(ProjectId, ApiSourceId, String)> {
        let project = self.project(cx)?;
        let api = self.api(cx)?;
        let tab = api.tab(key)?;
        let environment = api.environment_at(&tab.file)?;
        Some((project, tab.file.source, environment.name.clone()))
    }

    // ── A send ──────────────────────────────────────────────────────

    /// Send what the tab shows.
    pub fn send_api(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let environment = self.api_environment(project);
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        if tab.running.is_some() || tab.request().is_none() {
            return;
        }
        // A curl command that was typed and not pasted. The YAML view does not show that field.
        let url = tab
            .widgets
            .as_ref()
            .filter(|_| tab.facet == Facet::Form)
            .map(|widgets| widgets.url.clone())
            .map(|url| url.read(cx).value().to_string());
        if url.is_some_and(|url| self.api_take_curl(key, &url, cx)) {
            return;
        }
        let Some(spec) = self.api_tab_mut(key, cx).map(|tab| tab.spec(environment)) else {
            return;
        };
        self.start_api_send(key, spec, false, cx);
    }

    pub(super) fn start_api_send(
        &mut self,
        key: &str,
        spec: SendSpec,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        if tab.running.is_some() {
            return;
        }
        let id = ApiSendId::generate();
        tab.running = Some(crate::state::api::tab::Running {
            id,
            spec: spec.clone(),
            confirmed,
            started: Instant::now(),
        });
        self.ask_api(
            project,
            ApiRequest::Send {
                id,
                spec,
                confirmed,
            },
        );
        cx.notify();
    }

    pub fn cancel_api_send(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        let Some(id) = tab.running.as_ref().map(|running| running.id) else {
            return;
        };
        // The tab is free now. The host's own `Cancelled` then finds no send and is dropped.
        tab.done(id, Err(SendFailure::Cancelled));
        self.ask_api(project, ApiRequest::Cancel(id));
        cx.notify();
    }

    pub(super) fn api_send_answered(
        &mut self,
        project: ProjectId,
        id: ApiSendId,
        answer: (Box<Exchange>, BodyView),
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(tab) = open.api.tab_sending(id) else {
            return;
        };
        tab.done(id, Ok(answer));
        tab.history = None;
        let file = tab.file.clone();
        self.ask_api(project, ApiRequest::History(file));
        cx.notify();
    }

    pub(super) fn api_send_failed(
        &mut self,
        project: ProjectId,
        id: ApiSendId,
        failure: SendFailure,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self.project(cx) == Some(project);
        let Some(open) = self.projects.get_mut(&project) else {
            return;
        };
        let Some(tab) = open.api.tab_sending(id) else {
            return;
        };
        let key = tab.key.clone();
        tab.done(id, Err(failure));
        let file = tab.file.clone();
        self.ask_api(project, ApiRequest::History(file));
        if on_screen {
            self.ask_api_failure(&key, cx);
        }
    }

    /// Raise the question that the last failed send needs answered. Nothing for another failure.
    pub fn ask_api_failure(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(Outcome::Failed {
            failure,
            spec,
            confirmed,
        }) = self
            .api(cx)
            .and_then(|api| api.tab(key))
            .and_then(|tab| tab.outcome.clone())
        else {
            return;
        };
        let key = key.to_string();
        let dialog = match failure {
            SendFailure::NeedsOrigin { origin, secrets } => ApiDialog::Origin {
                key,
                spec,
                confirmed,
                origin,
                secrets,
            },
            SendFailure::NeedsConfirm { method, url } => ApiDialog::Protected {
                key,
                spec,
                method,
                url,
            },
            _ => return,
        };
        self.raise_api_dialog(dialog, cx);
    }

    // ── The answer ──────────────────────────────────────────────────

    pub fn show_api_answer(&mut self, key: &str, answer: Answer, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        tab.answer = answer;
        if answer == Answer::History && tab.history.is_none() {
            let file = tab.file.clone();
            self.ask_api(project, ApiRequest::History(file));
        }
        cx.notify();
    }

    pub fn show_api_raw(&mut self, key: &str, raw: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.raw = raw;
        }
        cx.notify();
    }

    /// A press on a row of the JSON tree: it is selected, and a container opens or shuts.
    pub fn click_api_json(&mut self, key: &str, node: usize, folds: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.api_tab_mut(key, cx) {
            tab.json_selected = Some(node);
            if folds {
                tab.toggle_json(node);
            }
        }
        cx.notify();
    }

    /// Copy the selected JSON value, or the whole body.
    pub fn copy_api_body(&mut self, key: &str, cx: &mut Context<Self>) {
        use crate::state::api::body::BodyKind;
        let Some(tab) = self.api(cx).and_then(|api| api.tab(key)) else {
            return;
        };
        let Some((exchange, body)) = tab.on_screen() else {
            return;
        };
        let (text, said) = match (&body.kind, tab.json_selected.filter(|_| !tab.raw)) {
            (BodyKind::Json(tree), Some(at)) => (tree.value(at), "Value copied."),
            _ => (
                String::from_utf8_lossy(&exchange.response.body).into_owned(),
                "Body copied.",
            ),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.toast(Status::Ok, said, cx);
    }

    /// Send the request of the tab in front. `false` when the tab in front is not a request, when
    /// it is not on screen, when something is open over the window, or when the header's search
    /// field has the caret.
    pub fn send_active_api(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        use gpui::Focusable as _;
        if self
            .command_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window)
            || self.top_layer().is_some()
        {
            return false;
        }
        let Some(key) = self
            .workbench
            .active_panel
            .as_ref()
            .filter(|kind| self.kind_on_screen(kind, cx))
            .and_then(|kind| kind.api_key())
            .map(str::to_string)
        else {
            return false;
        };
        self.send_api(&key, cx);
        true
    }

    /// Write the body on screen into a file that the person picks. The host writes it, as it came.
    pub fn download_api_body(&mut self, key: &str, cx: &mut Context<Self>) {
        use crate::state::api::body::download_name;
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some((exchange, _)) = self
            .api(cx)
            .and_then(|api| api.tab(key))
            .and_then(|tab| tab.on_screen())
        else {
            return;
        };
        let response = &exchange.response;
        if response.truncated || response.body.is_empty() {
            return;
        }
        let name = download_name(&exchange.sent.url, &response.headers);
        // The answer can change while the save dialog is open.
        let bytes = response.body.clone();
        let folder = self
            .project_snapshot(cx)
            .map(|snapshot| snapshot.record.path.clone())
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(std::path::Path::new(&folder), Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            _ = this.update(cx, |this, _| {
                let path = path.to_string_lossy().into_owned();
                if let Some(open) = this.projects.get_mut(&project) {
                    open.api.downloads.insert(path.clone());
                }
                this.save_host_file_as(path, bytes);
            });
        })
        .detach();
    }

    /// Whether the host's answer about `path` is for a download, which it ends.
    pub(in crate::app) fn api_downloaded(&mut self, path: &str) -> bool {
        self.projects
            .values_mut()
            .any(|open| open.api.downloads.remove(path))
    }

    /// Show an exchange of the history in place of the last answer. `None` goes back.
    pub fn view_api_history(
        &mut self,
        key: &str,
        id: Option<ApiHistoryId>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project(cx) else {
            return;
        };
        let Some(tab) = self.api_tab_mut(key, cx) else {
            return;
        };
        tab.viewing = id.map(|id| Viewing { id, result: None });
        tab.answer = match id {
            Some(_) => Answer::Body,
            None => Answer::History,
        };
        tab.new_answer();
        if let Some(id) = id {
            let file = tab.file.clone();
            self.ask_api(project, ApiRequest::ReadHistory { file, id });
        }
        cx.notify();
    }

    pub fn clear_api_history(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project(cx) else {
            return;
        };
        if let Some(file) = self.api_tab_mut(key, cx).map(|tab| tab.file.clone()) {
            self.ask_api(project, ApiRequest::ClearHistory(file));
        }
    }

    /// The body a raw text input holds, with the kind it has now.
    pub(super) fn api_raw_body(&self, key: &str, text: String, cx: &App) -> Option<Body> {
        match self.api(cx)?.tab(key)?.shown()?.body {
            Body::Raw { kind, .. } => Some(Body::Raw { kind, text }),
            _ => None,
        }
    }
}
