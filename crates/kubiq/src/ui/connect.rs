//! The connect page: the provider cards, one form, the steps of a browser flow, and the result.
//!
//! What a provider asks for comes from its own table (`ProviderId`), through
//! [`crate::state::connect::ConnectForm`]. No branch here names a provider. The button is always
//! enabled: a press marks each row that needs an answer, under its field.

use std::collections::BTreeMap;

use gpui::{
    AnyElement, ClipboardItem, Context, ElementId, InteractiveElement as _, IntoElement,
    ParentElement, ScrollAnchor, SharedString, StatefulInteractiveElement as _, Styled, Window,
    div, px,
};
use gpui_component::IconName;
use kubiq_proto::connectors::{AuthKind, Connection, ProviderId, origin};
use kubiq_proto::ids::ConnectionId;
use kubiq_proto::messages::LoginStatus;
use kubiq_proto::providers::Reach;

use crate::app::AppState;
use crate::state::connect::{
    ConnectFaults, ConnectField, ConnectForm, reach_line, short_list_row, sign_in_refused,
};
use crate::state::providers::named;
use crate::state::settings::{ConnectApp, ConnectStep, describe_status};
use crate::theme::{self, Family, Role};
use crate::ui::handler;
use crate::ui::kit::{
    Picker, RowAction, Status, Width, card, choice_group, detail_banners, detail_page,
    detail_page_at, discard_confirm, form_group, ghost_button, icon_button, inline_confirm,
    list_row_with, loading, modal_note, mono, pill_row, primary_button, primary_button_if,
    row_action, row_verb, slab, status_line, text_field, text_field_with, type_tag,
};
use crate::ui::settings::{
    certificate_detail, connection_rename_key, connectors_banner, faint, labelled, login_link_row,
    login_status_kind, note, page_footer, redirect_paste,
};

const PREFIX: &str = "app-settings-connect";

/// How a way in reads. The wire's names are about mechanism; these are about what the user does.
fn way_label(kind: AuthKind, provider: ProviderId) -> &'static str {
    match kind {
        AuthKind::Token => provider
            .token_words()
            .map_or("Access token", |words| words.label),
        AuthKind::Device => "Device code",
        AuthKind::Oauth => "Browser login",
        AuthKind::Probe => "Check",
        AuthKind::Cli => "Signed-in command line",
        AuthKind::Entra => "Microsoft (Entra)",
    }
}

/// How a way in reads on the form. A Microsoft connection can itself be a sign-in of the Azure
/// CLI, and a person who has one looks for that word.
fn way_offer(kind: AuthKind, provider: ProviderId) -> &'static str {
    match kind {
        AuthKind::Entra => "Microsoft connection or Azure CLI",
        _ => way_label(kind, provider),
    }
}

/// A connection in a picker: its name, and that the Azure CLI signs it in.
pub(crate) fn connection_offer(held: &Connection) -> String {
    match held.auth {
        AuthKind::Cli => format!("{} \u{b7} Azure CLI", held.label),
        _ => held.label.clone(),
    }
}

/// A button for each flow of an edition that makes a connection at `provider`, for a form that
/// picks one.
pub(crate) fn new_sign_in_buttons(
    provider: ProviderId,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    crate::ext::connector::flows()
        .iter()
        .filter(|flow| flow.provider == provider)
        .map(|flow| {
            let id = flow.id;
            ghost_button(
                ElementId::Name(format!("connection-new-{}", id.0).into()),
                None,
                format!("{}\u{2026}", flow.label),
                cx.listener(move |this, _, window, cx| this.open_connect_flow(id, window, cx)),
            )
            .into_any_element()
        })
        .collect()
}

/// `line` is what a check found, with a button beside it when the row has a page where a person
/// gives the right.
pub(crate) fn with_reach_link(
    id: String,
    line: AnyElement,
    provider: &str,
    row: &Reach,
) -> AnyElement {
    let Some(url) = row.link.clone().filter(|url| crate::app::is_web_url(url)) else {
        return line;
    };
    let name = id.clone();
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(div().flex_1().min_w(px(0.)).child(line))
        .child(
            div()
                .flex_none()
                .debug_selector(move || name)
                .child(row_verb(
                    ElementId::Name(id.into()),
                    format!("Open {provider}"),
                    true,
                    "",
                    move |_, _, cx| cx.open_url(&url),
                )),
        )
        .into_any_element()
}

