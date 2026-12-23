//! The storage connection form: Add and Edit a storage connection, as a drill-in page of the
//! Storage section. It draws in place of the list, with Back, a pinned footer (Delete, Cancel,
//! Save) and the "Discard unsaved changes?" question a changed form raises on Back.
//!
//! **Drawn from the driver's `DriverSpec` only.** The page branches on `FieldKind`, `AuthKind` and
//! `Caps`, never on a driver id. Top to bottom: the name, the driver (a new connection only), one
//! row per field, the credential choice and its rows, read-only, and the answer to the last Test.
//!
//! **Secret parts are write-only.** Their fields are empty on open, even when parts are saved. The
//! line under them comes from the list's `SecretState`. Nothing typed keeps what is filed.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};

use kubiq_proto::connectors::{Connection, ProviderId};
use kubiq_proto::settings::SshProfile;
use kubiq_proto::store::{AuthKind, DriverSpec, FieldKind, SecretState, StoreAgentAccess};

use crate::app::AppState;
use crate::state::store::form::{StoreConnForm, StoreFormInputs, provider_is};
use crate::state::workbench::MenuId;
use crate::theme::{self, Family, Role};
use crate::ui::choice_dropdown;
use crate::ui::connect::{connection_offer, new_sign_in_buttons};
use crate::ui::kit::{
    Status, Width, check_box, choice_group, delete_control, detail_footer, detail_page, form_group,
    ghost_button, hint_row, inline_confirm, status_line, text_field, text_field_with, toggle_pill,
};

/// How wide every control in the right-hand column is drawn.
const CONTROL_WIDTH: f32 = theme::SETTINGS_CONTROL_WIDTH;
/// A port field's width at `ui_scale = 1.0`.
const PORT_WIDTH: f32 = 90.0;

/// The page.
pub fn page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(store) = app.store(cx) else {
        return div().into_any_element();
    };
    let Some(form) = store.form.as_ref() else {
        return div().into_any_element();
    };
    let Some(inputs) = form.inputs.as_ref() else {
        return div().into_any_element();
    };
    let driver = store.driver(&form.driver);
    let view = cx.entity();
    let id = "store-form";

    let mut where_rows = vec![hint_row(
        "store-form-name-hint",
        "Name",
        "What the explorer and the tabs call this connection.",
        text_field(
            "store-form-name",
            &inputs.name,
            Width::Fixed(px(CONTROL_WIDTH)),
            window,
            cx,
        )
        .into_any_element(),
    )];
    if form.is_new {
        where_rows.push(driver_row(
            &store.drivers,
            form,
            app.workbench.open_menu,
            cx,
        ));
    }
    let mut body = Vec::new();
    match driver {
        Some(driver) => {
            for field in &driver.fields {
                where_rows.push(field_row(form, inputs, &field.key, driver, window, cx));
            }
            body.push(form_group("Connection", where_rows));
            body.push(form_group(
                "Credential",
                credential_rows(app, form, inputs, driver, window, cx),
            ));
        }
        None => {
            where_rows.push(status_line(
                Status::Warning,
                &format!("The driver {} is not available on this host.", form.driver),
            ));
            body.push(form_group("Connection", where_rows));
        }
    }
    body.push(form_group(
        "Access",
        vec![
            hint_row(
            "store-form-readonly-hint",
            "Access",
            "A read-only connection refuses upload, delete, copy and new folder before the driver \
             hears of them.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(toggle_pill(
                    "store-form-readonly",
                    "Read-only",
                    theme::db_read_only(),
                    form.read_only,
                    cx.listener(|this, _, _, cx| {
                        this.edit_store_form(cx, |form| form.read_only = !form.read_only)
                    }),
                ))
                .into_any_element(),
            ),
            agents_row(form, cx),
        ],
    ));

    let mut test = vec![
        div()
            .flex()
            .child(ghost_button(
                "store-form-test",
                None,
                "Test",
                cx.listener(|this, _, _, cx| this.test_store_form(cx)),
            ))
            .into_any_element(),
    ];
    if let Some(line) = super::probe_line(store, form.probe.as_ref()) {
        test.push(line);
    }
    if let Some(error) = form.error.as_deref() {
        test.push(status_line(
            Status::Error,
            &crate::ui::kit::plain_error(error),
        ));
    }
    body.push(form_group("Test", test));

    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "store-form-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_store_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let conn = form.id;
    let delete = (!form.is_new).then(|| {
        delete_control(
            id,
            "this connection",
            app.workbench.settings.detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.delete_store_form_connection(conn, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        id,
        driver.is_some(),
        "The driver is not available on this host.",
        delete,
        cx.listener(|this, _, _, cx| this.close_store_form(cx)),
        cx.listener(|this, _, _, cx| this.save_store_form(cx)),
    );
    let name = inputs.name.read(cx).value().trim().to_string();
    let crumb = match (form.is_new, name.is_empty()) {
        (true, _) => "Add connection".to_string(),
        (false, true) => "Edit connection".to_string(),
        (false, false) => name,
    };
    detail_page(
        id,
        &["Storage", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.store_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_store_form(cx);
                }
            })
        },
        banner,
        body,
        footer,
    )
}

