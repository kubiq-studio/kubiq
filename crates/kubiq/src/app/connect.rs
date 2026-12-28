//! The connect page: one form, one flow, and the check that ends it.
//!
//! The form's rules are [`crate::state::connect`]'s. This half reads the fields, sends the flow and
//! puts each answer of the host where it belongs. A typed token is on the bus only as a
//! [`Secret`], and it stays in its field until the page closes, so a refused token can be read
//! again.

use super::*;

use kubiq_proto::connectors::ConnectError;
use kubiq_proto::providers::Reach;

use crate::state::connect::{ConnectFaults, ConnectField, ConnectForm};
use crate::state::settings::ConnectReturn;

impl AppState {
    /// Open the connect page on its first step, the provider cards.
    ///
    /// The id is minted here and not before: it is what every stage of this flow is matched
    /// against, so a second flow can never be answered by the first one's messages.
    pub fn open_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_connect_inputs(window, cx);
        self.workbench.settings.errors.clear();
        self.workbench.settings.row_confirm = None;
        self.workbench.settings.connect = Some(ConnectState::new());
        self.begin_connect_draft(cx);
        cx.notify();
    }

    /// Open the form of a connection that exists, with its values. Only the credential is empty.
    /// The flow renews it: the connection keeps its id, so whatever uses it goes on.
    pub fn reconnect(
        &mut self,
        connection: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(held) = self.connection(connection).cloned() else {
            return;
        };
        self.clear_connect_inputs(window, cx);
        self.workbench.settings.errors.clear();
        self.workbench.settings.row_confirm = None;
        let mut connect = ConnectState::new();
        connect.own_server =
            held.provider.asks_where() && !held.provider.in_cloud(held.instance.as_deref());
        connect.app = match held.oauth_app {
            Some(app) => ConnectApp::Registration(app),
            None if held.client_id.is_none()
                && self.workbench.settings.bundled.contains(&held.provider) =>
            {
                ConnectApp::Bundled
            }
            None => ConnectApp::Instance,
        };
        connect.via = held.via;
        connect.replaces = Some(connection);
        connect.provider = held.provider;
        connect.step = ConnectStep::Choosing {
            provider: Some(held.provider),
            auth: Some(held.auth),
        };
        self.workbench.settings.connect = Some(connect);
        for (input, value) in [
            (&self.login_account_input, held.label),
            (
                &self.connect_instance_input,
                held.instance.unwrap_or_default(),
            ),
            (
                &self.connect_client_id_input,
                held.client_id.unwrap_or_default(),
            ),
        ] {
            input.update(cx, |state, cx| state.set_value(&value, window, cx));
        }
        self.begin_connect_draft(cx);
        cx.notify();
    }

    fn begin_connect_draft(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.connect_values(cx).unwrap_or_default();
        self.detail_begin(snapshot);
    }

    /// One connection that this build holds.
    pub fn connection(&self, id: ConnectionId) -> Option<&kubiq_proto::connectors::Connection> {
        self.workbench
            .settings
            .host
            .connections
            .iter()
            .find(|held| held.id == id)
    }

    /// The page's form, read from the fields now. `None` before a provider is picked.
    pub fn connect_form(&self, cx: &App) -> Option<ConnectForm> {
        let settings = &self.workbench.settings;
        let connect = settings.connect.as_ref()?;
        let auth = match connect.step {
            ConnectStep::Choosing { provider: None, .. } => return None,
            ConnectStep::Choosing { auth, .. } => auth,
            _ => connect.auth,
        };
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Some(ConnectForm {
            provider: connect.provider,
            auth,
            ext: connect.ext.is_some(),
            own_server: connect.own_server,
            app: connect.app,
            registration: match connect.app {
                ConnectApp::Registration(id) => settings
                    .host
                    .oauth_apps
                    .iter()
                    .find(|app| app.id == id)
                    .cloned(),
                _ => None,
            },
            via: connect.via,
            address: read(&self.connect_instance_input),
            token: read(&self.connect_secret_input),
            client_id: read(&self.connect_client_id_input),
            name: read(&self.login_account_input),
        })
    }

    /// The applications the page offers for the picked provider and place.
    pub fn connect_applications(&self, form: &ConnectForm) -> Vec<ConnectApp> {
        let settings = &self.workbench.settings;
        form.applications(
            settings.bundled.contains(&form.provider),
            &settings.host.oauth_apps,
        )
    }

    /// Pick a provider: the second step, with the first way in that works.
    pub fn pick_connect_provider(&mut self, provider: ProviderId, cx: &mut Context<Self>) {
        let first_entra = self
            .workbench
            .settings
            .host
            .connections
            .iter()
            .find(|held| held.provider == ProviderId::Entra)
            .map(|held| held.id);
        if let Some(connect) = &mut self.workbench.settings.connect {
            // What was typed was for the other provider. A token must never reach this one.
            // The picked provider starts at its cloud, so a token for an own server goes too.
            let another = connect.provider != provider;
            connect.forget_token |= another || connect.own_server;
            connect.forget_address |= another;
            connect.provider = provider;
            connect.own_server = false;
            connect.ext = None;
            connect.returns = None;
            connect.faults.clear();
            // The first Microsoft connection is the likely one, so it is picked for the user.
            connect.via = first_entra;
            connect.step = ConnectStep::Choosing {
                provider: Some(provider),
                auth: None,
            };
        }
        self.settle_connect_app(cx);
    }

    /// Put the application back on the first one offered. The offer depends on the place.
    fn settle_connect_app(&mut self, cx: &mut Context<Self>) {
        let first = self
            .connect_form(cx)
            .and_then(|form| self.connect_applications(&form).first().copied());
        if let (Some(connect), Some(first)) = (&mut self.workbench.settings.connect, first) {
            connect.app = first;
            connect.app_open = false;
            connect.via_open = false;
        }
        cx.notify();
    }

    /// Back to the provider cards.
    pub fn connect_other_provider(&mut self, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.faults.clear();
            connect.step = ConnectStep::Choosing {
                provider: None,
                auth: None,
            };
        }
        cx.notify();
    }

    /// *Where*: the provider's cloud, or an own server.
    pub fn set_connect_own_server(&mut self, own: bool, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.forget_token |= connect.own_server != own;
            connect.own_server = own;
            connect.faults.clear();
        }
        self.settle_connect_app(cx);
    }

    pub fn pick_connect_app(&mut self, app: ConnectApp, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.app = app;
            connect.app_open = false;
            connect.faults.clear();
        }
        cx.notify();
    }

    pub fn toggle_connect_app_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.app_open = !connect.app_open;
        }
        cx.notify();
    }

    pub fn pick_connect_auth(&mut self, kind: AuthKind, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect
            && let ConnectStep::Choosing { auth, .. } = &mut connect.step
        {
            *auth = Some(kind);
            connect.ext = None;
            connect.faults.clear();
        }
        cx.notify();
    }

    /// Pick an edition's flow (`ext::connector`) in place of a way of the provider.
    pub fn pick_connect_ext(&mut self, flow: crate::ext::SlotId, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect
            && matches!(connect.step, ConnectStep::Choosing { .. })
        {
            connect.ext = Some(flow);
            connect.faults.clear();
        }
        cx.notify();
    }

    /// Leave the form of a provider for an edition's flow that makes its sign-in. The edition goes
    /// back to the form with [`Self::connect_with`].
    pub fn connect_through(&mut self, flow: crate::ext::SlotId, cx: &mut Context<Self>) {
        let (Some(form), Some(spec)) = (self.connect_form(cx), crate::ext::connector::flow(flow))
        else {
            return;
        };
        self.pick_connect_provider(spec.provider, cx);
        self.pick_connect_ext(flow, cx);
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.returns = Some(ConnectReturn {
                provider: form.provider,
                address: form.address,
            });
        }
    }

    /// The form that waits for the sign-in of the page, while the page is up.
    pub fn connect_returns(&self) -> Option<ConnectReturn> {
        self.workbench.settings.connect.as_ref()?.returns.clone()
    }

    /// Open the form that waited, with `via` as the connection that signs in.
    pub fn connect_with(
        &mut self,
        returns: ConnectReturn,
        via: ConnectionId,
        cx: &mut Context<Self>,
    ) {
        let mut connect = ConnectState::new();
        connect.provider = returns.provider;
        connect.via = Some(via);
        connect.start_at = Some(returns.address);
        connect.step = ConnectStep::Choosing {
            provider: Some(returns.provider),
            auth: Some(AuthKind::Entra),
        };
        self.workbench.settings.connect = Some(connect);
        cx.notify();
    }

    /// Leave a page of another section for an edition's flow. The page asks before it drops what
    /// was typed.
    pub fn open_connect_flow(
        &mut self,
        flow: crate::ext::SlotId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(spec) = crate::ext::connector::flow(flow) else {
            return;
        };
        self.settings_detail_may_go(window, cx, move |this, window, cx| {
            this.open_connectors_settings(cx);
            this.open_connect(window, cx);
            this.pick_connect_provider(spec.provider, cx);
            this.pick_connect_ext(flow, cx);
        });
    }

    /// The edition's flow picked on the page, while the page is up.
    pub fn connect_ext(&self) -> Option<crate::ext::SlotId> {
        self.workbench.settings.connect.as_ref()?.ext
    }

    /// Close the page. For an edition's flow that took over: the host has no flow to cancel, and
    /// the next visit clears the fields.
    pub fn close_connect(&mut self, cx: &mut Context<Self>) {
        self.workbench.settings.connect = None;
        self.workbench.settings.detail.confirm_back = false;
        cx.notify();
    }

    /// The Entra connection that signs the new one in ([`AuthKind::Entra`]).
    pub fn pick_connect_via(&mut self, via: ConnectionId, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.via = Some(via);
            connect.via_open = false;
        }
        cx.notify();
    }

    pub fn toggle_connect_via_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(connect) = &mut self.workbench.settings.connect {
            connect.via_open = !connect.via_open;
        }
        cx.notify();
    }

    /// "New Microsoft connection…" in the picker: the same page, on the Entra provider. The user
    /// comes back for the first connection when it exists.
    pub fn connect_new_entra(&mut self, cx: &mut Context<Self>) {
        self.pick_connect_provider(ProviderId::Entra, cx);
    }

    /// The address field shows the example of the provider on the page. The connect form and the
    /// registration form share the field.
    pub(super) fn settle_connect_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = &self.workbench.settings;
        let provider = match (&settings.app_form, &settings.connect) {
            (Some(form), _) => form.provider,
            (None, Some(connect)) => connect.provider,
            (None, None) => return,
        };
        let example = provider.address().map_or("", |words| words.example);
        if self.connect_example != example {
            self.connect_example = example;
            self.connect_instance_input
                .update(cx, |state, cx| state.set_placeholder(example, window, cx));
        }
    }

    /// Put the keyboard in the field of a row that needs an answer. A row with no field has none.
    pub fn focus_connect_field(
        &mut self,
        field: ConnectField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = match field {
            ConnectField::Address => &self.connect_instance_input,
            ConnectField::ClientId => &self.connect_client_id_input,
            ConnectField::Token => &self.connect_secret_input,
            ConnectField::Name => &self.login_account_input,
            ConnectField::Way
            | ConnectField::Application
            | ConnectField::Via
            | ConnectField::Flow => return,
        };
        input.update(cx, |state, cx| state.focus(window, cx));
    }

    /// Keep the suggested name in the name field until the user types one. Run once a frame from
    /// `Render`, where there is a window. No `cx.notify()`: the value is drawn by this same frame.
    pub(super) fn settle_connect_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.workbench.settings.connect.as_mut();
        if let Some(address) = start.and_then(|connect| connect.start_at.take()) {
            self.clear_connect_inputs(window, cx);
            self.connect_instance_input
                .update(cx, |state, cx| state.set_value(&address, window, cx));
            let snapshot = self.connect_values(cx).unwrap_or_default();
            self.detail_begin(snapshot);
        }
        let mut gone = Vec::new();
        if let Some(connect) = &mut self.workbench.settings.connect {
            if std::mem::take(&mut connect.forget_token) {
                gone.push(&self.connect_secret_input);
            }
            if std::mem::take(&mut connect.forget_address) {
                gone.extend([&self.connect_instance_input, &self.connect_client_id_input]);
            }
        }
        for input in gone {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
        let Some(form) = self.connect_form(cx) else {
            return;
        };
        let Some(connect) = &mut self.workbench.settings.connect else {
            return;
        };
        if !matches!(connect.step, ConnectStep::Choosing { .. }) {
            return;
        }
        // While the first address is typed, its host changes with each key.
        let typing = self
            .connect_instance_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        let place = form.token_place();
        if form.token.is_empty() {
            connect.token_for = None;
        } else if connect.token_for.is_none() && !typing {
            connect.token_for = place;
        } else if connect.token_for.is_some() && connect.token_for != place {
            connect.token_for = None;
            self.connect_secret_input
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        if connect.replaces.is_some() {
            return;
        }
        let suggested = form.suggested_name();
        if form.name != connect.auto_name || suggested == connect.auto_name {
            return;
        }
        connect.auto_name = suggested.clone();
        self.login_account_input
            .update(cx, |state, cx| state.set_value(&suggested, window, cx));
        // The suggestion is not a change that the leave guard asks about.
        if let Some(values) = self.connect_values(cx)
            && let Some(name) = values.first()
            && let Some(held) = self.workbench.settings.detail.snapshot.first_mut()
        {
            *held = name.clone();
        }
    }

    /// Connect. The press checks the form and marks every row that needs an answer. A form with
    /// none sends `BeginConnect`.
    pub fn start_connect(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.connect_form(cx) else {
            return;
        };
        let faults = form.check();
        let Some(connect) = &mut self.workbench.settings.connect else {
            return;
        };
        if !matches!(connect.step, ConnectStep::Choosing { .. }) {
            return;
        }
        connect.faults = faults;
        if let Some(flow) = connect.ext.and_then(crate::ext::connector::flow) {
            if connect.faults.is_empty() {
                let draft = crate::ext::connector::ConnectDraft {
                    label: form.name.trim().to_string(),
                    instance: form.instance().unwrap_or_default(),
                };
                (flow.start)(self, draft, cx);
            }
            cx.notify();
            return;
        }
        let Some(auth) = form.way().filter(|_| connect.faults.is_empty()) else {
            cx.notify();
            return;
        };
        // A new flow at every press: a late answer to the last one must not reach this one.
        connect.connect_id = ConnectId::generate();
        connect.auth = Some(auth);
        connect.token_sent = false;
        connect.step = ConnectStep::Starting;
        let browses = form.browses();
        let client_id = match &form.registration {
            Some(app) => Some(app.client_id.clone()),
            None => form
                .asks_client_id()
                .then(|| form.client_id.trim().to_string()),
        };
        self.bus.send(Message::BeginConnect {
            connect_id: connect.connect_id,
            provider: form.provider,
            instance: form.instance(),
            label: form.name.trim().to_string(),
            auth,
            client_id: client_id.filter(|_| browses),
            oauth_app: form
                .registration
                .as_ref()
                .filter(|_| browses)
                .map(|app| app.id),
            via: form.via.filter(|_| auth == AuthKind::Entra),
            replaces: connect.replaces,
        });
        cx.notify();
    }

    /// The flow asked for a secret. The form already holds the token, so it goes at once. A flow
    /// that asks a second time did not take it.
    pub(super) fn answer_connect_secret(&mut self, prompt: String, cx: &mut Context<Self>) {
        let value = self.connect_secret_input.read(cx).value().to_string();
        let Some(connect) = &mut self.workbench.settings.connect else {
            return;
        };
        if connect.token_sent || value.trim().is_empty() {
            connect.faults = ConnectFaults::from([(ConnectField::Token, prompt)]);
            connect.back_to_form();
            self.bus.send(Message::CancelConnect {
                connect_id: connect.connect_id,
            });
        } else {
            connect.token_sent = true;
            connect.step = ConnectStep::Exchanging;
            self.bus.send(Message::SubmitConnectSecret {
                connect_id: connect.connect_id,
                secret: Secret::new(value),
            });
        }
        cx.notify();
    }

    /// The flow ended with nothing stored. The form comes back with every value it had, and the
    /// refusal is beside the row that caused it.
    pub(super) fn apply_connect_failed(
        &mut self,
        connect_id: ConnectId,
        error: ConnectError,
        cx: &mut Context<Self>,
    ) {
        let fault = self.connect_form(cx).map(|form| form.fault_of(&error));
        if let Some(connect) = &mut self.workbench.settings.connect
            && connect.connect_id == connect_id
            && !matches!(connect.step, ConnectStep::Connected { .. })
        {
            connect.faults = fault.into_iter().collect();
            connect.back_to_form();
            self.workbench.settings.cert = None;
            cx.notify();
        }
    }

    /// The connection exists. The page turns to its result and asks what the account can reach.
    pub(super) fn apply_connect_captured(
        &mut self,
        connect_id: ConnectId,
        connection: ConnectionId,
        cx: &mut Context<Self>,
    ) {
        let Some(connect) = &mut self.workbench.settings.connect else {
            return;
        };
        if connect.connect_id != connect_id {
            return;
        }
        connect.step = ConnectStep::Connected { connection };
        self.workbench.settings.cert = None;
        self.check_reach(connection, cx);
        cx.notify();
    }

    /// Ask what a connection can reach: one read for each kind of thing that Kubiq uses.
    pub fn check_reach(&mut self, connection: ConnectionId, cx: &mut Context<Self>) {
        self.workbench.settings.errors.clear();
        self.workbench.settings.reach.insert(connection, None);
        self.bus.send(Message::CheckReach { connection });
        cx.notify();
    }

    pub(super) fn apply_reach(
        &mut self,
        connection: ConnectionId,
        reach: Vec<Reach>,
        cx: &mut Context<Self>,
    ) {
        self.workbench
            .settings
            .reach
            .insert(connection, Some(reach));
        cx.notify();
    }

    /// Answer an `AwaitingCallback` stage with the URL the browser was redirected to. The field
    /// is cleared straight away: the URL carries the authorization code.
    pub fn submit_connect_redirect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self
            .connect_redirect_input
            .read(cx)
            .value()
            .trim()
            .to_string();
        let Some(connect) = &self.workbench.settings.connect else {
            return;
        };
        if value.is_empty() {
            return;
        }
        self.bus.send(Message::SubmitConnectRedirect {
            connect_id: connect.connect_id,
            url: Secret::new(value),
        });
        self.connect_redirect_input
            .update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
    }

    /// Close the page. A flow that did not finish is abandoned, and stored nothing. The
    /// certificate question goes with it: it belongs to this flow.
    pub fn cancel_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(connect) = self.workbench.settings.connect.take()
            && !matches!(
                connect.step,
                ConnectStep::Choosing { .. } | ConnectStep::Connected { .. }
            )
        {
            self.bus.send(Message::CancelConnect {
                connect_id: connect.connect_id,
            });
        }
        self.workbench.settings.cert = None;
        self.workbench.settings.detail.confirm_back = false;
        self.clear_connect_inputs(window, cx);
        cx.notify();
    }

    /// What was typed in the form. `None` while a flow runs and after it: there is no draft, and
    /// Back ends the flow. The provider is not in it: a pick alone is nothing to lose, and the
    /// close button must not ask about it.
    pub fn connect_values(&self, cx: &App) -> Option<Vec<String>> {
        let connect = self.workbench.settings.connect.as_ref()?;
        if !matches!(connect.step, ConnectStep::Choosing { .. }) {
            return None;
        }
        Some(
            [
                &self.login_account_input,
                &self.connect_instance_input,
                &self.connect_client_id_input,
                &self.connect_secret_input,
            ]
            .map(|input| input.read(cx).value().to_string())
            .to_vec(),
        )
    }

    /// The connect page's Back (and Escape): the leave guard on the form, a plain cancel on the
    /// other steps.
    pub fn connect_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let values = self.connect_values(cx);
        if values.is_none_or(|values| self.detail_may_leave(values, cx)) {
            self.cancel_connect(window, cx);
        }
    }

    pub(super) fn clear_connect_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in [
            // The label field is the login modal's — the two modals occlude the settings page
            // that raises them, so neither can be on screen while the other is.
            &self.login_account_input,
            &self.connect_instance_input,
            &self.connect_client_id_input,
            &self.connect_secret_input,
            &self.connect_redirect_input,
        ] {
            input.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }

    /// The success page's second button: a draft project provider on the new connection, in the
    /// project on screen.
    pub fn connect_add_provider(
        &mut self,
        connection: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_connect(window, cx);
        self.open_providers_settings(cx);
        self.create_provider_draft(connection, cx);
    }
}