/// Why the repositories of a connection can be a short list, from its last check. `None` when the
/// check found no limit, or none ran since Kubiq started.
pub(crate) fn short_list_line(
    app: &AppState,
    id: &str,
    connection: Option<ConnectionId>,
) -> Option<AnyElement> {
    let connection = connection?;
    let found = app.workbench.settings.reach.get(&connection)?.as_deref()?;
    let row = short_list_row(found)?;
    let provider = app.connection(connection)?.provider.label();
    Some(with_reach_link(
        id.to_string(),
        faint(&format!("{}: {}", row.label, row.note)),
        provider,
        row,
    ))
}

// ── The row ─────────────────────────────────────────────────────────

/// One connection: who is signed in, what the last check could reach, and one verb: **Check
/// again**, or **Reconnect** when the sign-in is refused.
pub(super) fn connection_row(
    app: &AppState,
    connection: &Connection,
    now_ms: i64,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = connection.id;
    let label = connection.label.clone();
    let settings = &app.workbench.settings;
    let status = settings.connection_status.get(&id);
    let checked = settings.reach.get(&id);
    let reach = checked.and_then(|found| found.as_deref());
    let pinned = connection
        .instance
        .as_deref()
        .and_then(origin)
        .is_some_and(|at| {
            settings
                .host
                .trusted_certs
                .iter()
                .any(|cert| cert.origin == at)
        });
    let connections = &settings.host.connections;
    // A connection signed in through another one names it, or says that it is gone.
    let via = (connection.auth == AuthKind::Entra).then(|| {
        connection.via.and_then(|via| {
            connections
                .iter()
                .find(|held| held.id == via && held.provider == ProviderId::Entra)
        })
    });
    let way = way_label(connection.auth, connection.provider);
    let way = match via {
        Some(Some(entra)) => format!("{way}, through {}", entra.label),
        _ => way.to_string(),
    };
    let place = connection
        .instance
        .clone()
        .or_else(|| connection.provider.cloud_url().map(str::to_string));
    // The row's title is the name of the connection. One with the name of its product says it once.
    let product = connection.provider.label();
    let detail: Vec<String> = (named(product, &connection.label) != product)
        .then(|| product.to_string())
        .into_iter()
        .chain(place)
        .chain(std::iter::once(way))
        .collect();

    let broken = via == Some(None)
        || reach.is_some_and(sign_in_refused)
        || matches!(
            status,
            Some(LoginStatus::Expired { .. } | LoginStatus::Missing)
        );
    let sub = if via == Some(None) {
        status_line(
            Status::Error,
            "Its Microsoft connection was deleted. Reconnect it.",
        )
    } else if checked.is_some_and(Option::is_none) {
        status_line(Status::Pending, "Checking permissions\u{2026}")
    } else if let Some(refused) = reach.filter(|found| sign_in_refused(found)) {
        status_line(
            Status::Error,
            &format!("The sign-in is refused. {}", refused[0].note),
        )
    } else if let Some(status) = status.filter(|_| broken) {
        status_line(login_status_kind(status), &describe_status(status, now_ms))
    } else {
        let rows = reach.unwrap_or_default().iter().enumerate();
        let noted = rows.filter(|(_, row)| !row.note.is_empty());
        div()
            .child(status_line(
                Status::Ok,
                &reach_line(&connection.account, reach),
            ))
            .children(noted.map(|(at, row)| {
                with_reach_link(
                    format!("app-settings-connection-{id}-reach-{at}"),
                    faint(&format!("{}: {}", row.label, row.note)),
                    product,
                    row,
                )
            }))
            .into_any_element()
    };

    let dependants = connections
        .iter()
        .filter(|held| held.auth == AuthKind::Entra && held.via == Some(id))
        .count();
    let disconnect_question = match dependants {
        0 => "Disconnect? Its stored token is deleted.".to_string(),
        1 => "Disconnect? Its stored token is deleted. 1 connection signs in through it and stops \
              working."
            .to_string(),
        many => format!(
            "Disconnect? Its stored token is deleted. {many} connections sign in through it and \
             stop working."
        ),
    };
    let key = format!("app-settings-connection-{id}-disconnect");
    let rename_key = connection_rename_key(id);
    let pending = settings.row_confirm.as_deref();
    let actions = if pending == Some(rename_key.as_str()) {
        let value = app.account_rename_input.read(cx).value().trim().to_string();
        let reason = if value.is_empty() {
            "Type a name first"
        } else if value == label {
            "The name is unchanged"
        } else {
            ""
        };
        vec![
            text_field(
                ElementId::Name(format!("{rename_key}-field").into()),
                &app.account_rename_input,
                Width::Fixed(px(200.)),
                window,
                cx,
            )
            .into_any_element(),
            ghost_button(
                ElementId::Name(format!("{rename_key}-cancel").into()),
                None,
                "Cancel",
                cx.listener(|this, _, _, cx| this.keep_row(cx)),
            )
            .into_any_element(),
            primary_button_if(
                ElementId::Name(format!("{rename_key}-save").into()),
                None,
                "Save",
                reason.is_empty(),
                reason,
                cx.listener(move |this, _, _, cx| this.save_connection_rename(id, cx)),
            )
            .into_any_element(),
        ]
    } else if pending == Some(key.as_str()) {
        vec![inline_confirm(
            &key,
            &disconnect_question,
            "Disconnect",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.disconnect_connection(id, cx)),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )]
    } else {
        vec![
            if broken {
                row_verb(
                    ElementId::Name(format!("app-settings-connection-{id}-reconnect").into()),
                    "Reconnect",
                    true,
                    "",
                    cx.listener(move |this, _, window, cx| this.reconnect(id, window, cx)),
                )
            } else {
                row_verb(
                    ElementId::Name(format!("app-settings-connection-{id}-check").into()),
                    "Check again",
                    true,
                    "",
                    cx.listener(move |this, _, _, cx| this.check_reach(id, cx)),
                )
            },
            row_action(
                ElementId::Name(format!("app-settings-connection-{id}-rename").into()),
                RowAction::Rename,
                cx.listener(move |this, _, window, cx| {
                    this.start_connection_rename(id, label.clone(), window, cx)
                }),
            )
            .tip("Rename")
            .into_any_element(),
            row_action(
                ElementId::Name(format!("app-settings-connection-{id}-disconnect").into()),
                RowAction::Delete,
                cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
            )
            .tip("Disconnect")
            .into_any_element(),
        ]
    };
    list_row_with(
        ElementId::Name(format!("app-settings-connection-{id}").into()),
        &connection.label,
        &detail.join(" \u{b7} "),
        if pinned {
            vec![type_tag("Pinned")]
        } else {
            Vec::new()
        },
        actions,
        Some(sub),
    )
}