/// What agents may do with the connection through the `kubiq-store-*` servers. Read-write is not
/// offered on a read-only connection: the pick is refused and the tip says why.
fn agents_row(form: &StoreConnForm, cx: &mut Context<AppState>) -> AnyElement {
    let levels = [
        ("None", StoreAgentAccess::None),
        ("Read-only", StoreAgentAccess::Ro),
        ("Read-write", StoreAgentAccess::Rw),
    ];
    let rw_tip = form
        .read_only
        .then_some("Not available on a read-only connection.");
    let options: Vec<(&str, Option<&str>)> = levels
        .iter()
        .map(|(label, access)| (*label, rw_tip.filter(|_| *access == StoreAgentAccess::Rw)))
        .collect();
    let selected = levels
        .iter()
        .position(|(_, access)| *access == form.agent_access())
        .unwrap_or(0);
    let view = cx.entity();
    hint_row(
        "store-form-agent-access-hint",
        "Agents",
        "What an agent may do with this connection through the storage MCP servers. Every \
         upload, delete and copy waits for your Apply. Read-write needs a connection that is not \
         read-only.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(choice_group(
                "store-form-agent-access",
                &options,
                selected,
                true,
                move |ix, _, cx| {
                    let Some((_, access)) = levels.get(ix).copied() else {
                        return;
                    };
                    view.update(cx, |this, cx| {
                        this.edit_store_form(cx, |form| {
                            if access != StoreAgentAccess::Rw || !form.read_only {
                                form.agent = access;
                            }
                        })
                    });
                },
            ))
            .into_any_element(),
    )
}

/// The driver choice of a new connection.
fn driver_row(
    drivers: &[DriverSpec],
    form: &StoreConnForm,
    menu: Option<MenuId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let options: Vec<(&str, Option<&str>)> =
        drivers.iter().map(|d| (d.label.as_str(), None)).collect();
    let ids: Vec<String> = drivers.iter().map(|d| d.id.clone()).collect();
    let selected = ids.iter().position(|id| *id == form.driver).unwrap_or(0);
    let view = cx.entity();
    hint_row(
        "store-form-driver-hint",
        "Kind",
        "The kind of store. Its fields and credential choices follow.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(choice_dropdown(
                &cx.entity(),
                menu,
                "store-form-driver",
                &options,
                selected,
                move |ix, window, cx| {
                    let Some(id) = ids.get(ix).cloned() else {
                        return;
                    };
                    view.update(cx, |this, cx| this.pick_store_form_driver(id, window, cx));
                },
            ))
            .into_any_element(),
    )
}

/// One field of the driver's spec, drawn by its kind.
fn field_row(
    form: &StoreConnForm,
    inputs: &StoreFormInputs,
    key: &str,
    driver: &DriverSpec,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(field) = driver.field(key) else {
        return div().into_any_element();
    };
    let row_id = format!("store-form-field-{key}");
    let label = match field.required {
        true => field.label.clone(),
        false => format!("{} (optional)", field.label),
    };
    let hint = field.help.clone().unwrap_or_else(|| field.label.clone());
    let control = match &field.kind {
        FieldKind::Bool => {
            let on = form.params.get(key).is_some_and(|v| v == "true");
            let k = key.to_string();
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(check_box(
                    format!("{row_id}-check"),
                    on,
                    cx.listener(move |this, _, _, cx| {
                        let k = k.clone();
                        this.edit_store_form(cx, move |form| {
                            let next = match on {
                                true => "false",
                                false => "true",
                            };
                            form.params.insert(k, next.to_string());
                        })
                    }),
                ))
                .into_any_element()
        }
        FieldKind::Choice(choices) => {
            let options: Vec<(&str, Option<&str>)> =
                choices.iter().map(|c| (c.as_str(), None)).collect();
            let current = form.params.get(key);
            let selected = choices
                .iter()
                .position(|c| Some(c) == current)
                .unwrap_or(usize::MAX);
            let choices = choices.clone();
            let k = key.to_string();
            let view = cx.entity();
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(choice_group(
                    format!("{row_id}-choice"),
                    &options,
                    selected,
                    true,
                    move |ix, _, cx| {
                        let Some(value) = choices.get(ix).cloned() else {
                            return;
                        };
                        let k = k.clone();
                        view.update(cx, |this, cx| {
                            this.edit_store_form(cx, move |form| {
                                form.params.insert(k, value);
                            })
                        });
                    },
                ))
                .into_any_element()
        }
        FieldKind::Text | FieldKind::Port | FieldKind::Path | FieldKind::Url => {
            let Some(input) = inputs.fields.get(key) else {
                return div().into_any_element();
            };
            let width = match field.kind {
                FieldKind::Port => PORT_WIDTH,
                _ => CONTROL_WIDTH,
            };
            text_field(
                format!("{row_id}-text"),
                input,
                Width::Fixed(px(width)),
                window,
                cx,
            )
            .into_any_element()
        }
    };
    hint_row(row_id, &label, &hint, control)
}