// ── The page ────────────────────────────────────────────────────────

/// The connect flow, as a drill-in page of the Connections tab. A certificate that the flow stopped
/// on replaces the page until it is answered.
pub(super) fn page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(connect) = app.workbench.settings.connect.clone() else {
        return div().into_any_element();
    };
    if app.workbench.settings.cert.is_some() {
        return certificate_detail(app, cx);
    }
    let view = cx.entity();
    let provider = connect.provider.label();
    // Only the form holds a draft (`AppState::connect_values`), so only it can raise this.
    let confirm = app.workbench.settings.detail.confirm_back.then(|| {
        discard_confirm(
            PREFIX,
            cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let cancel = |cx: &mut Context<AppState>| {
        page_footer(vec![
            ghost_button(
                "app-settings-connect-cancel",
                Some(IconName::Close),
                "Cancel",
                cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
            )
            .into_any_element(),
        ])
    };

    let waiting = matches!(
        connect.step,
        ConnectStep::Starting | ConnectStep::Opening | ConnectStep::Exchanging
    );
    let (crumbs, body, footer): (Vec<&str>, Vec<AnyElement>, AnyElement) = match &connect.step {
        ConnectStep::Choosing { provider: None, .. } => (
            vec!["Connectors", "Add a connection"],
            cards(cx),
            cancel(cx),
        ),
        // A pasted token is checked with the form in view: the answer is beside its row.
        _ if matches!(connect.step, ConnectStep::Choosing { .. })
            || (waiting && connect.auth == Some(AuthKind::Token)) =>
        {
            let Some(asked) = app.connect_form(cx) else {
                return div().into_any_element();
            };
            let verb = if connect.replaces.is_some() {
                "Reconnect"
            } else {
                "Add a connection"
            };
            (
                vec!["Connectors", verb, provider],
                form(app, &asked, &connect.faults, window, cx),
                form_footer(&asked, connect.replaces.is_some(), waiting, cx),
            )
        }
        ConnectStep::DeviceCode {
            user_code,
            verification_url,
            expires_in,
        } => (
            vec!["Connectors", provider, "Enter this code"],
            vec![device_code(user_code, verification_url, *expires_in, cx)],
            cancel(cx),
        ),
        ConnectStep::AwaitingCallback { port, url } => (
            vec!["Connectors", provider, "Waiting for the browser"],
            vec![
                note(
                    &format!(
                        "Finish the sign-in in your browser. If it did not open, use the link. \
                         Kubiq waits for the answer on port {port}."
                    ),
                    theme::text_muted(),
                ),
                login_link_row(0, url.clone(), cx),
                redirect_paste(
                    app,
                    "app-settings-connect-redirect",
                    window,
                    cx,
                    AppState::submit_connect_redirect,
                ),
            ],
            cancel(cx),
        ),
        ConnectStep::Connected { connection } => {
            let title = format!("{provider} is connected");
            return detail_page(
                PREFIX,
                &["Connectors", &title],
                move |_, window, cx| view.update(cx, |this, cx| this.connect_back(window, cx)),
                connectors_banner(app, cx),
                result(app, *connection, connect.replaces.is_some()),
                result_footer(app, *connection, cx),
            );
        }
        step => {
            let text = match step {
                ConnectStep::AwaitingCertificate => {
                    "Waiting on the server's certificate\u{2026}".to_string()
                }
                ConnectStep::Exchanging => "Finishing the sign-in\u{2026}".to_string(),
                _ => format!("Starting a {provider} sign-in\u{2026}"),
            };
            (
                vec!["Connectors", provider, "Connecting"],
                vec![loading("app-settings-connect-waiting", Some(&text)).into_any_element()],
                cancel(cx),
            )
        }
    };

    let ext_banner = connect
        .ext
        .and_then(crate::ext::connector::flow)
        .and_then(|flow| (flow.banner)(app, cx));
    detail_page_at(
        PREFIX,
        &crumbs,
        move |_, window, cx| view.update(cx, |this, cx| this.connect_back(window, cx)),
        detail_banners([confirm, connectors_banner(app, cx), ext_banner]),
        body,
        footer,
        Some(&app.connect_scroll),
    )
}

/// Step one: a card for each provider, with what Kubiq uses it for.
fn cards(cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let cards = ProviderId::all().iter().copied().map(|provider| {
        card(
            ElementId::Name(format!("{PREFIX}-provider-{provider:?}").into()),
            theme::border(),
            false,
        )
        .w(px(210.))
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .cursor_pointer()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_strong())
                .child(SharedString::from(provider.label())),
        )
        .child(faint(provider.uses()))
        .on_click(cx.listener(move |this, _, _, cx| this.pick_connect_provider(provider, cx)))
    });
    vec![
        note(
            "Pick where to sign in. Each provider asks only for what it needs.",
            theme::text_muted(),
        ),
        div()
            .pt_3()
            .flex()
            .flex_wrap()
            .gap_3()
            .children(cards)
            .into_any_element(),
    ]
}

/// A row of the form with its refusal under the field.
fn row(
    (faults, anchors): (&ConnectFaults, &Anchors),
    field: ConnectField,
    label: &str,
    about: &str,
    control: AnyElement,
) -> AnyElement {
    let control = match faults.get(&field) {
        None => control,
        Some(fault) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(control)
            .child(status_line(Status::Error, fault))
            .into_any_element(),
    };
    div()
        .id(ElementId::Name(format!("{PREFIX}-row-{field:?}").into()))
        .anchor_scroll(anchors.get(&field).cloned())
        .child(labelled(label, about, control))
        .into_any_element()
}

/// The line over a form with several faults: "3 rows need an answer", and a button for each that
/// goes to it. One fault is said by its own row.
fn summary(
    form: &ConnectForm,
    faults: &ConnectFaults,
    anchors: &Anchors,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if faults.len() < 2 {
        return None;
    }
    let names = faults.keys().copied().map(|field| {
        let anchor = anchors.get(&field).cloned();
        row_verb(
            ElementId::Name(format!("{PREFIX}-goto-{field:?}").into()),
            form.row_label(field),
            true,
            "",
            cx.listener(move |this, _, window, cx| {
                if let Some(anchor) = &anchor {
                    anchor.scroll_to(window, cx);
                }
                this.focus_connect_field(field, window, cx);
            }),
        )
    });
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(status_line(
                Status::Error,
                &format!("{} rows need an answer. Go to:", faults.len()),
            ))
            .child(pill_row(names))
            .into_any_element(),
    )
}