/// The credential choice and the rows its kind needs.
fn credential_rows(
    app: &AppState,
    form: &StoreConnForm,
    inputs: &StoreFormInputs,
    driver: &DriverSpec,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    if driver.auth.len() > 1 {
        let options: Vec<(&str, Option<&str>)> = driver
            .auth
            .iter()
            .map(|a| (a.label.as_str(), None))
            .collect();
        let ids: Vec<String> = driver.auth.iter().map(|a| a.id.clone()).collect();
        let selected = ids.iter().position(|id| *id == form.auth).unwrap_or(0);
        let view = cx.entity();
        rows.push(hint_row(
            "store-form-auth-hint",
            "Sign in with",
            "Where the credential comes from.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(choice_dropdown(
                    &cx.entity(),
                    app.workbench.open_menu,
                    "store-form-auth",
                    &options,
                    selected,
                    move |ix, _, cx| {
                        let Some(auth) = ids.get(ix).cloned() else {
                            return;
                        };
                        view.update(cx, |this, cx| {
                            this.edit_store_form(cx, move |form| form.auth = auth)
                        });
                    },
                ))
                .into_any_element(),
        ));
    }
    match form.auth_kind(driver) {
        None => rows.push(status_line(Status::Warning, "Choose a credential.")),
        Some(AuthKind::None) => rows.push(note_row(
            "No credential. The store must allow anonymous reads.",
        )),
        Some(AuthKind::Ambient { chain }) => rows.push(note_row(&format!(
            "The host signs in through {chain}. Nothing is saved here."
        ))),
        Some(AuthKind::Secret { parts }) => {
            for part in parts {
                let Some(input) = inputs.secrets.get(&part.key) else {
                    continue;
                };
                let field = match part.masked {
                    true => text_field_with(
                        format!("store-form-secret-{}", part.key),
                        input,
                        Width::Fixed(px(CONTROL_WIDTH)),
                        window,
                        cx,
                        |input| input.mask_toggle(),
                    ),
                    false => text_field(
                        format!("store-form-secret-{}", part.key),
                        input,
                        Width::Fixed(px(CONTROL_WIDTH)),
                        window,
                        cx,
                    ),
                };
                rows.push(hint_row(
                    format!("store-form-secret-{}-hint", part.key),
                    &part.label,
                    "Sealed on this machine. Kubiq never shows it again.",
                    field.into_any_element(),
                ));
            }
            rows.push(secret_line(form, cx));
        }
        Some(AuthKind::SshProfile) => rows.push(ssh_row(
            form,
            &app.workbench.settings.host.ssh_profiles,
            app.workbench.open_menu,
            cx,
        )),
        Some(AuthKind::Connection { provider, .. }) => rows.push(connection_row(
            form,
            &app.workbench.settings.host.connections,
            provider,
            app.workbench.open_menu,
            cx,
        )),
    }
    rows
}

/// A line of muted text in the form.
fn note_row(text: &str) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(text.to_string())
        .into_any_element()
}