/// Where each row is on the page.
type Anchors = BTreeMap<ConnectField, ScrollAnchor>;

/// Step two: only what this provider and this way in need, in the order a person has the answers.
fn form(
    app: &AppState,
    form: &ConnectForm,
    faults: &ConnectFaults,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let provider = form.provider;
    let way = form.way();
    let view = cx.entity();
    let anchors: Anchors = faults
        .keys()
        .map(|field| (*field, ScrollAnchor::for_handle(app.connect_scroll.clone())))
        .collect();
    let marks = (faults, &anchors);
    let mut rows = Vec::new();

    // ── Sign in with ────────────────────────────────────────────────
    // A way that cannot work stays in the row, disabled. Its reason names it.
    let ways = form.ways();
    let picked = app.connect_ext().and_then(crate::ext::connector::flow);
    let pills = ways.iter().copied().map(|(kind, blocked)| {
        let view = view.clone();
        choice_group(
            ElementId::Name(format!("{PREFIX}-way-{kind:?}").into()),
            &[(way_offer(kind, provider), blocked)],
            usize::from(way != Some(kind)),
            blocked.is_none(),
            move |_, _, cx| view.update(cx, |this, cx| this.pick_connect_auth(kind, cx)),
        )
        .into_any_element()
    });
    // An edition's flows follow the ways of the provider. A renewal keeps the way it had.
    let again = app
        .workbench
        .settings
        .connect
        .as_ref()
        .is_some_and(|connect| connect.replaces.is_some());
    // A provider that a Microsoft connection signs in offers the flows that make one too.
    let through = ways
        .iter()
        .any(|(kind, blocked)| *kind == AuthKind::Entra && blocked.is_none());
    let flows = crate::ext::connector::flows()
        .iter()
        .filter(|flow| {
            !again && (flow.provider == provider || through && flow.provider == ProviderId::Entra)
        })
        .map(|flow| {
            let view = view.clone();
            let id = flow.id;
            let own = flow.provider == provider;
            choice_group(
                ElementId::Name(format!("{PREFIX}-ext-{}", id.0).into()),
                &[(flow.label, None)],
                usize::from(picked.is_none_or(|picked| picked.id != id)),
                true,
                move |_, _, cx| {
                    view.update(cx, |this, cx| match own {
                        true => this.pick_connect_ext(id, cx),
                        false => this.connect_through(id, cx),
                    })
                },
            )
            .into_any_element()
        });
    let ways = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(pill_row(pills.chain(flows)))
        .children(picked.map(|flow| faint(flow.note)))
        .children(app.connect_returns().map(|back| {
            faint(&format!(
                "After the sign-in, Kubiq goes back to the {} form with this connection.",
                back.provider.label()
            ))
        }))
        .children(ways.iter().filter_map(|(kind, blocked)| {
            let label = way_offer(*kind, provider);
            blocked.map(|why| faint(&format!("\u{201c}{label}\u{201d} cannot be used. {why}")))
        }));
    rows.push(row(
        marks,
        ConnectField::Way,
        "Sign in with",
        "",
        ways.into_any_element(),
    ));

    // ── Where ───────────────────────────────────────────────────────
    if provider.asks_where() {
        let cloud = provider
            .cloud_url()
            .map(|url| url.trim_start_matches("https://"))
            .unwrap_or("Cloud");
        let view = view.clone();
        rows.push(labelled(
            "Where",
            "",
            choice_group(
                "app-settings-connect-where",
                &[(cloud, None), ("Own server", None)],
                usize::from(form.own_server),
                true,
                move |ix, _, cx| {
                    view.update(cx, |this, cx| this.set_connect_own_server(ix == 1, cx))
                },
            )
            .into_any_element(),
        ));
    }

    // ── Application ─────────────────────────────────────────────────
    if form.browses() {
        let offered = app.connect_applications(form);
        if offered.len() > 1 {
            rows.push(row(
                marks,
                ConnectField::Application,
                "Application",
                "The registration that asks for your consent.",
                application_picker(app, form, offered, cx),
            ));
        }
    }
    if form.asks_client_id() {
        rows.push(row(
            marks,
            ConnectField::ClientId,
            "Application id",
            "The id of an application that is registered there. A registration under App \
             registrations keeps it for the next time.",
            text_field(
                "app-settings-connect-client-id",
                &app.connect_client_id_input,
                Width::Fill,
                window,
                cx,
            )
            .into_any_element(),
        ));
    }
    if way == Some(AuthKind::Entra) {
        rows.push(row(
            marks,
            ConnectField::Via,
            "Microsoft connection",
            "It signs in. An Azure CLI sign-in is one too. Kubiq asks it for a token at each use and \
             stores none here.",
            entra_picker(app, form.via, cx),
        ));
    }

    // ── Address ─────────────────────────────────────────────────────
    if form.asks_address()
        && let Some(words) = provider.address()
    {
        let label = if provider.address_optional() {
            format!("{} \u{b7} optional", words.label)
        } else {
            words.label.to_string()
        };
        rows.push(row(
            marks,
            ConnectField::Address,
            &label,
            words.note,
            text_field(
                "app-settings-connect-instance",
                &app.connect_instance_input,
                Width::Fill,
                window,
                cx,
            )
            .into_any_element(),
        ));
    }

    // ── Token ───────────────────────────────────────────────────────
    if way == Some(AuthKind::Token)
        && let Some(words) = provider.token_words()
    {
        let page = provider.token_page(form.instance().as_deref());
        let field = div()
            .flex()
            .items_center()
            .gap_2()
            .child(text_field_with(
                "app-settings-connect-secret",
                &app.connect_secret_input,
                Width::Fill,
                window,
                cx,
                |input| input.mask_toggle(),
            ))
            .children(page.map(|url| {
                ghost_button(
                    "app-settings-connect-token-page",
                    Some(IconName::Globe),
                    "Create one",
                    cx.listener(move |_, _, _, cx| cx.open_url(&url)),
                )
            }));
        rows.push(row(
            marks,
            ConnectField::Token,
            words.label,
            &format!("Needs: {}", words.permissions),
            field.into_any_element(),
        ));
    }

    rows.push(row(
        marks,
        ConnectField::Name,
        "Name",
        "",
        text_field(
            "app-settings-connect-name",
            &app.login_account_input,
            Width::Fill,
            window,
            cx,
        )
        .into_any_element(),
    ));

    let mut body = vec![note(&format!("{}.", provider.uses()), theme::text_muted())];
    body.extend(summary(form, faults, &anchors, cx));
    body.push(form_group("Connection", rows));
    body.extend(
        faults
            .get(&ConnectField::Flow)
            .map(|fault| status_line(Status::Error, fault)),
    );
    body
}

/// The form's footer. Connect is enabled whatever the form holds: the press says what is missing.
fn form_footer(
    form: &ConnectForm,
    again: bool,
    waiting: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let token = form.way() == Some(AuthKind::Token);
    let mut buttons = Vec::new();
    if !again && !waiting {
        buttons.push(
            ghost_button(
                "app-settings-connect-other",
                Some(IconName::ArrowLeft),
                "Other provider",
                cx.listener(|this, _, _, cx| this.connect_other_provider(cx)),
            )
            .into_any_element(),
        );
    }
    buttons.push(
        ghost_button(
            "app-settings-connect-cancel",
            Some(IconName::Close),
            "Cancel",
            cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
        )
        .into_any_element(),
    );
    buttons.push(if waiting {
        loading("app-settings-connect-checking", Some("Checking\u{2026}")).into_any_element()
    } else {
        primary_button(
            "app-settings-connect-start",
            None,
            if token { "Connect" } else { "Sign in" },
            cx.listener(|this, _, _, cx| this.start_connect(cx)),
        )
        .into_any_element()
    });
    page_footer(buttons)
}

// ── The result ──────────────────────────────────────────────────────

/// What the new connection can do, read once for each kind of thing.
fn result(app: &AppState, id: ConnectionId, again: bool) -> Vec<AnyElement> {
    let held = app.connection(id);
    let account = held.map(|held| held.account.clone()).unwrap_or_default();
    let provider = held.map_or("", |held| held.provider.label());
    let mut body = vec![status_line(Status::Ok, &reach_line(&account, None))];
    match app.workbench.settings.reach.get(&id) {
        None | Some(None) => body.push(
            loading(
                "app-settings-connect-reach",
                Some("Checking permissions\u{2026}"),
            )
            .into_any_element(),
        ),
        Some(Some(found)) => {
            let rows: Vec<AnyElement> = found
                .iter()
                .enumerate()
                .skip(usize::from(!sign_in_refused(found)))
                .map(|(at, row)| {
                    let what = if row.ok { "can" } else { "cannot" };
                    let mut text = format!("{} \u{b7} {what}", row.label);
                    if !row.note.is_empty() {
                        text.push_str(&format!(". {}", row.note));
                    }
                    with_reach_link(
                        format!("app-settings-connect-reach-{at}"),
                        status_line(if row.ok { Status::Ok } else { Status::Error }, &text),
                        provider,
                        row,
                    )
                })
                .collect();
            if !rows.is_empty() {
                body.push(form_group("Permissions", rows));
            }
        }
    }
    if again {
        body.push(note(
            "Everything that uses this connection goes on with the new sign-in, in every project.",
            theme::text_muted(),
        ));
    }
    body
}