/// What the host holds for the secret parts, and Forget.
fn secret_line(form: &StoreConnForm, cx: &mut Context<AppState>) -> AnyElement {
    let (word, colour) = match (form.forget, form.secret) {
        (true, _) => (
            "Forgotten on Save. Type new parts to replace them.",
            theme::warning(),
        ),
        (false, SecretState::Saved) => (
            "Saved. Leave the fields empty to keep it, or type to replace it.",
            theme::text_faint(),
        ),
        (false, SecretState::Missing) => ("Not available. Type the parts again.", theme::warning()),
        (false, SecretState::None) => ("Nothing saved yet.", theme::text_faint()),
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(colour)
                .child(word),
        )
        .children(
            (form.secret == SecretState::Saved && !form.forget).then(|| {
                ghost_button(
                    "store-form-forget",
                    None,
                    "Forget",
                    cx.listener(|this, _, _, cx| {
                        this.edit_store_form(cx, |form| form.forget = true)
                    }),
                )
            }),
        )
        .into_any_element()
}

/// The SSH profile picker. A profile the form names that is gone is warned about.
fn ssh_row(
    form: &StoreConnForm,
    profiles: &[SshProfile],
    menu: Option<MenuId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let options: Vec<(&str, Option<&str>)> = profiles
        .iter()
        .map(|profile| (profile.name.as_str(), None))
        .collect();
    let ids: Vec<kubiq_proto::ids::SshProfileId> = profiles.iter().map(|p| p.id).collect();
    let selected = ids
        .iter()
        .position(|id| Some(*id) == form.ssh)
        .unwrap_or(usize::MAX);
    let view = cx.entity();
    let mut column = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .w(px(CONTROL_WIDTH))
        .child(choice_dropdown(
            &cx.entity(),
            menu,
            "store-form-ssh",
            &options,
            selected,
            move |ix, _, cx| {
                let Some(id) = ids.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_store_form(cx, |form| form.ssh = Some(id))
                });
            },
        ));
    if profiles.is_empty() {
        column = column.child(status_line(
            Status::Warning,
            "No SSH profiles. Add one in Settings, SSH.",
        ));
    } else if form
        .ssh
        .is_some_and(|id| !profiles.iter().any(|profile| profile.id == id))
    {
        column = column.child(status_line(
            Status::Warning,
            "The SSH profile this connection used is gone. Pick another.",
        ));
    }
    hint_row(
        "store-form-ssh-hint",
        "SSH profile",
        "The host, user and key of the SFTP server, from the SSH profiles in Settings.",
        column.into_any_element(),
    )
}

/// The Kubiq connection picker, filtered to the auth option's provider.
fn connection_row(
    form: &StoreConnForm,
    connections: &[Connection],
    provider: &str,
    menu: Option<MenuId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let held: Vec<&Connection> = connections
        .iter()
        .filter(|held| provider_is(held.provider, provider))
        .collect();
    let labels: Vec<String> = held.iter().map(|held| connection_offer(held)).collect();
    let options: Vec<(&str, Option<&str>)> = labels
        .iter()
        .zip(&held)
        .map(|(label, held)| (label.as_str(), Some(held.account.as_str())))
        .collect();
    let ids: Vec<kubiq_proto::ids::ConnectionId> = held.iter().map(|held| held.id).collect();
    let selected = ids
        .iter()
        .position(|id| Some(*id) == form.connection)
        .unwrap_or(usize::MAX);
    let view = cx.entity();
    let mut column = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .w(px(CONTROL_WIDTH))
        .child(choice_dropdown(
            &cx.entity(),
            menu,
            "store-form-connection",
            &options,
            selected,
            move |ix, _, cx| {
                let Some(id) = ids.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_store_form(cx, |form| form.connection = Some(id))
                });
            },
        ));
    if held.is_empty() {
        column = column.child(status_line(
            Status::Warning,
            "No Kubiq connection of this kind. Add one in Connectors.",
        ));
    } else if form
        .connection
        .is_some_and(|id| !held.iter().any(|held| held.id == id))
    {
        column = column.child(status_line(
            Status::Warning,
            "The Kubiq connection this connection used is gone. Pick another.",
        ));
    }
    let mut buttons = vec![
        ghost_button(
            "store-form-new-connection",
            None,
            "New connection\u{2026}",
            cx.listener(|this, _, _, cx| this.open_connectors_settings(cx)),
        )
        .into_any_element(),
    ];
    if provider_is(ProviderId::Entra, provider) {
        buttons.extend(new_sign_in_buttons(ProviderId::Entra, cx));
    }
    column = column.child(div().flex().flex_wrap().gap_1().children(buttons));
    hint_row(
        "store-form-connection-hint",
        "Kubiq connection",
        "The sign-in the host redeems for a token to the store. Kubiq asks for the right resource.",
        column.into_any_element(),
    )
}