fn result_footer(app: &AppState, id: ConnectionId, cx: &mut Context<AppState>) -> AnyElement {
    let offered = app.project(cx).is_some()
        && app
            .connection(id)
            .is_some_and(|held| app.providers.info_for(held).is_some());
    let limited = matches!(
        app.workbench.settings.reach.get(&id),
        Some(Some(found)) if found.iter().any(|row| !row.ok)
    );
    let mut buttons = Vec::new();
    if limited {
        buttons.push(
            ghost_button(
                "app-settings-connect-check-again",
                None,
                "Check again",
                cx.listener(move |this, _, _, cx| this.check_reach(id, cx)),
            )
            .into_any_element(),
        );
    }
    if offered {
        buttons.push(
            ghost_button(
                "app-settings-connect-add-provider",
                Some(IconName::Plus),
                "Add a project provider with it",
                cx.listener(move |this, _, window, cx| this.connect_add_provider(id, window, cx)),
            )
            .into_any_element(),
        );
    }
    buttons.push(
        primary_button(
            "app-settings-connect-done",
            None,
            "Done",
            cx.listener(|this, _, window, cx| this.cancel_connect(window, cx)),
        )
        .into_any_element(),
    );
    page_footer(buttons)
}

// ── Pickers and the device code ─────────────────────────────────────

fn application_picker(
    app: &AppState,
    form: &ConnectForm,
    offered: Vec<ConnectApp>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let registered = &app.workbench.settings.host.oauth_apps;
    let items: Vec<String> = offered
        .iter()
        .map(|one| match one {
            ConnectApp::Bundled => "Kubiq".to_string(),
            ConnectApp::Instance => "Another application\u{2026}".to_string(),
            ConnectApp::Registration(id) => registered
                .iter()
                .find(|held| held.id == *id)
                .map(|held| match &held.origin {
                    Some(origin) => format!("{} \u{b7} {origin}", held.name),
                    None => held.name.clone(),
                })
                .unwrap_or_default(),
        })
        .collect();
    let selected = offered.iter().position(|one| *one == form.app).unwrap_or(0);
    let open = app
        .workbench
        .settings
        .connect
        .as_ref()
        .is_some_and(|connect| connect.app_open);
    Picker::new(
        "app-settings-connect-app",
        items.get(selected).cloned().unwrap_or_default(),
    )
    .items(items)
    .selected(selected)
    .open(open)
    .above_modal()
    .on_toggle(handler(&view, |this, _, cx| {
        this.toggle_connect_app_picker(cx)
    }))
    .on_pick({
        let view = view.clone();
        move |index, _, cx| {
            if let Some(one) = offered.get(index).copied() {
                view.update(cx, |this, cx| this.pick_connect_app(one, cx));
            }
        }
    })
    .on_dismiss(handler(&view, |this, _, cx| {
        this.toggle_connect_app_picker(cx)
    }))
    .into_any_element()
}

/// The Entra connection that signs the new one in. The last item turns the page to the Entra
/// provider.
fn entra_picker(
    app: &AppState,
    picked: Option<ConnectionId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let settings = &app.workbench.settings;
    let open = settings
        .connect
        .as_ref()
        .is_some_and(|connect| connect.via_open);
    let (ids, mut items): (Vec<ConnectionId>, Vec<String>) = settings
        .host
        .connections
        .iter()
        .filter(|held| held.provider == ProviderId::Entra)
        .map(|held| {
            let label = connection_offer(held);
            let name = match held.account.as_str() {
                "" => label,
                account => format!("{label} \u{b7} {account}"),
            };
            (held.id, name)
        })
        .unzip();
    let selected = ids.iter().position(|id| Some(*id) == picked);
    let label = selected
        .and_then(|index| items.get(index).cloned())
        .unwrap_or_else(|| "Choose\u{2026}".to_string());
    items.push("New Microsoft connection\u{2026}".to_string());
    let mut picker = Picker::new("app-settings-connect-via", label)
        .items(items)
        .open(open)
        .above_modal()
        .on_toggle(handler(&view, |this, _, cx| {
            this.toggle_connect_via_picker(cx)
        }))
        .on_pick({
            let view = view.clone();
            move |index, _, cx| match ids.get(index).copied() {
                Some(id) => view.update(cx, |this, cx| this.pick_connect_via(id, cx)),
                None => view.update(cx, |this, cx| this.connect_new_entra(cx)),
            }
        })
        .on_dismiss(handler(&view, |this, _, cx| {
            this.toggle_connect_via_picker(cx)
        }));
    if let Some(index) = selected {
        picker = picker.selected(index);
    }
    picker.into_any_element()
}

/// The device flow: a code to type somewhere else. Drawn large and monospaced because it is
/// transcribed by hand, and offered to the clipboard beside it.
pub(super) fn device_code(
    user_code: &str,
    verification_url: &str,
    expires_in: u64,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let copy = user_code.to_string();
    div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(modal_note(&format!(
            // settings-lint: allow
            "Open the link below and type this code. It is good for about {} minutes.",
            expires_in / 60
        )))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(slab(theme::accent()).px_3().py_2().child(
                    mono(user_code.to_string(), theme::text()).text_size(theme::font_display()),
                ))
                .child(icon_button(
                    "app-settings-connect-code-copy",
                    IconName::Copy,
                    "Copy code",
                    false,
                    cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }),
                )),
        )
        .child(login_link_row(0, verification_url.to_string(), cx))
        .into_any_element()
}
