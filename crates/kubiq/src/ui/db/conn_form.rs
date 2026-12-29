//! The connection form: Add and Edit a database connection, as a drill-in page of the Databases
//! section (D4). It draws in place of the list, with Back, a pinned footer (Delete, Cancel, Save)
//! and the "Discard unsaved changes?" question a changed form raises on Back.
//!
//! Top to bottom: the name, the engine, a box that takes a pasted connection string and fills the
//! rest, the fields that engine has (a file and two ways to get one for SQLite; host, port,
//! database, user and the password for a server), SSL, the SSH tunnel (none, or one of the saved SSH
//! profiles — a server's only), read-only, the Agents settings (access, default, description), and
//! the answer to the last Test.
//!
//! Databricks draws its own fields in place of the server's: the workspace host, the warehouse
//! HTTP path, the default catalog and how it signs in (a personal access token, a Microsoft Entra
//! Kubiq connection, a service principal's client id and secret, or the Azure CLI). It has no
//! port, SSL or SSH tunnel row: it always speaks HTTPS to the workspace. Entra and the Azure CLI
//! are offered only for an Azure Databricks workspace host.
//!
//! MongoDB draws the server's fields, a DNS seed list switch and its URI options, read-only.
//! Azure Cosmos DB draws the account endpoint, the default database and how it signs in (an
//! account key, a connection string, a Microsoft Entra Kubiq connection, a service principal or the
//! Azure CLI). An Emulator switch targets the local emulator, and a Trust switch beside it accepts
//! a remote emulator's certificate. It has no port, SSL or SSH tunnel row either.
//!
//! **The password field is write-only.** It is empty on open, even when one is saved; what it says
//! beside the field comes from the list's `PasswordState`, and the form sends `Keep` unless
//! something is typed or *Forget password* is pressed. It is a field of this form and saves with the
//! footer's Save.

use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::IconName;
use gpui_component::input::InputState;

use kubiq_db::conn::cosmos::CosmosAuth;
use kubiq_db::conn::databricks::DatabricksAuth;
use kubiq_proto::connectors::{Connection, ProviderId};
use kubiq_proto::db::{DbAgentAccess, DbKeystore, DbKind, SslMode, engine_has_advanced};
use kubiq_proto::settings::SshProfile;

use crate::app::AppState;
use crate::state::db::form::{
    DbConnForm, DbFormInputs, databricks_auth_mismatch, databricks_auths,
};
use crate::state::workbench::MenuId;
use crate::theme::{self, Family, Role};
use crate::ui::choice_dropdown;
use crate::ui::connect::{connection_offer, new_sign_in_buttons};
use crate::ui::kit::{
    Status, Width, check_box, check_box_if, check_label, choice_group, delete_control,
    detail_footer, detail_page, elided, form_group, ghost_button, hint_row, inline_confirm,
    label_hint, status_line, text_field, text_field_with, toggle_pill,
};

/// How wide every control in the right-hand column is drawn. One width, so the column reads as a
/// column rather than a ragged edge.
const CONTROL_WIDTH: f32 = theme::SETTINGS_CONTROL_WIDTH;

/// The page.
pub fn page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    let Some(form) = db.form.as_ref() else {
        return div().into_any_element();
    };
    let Some(inputs) = form.inputs.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let id = "db-form";

    let mut body = vec![connection_group(
        form,
        inputs,
        db.keystore.as_ref(),
        &app.workbench.settings.host.ssh_profiles,
        &app.workbench.settings.host.connections,
        app.workbench.open_menu,
        window,
        cx,
    )];
    let mut access = vec![hint_row(
        "db-form-readonly-hint",
        "Access",
        "A read-only connection refuses every statement that writes, whatever a tab says.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(toggle_pill(
                "db-form-readonly",
                "Read-only",
                theme::db_read_only(),
                form.config.read_only,
                cx.listener(|this, _, _, cx| {
                    this.edit_db_form(cx, |form| form.set_read_only(!form.config.read_only))
                }),
            ))
            .into_any_element(),
    )];
    if engine_has_advanced(form.kind()) {
        access.push(hint_row(
            "db-form-advanced-hint",
            "Advanced mode",
            "Administration features: object properties, activity, maintenance (what the engine \
             has).",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(check_box_if(
                    "db-form-advanced",
                    form.collect_advanced(),
                    form.can_advance(),
                    "A read-only connection has no advanced mode.",
                    cx.listener(|this, _, _, cx| {
                        this.edit_db_form(cx, |form| form.advanced = !form.advanced)
                    }),
                ))
                .into_any_element(),
        ));
    }
    body.push(form_group("Access", access));
    body.push(agents_group(form, inputs, window, cx));

    // Test's answer, looked up by the probe the form sent, and what Parse or Save refused.
    let mut answers = Vec::new();
    if let Some(line) = super::probe_line(db, form.probe.as_ref()) {
        answers.push(line);
    }
    if let Some(error) = form.error.as_deref() {
        answers.push(status_line(
            Status::Error,
            &crate::ui::kit::plain_error(error),
        ));
    }
    let mut test = vec![
        div()
            .flex()
            .child(ghost_button(
                "db-form-test",
                None,
                "Test",
                cx.listener(|this, _, _, cx| this.test_db_form(cx)),
            ))
            .into_any_element(),
    ];
    test.extend(answers);
    body.push(form_group("Test", test));

    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "db-form-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_db_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let delete = form.id.map(|conn| {
        delete_control(
            id,
            "this connection",
            app.workbench.settings.detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.delete_db_form_connection(conn, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        id,
        true,
        "",
        delete,
        cx.listener(|this, _, _, cx| this.close_db_form(cx)),
        cx.listener(|this, _, _, cx| this.save_db_form(cx)),
    );
    let crumb = match form.id {
        Some(_) => form.config.name.clone(),
        None => "Add connection".to_string(),
    };
    let crumb = if crumb.trim().is_empty() {
        "Edit connection".to_string()
    } else {
        crumb
    };
    detail_page(
        id,
        &["Databases", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.db_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_db_form(cx);
                }
            })
        },
        banner,
        body,
        footer,
    )
}

/// The name, the engine, the connection string and everything that says where it points.
#[allow(clippy::too_many_arguments)] // The arguments are independent inputs of one draw.
fn connection_group(
    form: &DbConnForm,
    inputs: &DbFormInputs,
    keystore: Option<&DbKeystore>,
    profiles: &[SshProfile],
    connections: &[Connection],
    menu: Option<MenuId>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let kind = form.kind();
    let file = kind.is_file_based();
    let mut rows = Vec::new();

    // 1 ─ what the explorer's top-level row will say.
    rows.push(field_row(
        "db-form-name",
        "Name",
        "What the explorer calls this connection. Filled from the connection string when empty.",
        &inputs.name,
        window,
        cx,
    ));

    // 2 ─ the engine, drawn as a question of its own: everything below is downstream of it.
    let view = cx.entity();
    let names: Vec<(&str, Option<&str>)> = DbKind::ALL
        .into_iter()
        .map(|candidate| (candidate.display_name(), None))
        .collect();
    let selected = DbKind::ALL
        .into_iter()
        .position(|candidate| candidate == kind)
        .unwrap_or(0);
    rows.push(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_hint(
                "db-form-kind-hint",
                "Engine",
                "PostgreSQL, MySQL and MariaDB, SQLite, SQL Server, a Databricks SQL warehouse, MongoDB \
                 or Azure Cosmos DB for NoSQL.",
            ))
            .child(choice_dropdown(
                &cx.entity(),
                menu,
                "db-form-kind",
                &names,
                selected,
                move |ix, window, cx| {
                    let Some(kind) = DbKind::ALL.get(ix).copied() else {
                        return;
                    };
                    view.update(cx, |this, cx| this.pick_db_form_kind(kind, window, cx));
                },
            ))
            .into_any_element(),
    );

    // 3 ─ a pasted connection string, parsed in the interface: it is pure, and the person sees the
    // fields fill before anything is saved.
    rows.push(hint_row(
        "db-form-string-hint",
        "Connection string",
        "A URL (MongoDB included), an ADO.NET, ODBC or JDBC string, a Cosmos DB connection \
         string, a libpq key=value line, or a SQLite path. Parse fills the fields below from it.",
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .w(px(CONTROL_WIDTH))
            .child(text_field(
                "db-form-string",
                &inputs.conn_string,
                Width::Fixed(px(CONTROL_WIDTH - 64.)),
                window,
                cx,
            ))
            .child(ghost_button(
                "db-form-parse",
                None,
                "Parse",
                cx.listener(|this, _, window, cx| this.parse_db_form_string(window, cx)),
            ))
            .into_any_element(),
    ));

    if file {
        // 4a ─ a file: chosen with the platform's chooser, or made.
        let path = form
            .config
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        rows.push(hint_row(
            "db-form-path-hint",
            "Database file",
            "An existing SQLite file, or a new one created empty.",
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .w(px(CONTROL_WIDTH))
                .child(
                    div()
                        .flex()
                        .h(px(26.))
                        .px_2()
                        .items_center()
                        .bg(theme::surface())
                        .border_l(px(theme::accent_edge()))
                        .border_color(theme::border())
                        .child(match path {
                            Some(path) => elided(
                                "db-form-path",
                                path,
                                theme::text(),
                                theme::font(Family::Chrome, Role::Label),
                            )
                            .into_any_element(),
                            None => div()
                                .text_size(theme::font(Family::Chrome, Role::Label))
                                .text_color(theme::text_faint())
                                .child("No file chosen")
                                .into_any_element(),
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .children((!crate::IN_PAGE).then(|| {
                            ghost_button(
                                "db-form-browse",
                                Some(IconName::FolderOpen),
                                "Browse\u{2026}",
                                cx.listener(|this, _, _, cx| this.browse_db_form_path(cx)),
                            )
                        }))
                        .children((!crate::IN_PAGE).then(|| {
                            ghost_button(
                                "db-form-new-file",
                                Some(IconName::Plus),
                                "New database\u{2026}",
                                cx.listener(|this, _, _, cx| this.new_db_form_file(cx)),
                            )
                        })),
                )
                .into_any_element(),
        ));
    } else if kind == DbKind::Databricks {
        // 4b ─ a Databricks SQL warehouse.
        rows.extend(databricks_rows(
            form,
            inputs,
            keystore,
            connections,
            menu,
            window,
            cx,
        ));
    } else if kind == DbKind::Cosmos {
        // 4c ─ an Azure Cosmos DB account.
        rows.extend(cosmos_rows(
            form,
            inputs,
            keystore,
            connections,
            menu,
            window,
            cx,
        ));
    } else {
        // 4d ─ a server.
        rows.push(field_row(
            "db-form-host",
            "Host",
            match kind {
                DbKind::MongoDb => {
                    "A host name, or a seed list as h1:27017,h2:27018. With a DNS seed list, the \
                     cluster's SRV name."
                }
                _ => "A host name or address. Empty means localhost.",
            },
            &inputs.host,
            window,
            cx,
        ));
        rows.push(field_row(
            "db-form-port",
            "Port",
            "Empty means the engine's own port.",
            &inputs.port,
            window,
            cx,
        ));
        rows.push(field_row(
            "db-form-database",
            "Database",
            "The database to open first.",
            &inputs.database,
            window,
            cx,
        ));
        if kind == DbKind::MongoDb {
            rows.extend(mongo_rows(form, cx));
        }
        if kind == DbKind::MsSql {
            rows.push(hint_row(
                "db-form-integrated-hint",
                "Authentication",
                "Windows integrated authentication sends no user or password.",
                div()
                    .flex_none()
                    .w(px(CONTROL_WIDTH))
                    .child(toggle_pill(
                        "db-form-integrated",
                        "Integrated",
                        theme::accent(),
                        form.config.integrated_auth,
                        cx.listener(|this, _, _, cx| {
                            this.edit_db_form(cx, |form| {
                                form.config.integrated_auth = !form.config.integrated_auth
                            })
                        }),
                    ))
                    .into_any_element(),
            ));
        }
        if !form.config.integrated_auth {
            rows.push(field_row(
                "db-form-user",
                "User",
                "",
                &inputs.user,
                window,
                cx,
            ));
            rows.push(password_row(
                form,
                inputs.password.clone(),
                keystore,
                ("Password", PASSWORD_HINT),
                window,
                cx,
            ));
        }
        // SSL, as the four steps all the network engines can say.
        let modes = [
            ("Off", SslMode::Disable),
            ("Prefer", SslMode::Prefer),
            ("Require", SslMode::Require),
            ("Verify", SslMode::VerifyFull),
        ];
        let options: Vec<(&str, Option<&str>)> =
            modes.iter().map(|(label, _)| (*label, None)).collect();
        let selected = modes
            .iter()
            .position(|(_, mode)| *mode == form.config.ssl)
            .unwrap_or(0);
        let view = cx.entity();
        rows.push(hint_row(
            "db-form-ssl-hint",
            "Encryption",
            "Off is plain TCP. Prefer uses TLS when the server offers it. Require insists but does \
             not check the certificate. Verify checks it.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(choice_group(
                    "db-form-ssl",
                    &options,
                    selected,
                    true,
                    move |ix, _, cx| {
                        let Some((_, mode)) = modes.get(ix).copied() else {
                            return;
                        };
                        view.update(cx, |this, cx| {
                            this.edit_db_form(cx, |form| form.config.ssl = mode)
                        });
                    },
                ))
                .into_any_element(),
        ));
        if form.can_tunnel() {
            rows.push(tunnel_row(form, profiles, menu, cx));
        }
    }

    form_group("Connection", rows)
}

/// The fields of a Databricks connection: where the warehouse is, and how it signs in.
fn databricks_rows(
    form: &DbConnForm,
    inputs: &DbFormInputs,
    keystore: Option<&DbKeystore>,
    connections: &[Connection],
    menu: Option<MenuId>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut rows = vec![
        field_row(
            "db-form-host",
            "Workspace host",
            "The workspace host, as adb-….azuredatabricks.net or ….cloud.databricks.com.",
            &inputs.host,
            window,
            cx,
        ),
        field_row(
            "db-form-http-path",
            "HTTP path",
            "The HTTP path of the SQL warehouse, from its Connection details tab.",
            &inputs.http_path,
            window,
            cx,
        ),
        field_row(
            "db-form-database",
            "Default catalog",
            "The catalog to open first. Empty lets the warehouse choose.",
            &inputs.database,
            window,
            cx,
        ),
    ];
    let auth = form.databricks_auth();
    // Entra and the Azure CLI only reach an Azure workspace. A saved choice stays, with a warning.
    let host = inputs.host.read(cx).value().to_string();
    let choices = databricks_auths(&host, auth);
    let options: Vec<(&str, Option<&str>)> = choices
        .iter()
        .map(|candidate| (candidate.label(), None))
        .collect();
    let selected = choices
        .iter()
        .position(|candidate| *candidate == auth)
        .unwrap_or(0);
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
            "db-form-dbx-auth",
            &options,
            selected,
            move |ix, _, cx| {
                let Some(auth) = choices.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_db_form(cx, |form| form.set_databricks_auth(auth))
                });
            },
        ));
    if databricks_auth_mismatch(&host, auth) {
        column = column.child(status_line(
            Status::Warning,
            "Microsoft Entra and the Azure CLI sign in to Azure Databricks only. Pick another way \
             for this workspace.",
        ));
    }
    rows.push(hint_row(
        "db-form-dbx-auth-hint",
        "Sign in with",
        "A personal access token or a service principal's OAuth client id and secret. On Azure \
         Databricks, also a Microsoft Entra connection from Connectors or the Azure CLI's account.",
        column.into_any_element(),
    ));
    match auth {
        DatabricksAuth::Pat => rows.push(password_row(
            form,
            inputs.password.clone(),
            keystore,
            (
                "Token",
                "Write-only: a saved token is used by the host and never shown. Leave it empty to \
                 keep it.",
            ),
            window,
            cx,
        )),
        DatabricksAuth::M2m => {
            rows.push(field_row(
                "db-form-user",
                "Client id",
                "The application (client) id of the service principal.",
                &inputs.user,
                window,
                cx,
            ));
            rows.push(password_row(
                form,
                inputs.password.clone(),
                keystore,
                (
                    "Client secret",
                    "Write-only: a saved secret is used by the host and never shown. Leave it \
                     empty to keep it.",
                ),
                window,
                cx,
            ));
        }
        DatabricksAuth::Entra => rows.push(entra_row(
            form,
            connections,
            "The Microsoft Entra connection whose sign-in reaches the workspace.",
            menu,
            cx,
        )),
        DatabricksAuth::AzureCli => {}
    }
    rows
}

/// The fields of an Azure Cosmos DB account: the endpoint, the default database, and how it signs
/// in.
fn cosmos_rows(
    form: &DbConnForm,
    inputs: &DbFormInputs,
    keystore: Option<&DbKeystore>,
    connections: &[Connection],
    menu: Option<MenuId>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let auth = form.cosmos_auth();
    let mut rows = vec![
        field_row(
            "db-form-host",
            "Account endpoint",
            match auth {
                CosmosAuth::ConnectionString => {
                    "Optional: the connection string names the account endpoint."
                }
                _ => "The account endpoint, as acct.documents.azure.com or its https:// URL.",
            },
            &inputs.host,
            window,
            cx,
        ),
        field_row(
            "db-form-database",
            "Default database",
            "The database to open first. Empty lists every database of the account.",
            &inputs.database,
            window,
            cx,
        ),
    ];
    let emulator = form.cosmos_emulator();
    rows.push(hint_row(
        "db-form-cosmos-emulator-hint",
        "Emulator",
        "The local Cosmos DB emulator: localhost:8081 when the endpoint is empty, and its public \
         key when the account key is empty. Its self-signed certificate is accepted on a \
         loopback host.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(toggle_pill(
                "db-form-cosmos-emulator",
                "Emulator",
                theme::accent(),
                emulator,
                cx.listener(|this, _, window, cx| this.toggle_db_form_cosmos_emulator(window, cx)),
            ))
            .into_any_element(),
    ));
    if emulator {
        let trust = form.cosmos_trust_cert();
        rows.push(hint_row(
            "db-form-cosmos-trust-hint",
            "Trust the server certificate",
            "Accept the emulator's self-signed certificate on a host that is not this computer. \
             Do this only on a network you trust.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(toggle_pill(
                    "db-form-cosmos-trust",
                    "Trust",
                    theme::warning(),
                    trust,
                    cx.listener(move |this, _, _, cx| {
                        this.edit_db_form(cx, |form| form.set_cosmos_trust_cert(!trust))
                    }),
                ))
                .into_any_element(),
        ));
    }
    let options: Vec<(&str, Option<&str>)> = CosmosAuth::ALL
        .iter()
        .map(|candidate| (candidate.label(), None))
        .collect();
    let selected = CosmosAuth::ALL
        .iter()
        .position(|candidate| *candidate == auth)
        .unwrap_or(0);
    let view = cx.entity();
    rows.push(hint_row(
        "db-form-cosmos-auth-hint",
        "Sign in with",
        "An account key, a connection string, a Microsoft Entra connection from Connectors, a \
         service principal, or the account the Azure CLI is signed in to.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(choice_dropdown(
                &cx.entity(),
                menu,
                "db-form-cosmos-auth",
                &options,
                selected,
                move |ix, _, cx| {
                    let Some(auth) = CosmosAuth::ALL.get(ix).copied() else {
                        return;
                    };
                    view.update(cx, |this, cx| {
                        this.edit_db_form(cx, |form| form.set_cosmos_auth(auth))
                    });
                },
            ))
            .into_any_element(),
    ));
    let secret = |label: &'static str| {
        (
            label,
            "Write-only: a saved secret is used by the host and never shown. Leave it empty to \
             keep it.",
        )
    };
    match auth {
        CosmosAuth::Key => rows.push(password_row(
            form,
            inputs.password.clone(),
            keystore,
            secret("Account key"),
            window,
            cx,
        )),
        CosmosAuth::ConnectionString => rows.push(password_row(
            form,
            inputs.password.clone(),
            keystore,
            secret("Connection string"),
            window,
            cx,
        )),
        CosmosAuth::Entra => rows.push(entra_row(
            form,
            connections,
            "The Microsoft Entra connection whose sign-in reaches the account.",
            menu,
            cx,
        )),
        CosmosAuth::ServicePrincipal => {
            rows.push(field_row(
                "db-form-tenant",
                "Tenant id",
                "The directory (tenant) id of the service principal.",
                &inputs.tenant_id,
                window,
                cx,
            ));
            rows.push(field_row(
                "db-form-client",
                "Client id",
                "The application (client) id of the service principal.",
                &inputs.client_id,
                window,
                cx,
            ));
            rows.push(password_row(
                form,
                inputs.password.clone(),
                keystore,
                secret("Client secret"),
                window,
                cx,
            ));
        }
        CosmosAuth::AzureCli => {}
    }
    rows
}

/// What a MongoDB connection has beyond a server's fields: the DNS seed list switch and the URI
/// options, read-only (a pasted connection string sets them).
fn mongo_rows(form: &DbConnForm, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let srv = form.mongo_srv();
    let mut rows = vec![hint_row(
        "db-form-srv-hint",
        "DNS seed list",
        "Find the members through the SRV record of the host (mongodb+srv://). It takes no port.",
        div()
            .flex_none()
            .w(px(CONTROL_WIDTH))
            .child(toggle_pill(
                "db-form-srv",
                "SRV",
                theme::accent(),
                srv,
                cx.listener(move |this, _, _, cx| {
                    this.edit_db_form(cx, |form| form.set_mongo_srv(!srv))
                }),
            ))
            .into_any_element(),
    )];
    let options = form.mongo_options();
    if !options.is_empty() {
        let text = options.join("&");
        rows.push(hint_row(
            "db-form-options-hint",
            "Options",
            "The URI options of the pasted connection string. Paste another string to change them.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(elided(
                    "db-form-options",
                    text,
                    theme::text_muted(),
                    theme::font(Family::Chrome, Role::Label),
                ))
                .into_any_element(),
        ));
    }
    rows
}

/// The Microsoft Entra connection a Databricks or Cosmos DB connection signs in through: one of the
/// Kubiq connections of that provider. One the form names that is gone is said, so the person sees
/// why the connection cannot sign in. `hint` says what the sign-in reaches.
fn entra_row(
    form: &DbConnForm,
    connections: &[Connection],
    hint: &str,
    menu: Option<MenuId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entra: Vec<&Connection> = connections
        .iter()
        .filter(|held| held.provider == ProviderId::Entra)
        .collect();
    let labels: Vec<String> = entra.iter().map(|held| connection_offer(held)).collect();
    let options: Vec<(&str, Option<&str>)> = labels
        .iter()
        .zip(&entra)
        .map(|(label, held)| (label.as_str(), Some(held.account.as_str())))
        .collect();
    let ids: Vec<kubiq_proto::ids::ConnectionId> = entra.iter().map(|held| held.id).collect();
    let chosen = form.entra_connection();
    let selected = ids
        .iter()
        .position(|id| Some(*id) == chosen)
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
            "db-form-dbx-connection",
            &options,
            selected,
            move |ix, _, cx| {
                let Some(id) = ids.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_db_form(cx, |form| form.set_entra_connection(id))
                });
            },
        ));
    if entra.is_empty() {
        column = column.child(status_line(
            Status::Warning,
            "No Microsoft Entra connection. Add one in Connectors, Connections.",
        ));
    } else if chosen.is_some_and(|id| !entra.iter().any(|held| held.id == id)) {
        column = column.child(status_line(
            Status::Warning,
            "The Kubiq connection this connection used is gone. Pick another.",
        ));
    }
    let buttons = new_sign_in_buttons(ProviderId::Entra, cx);
    if !buttons.is_empty() {
        column = column.child(div().flex().flex_wrap().gap_1().children(buttons));
    }
    hint_row(
        "db-form-dbx-connection-hint",
        "Kubiq connection",
        hint,
        column.into_any_element(),
    )
}

/// The SSH tunnel: none, or one of the saved SSH profiles. A profile the form names that is no
/// longer saved is still drawn, so the person sees what the connection points at.
fn tunnel_row(
    form: &DbConnForm,
    profiles: &[SshProfile],
    menu: Option<MenuId>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut options: Vec<(&str, Option<&str>)> = vec![("None", None)];
    options.extend(profiles.iter().map(|profile| (profile.name.as_str(), None)));
    let ids: Vec<Option<kubiq_proto::ids::SshProfileId>> = std::iter::once(None)
        .chain(profiles.iter().map(|profile| Some(profile.id)))
        .collect();
    let selected = ids.iter().position(|id| *id == form.ssh).unwrap_or(0);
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
            "db-form-ssh",
            &options,
            selected,
            move |ix, _, cx| {
                let Some(ssh) = ids.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| this.edit_db_form(cx, |form| form.ssh = ssh));
            },
        ));
    let missing = form
        .ssh
        .is_some_and(|id| !profiles.iter().any(|profile| profile.id == id));
    if missing {
        column = column.child(status_line(
            Status::Warning,
            "The SSH profile this connection used is gone. Pick another or None.",
        ));
    }
    if form.ssh.is_some() && form.config.ssl == SslMode::VerifyFull {
        column = column.child(status_line(
            Status::Warning,
            "Certificate host verification does not work through an SSH tunnel. Use Require.",
        ));
    }
    hint_row(
        "db-form-ssh-hint",
        "SSH tunnel",
        "Reach the server through one of the SSH hosts in Settings: the host opens an ssh port \
         forward and the host and port above are as that machine sees them.",
        column.into_any_element(),
    )
}

/// The Agents group: access, whether it is the default, and a description.
fn agents_group(
    form: &DbConnForm,
    inputs: &DbFormInputs,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let levels = [
        ("None", DbAgentAccess::None),
        ("Read-only", DbAgentAccess::Ro),
        ("Read-write", DbAgentAccess::Rw),
    ];
    // Read-write is not offered on a read-only connection: the pick is refused and the tip says why.
    let rw_tip = (!form.can_write()).then_some("Not available on a read-only connection.");
    let options: Vec<(&str, Option<&str>)> = levels
        .iter()
        .map(|(label, access)| (*label, rw_tip.filter(|_| *access == DbAgentAccess::Rw)))
        .collect();
    let selected = levels
        .iter()
        .position(|(_, access)| *access == form.agent.access)
        .unwrap_or(0);
    let view = cx.entity();
    let mut access_col = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .w(px(CONTROL_WIDTH))
        .child(choice_group(
            "db-form-agent-access",
            &options,
            selected,
            true,
            move |ix, _, cx| {
                let Some((_, access)) = levels.get(ix).copied() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    this.edit_db_form(cx, |form| form.set_agent_access(access))
                });
            },
        ));
    if form.read_only_is_best_effort() {
        access_col = access_col.child(status_line(
            Status::Warning,
            "Read-only is best-effort on SQL Server. Use a login that has read-only rights.",
        ));
    }

    let default_row = check_label(
        "db-form-agent-default",
        "Default for agents",
        form.agent.default,
        form.can_default(),
        cx.listener(|this, _, _, cx| {
            this.edit_db_form(cx, |form| {
                if form.can_default() {
                    form.agent.default = !form.agent.default
                }
            })
        }),
    );

    form_group(
        "Agents",
        vec![
            hint_row(
                "db-form-agent-access-hint",
                "Access",
                "What an agent may do with this connection through the SQL servers. Read-write \
                 needs a connection that is not read-only.",
                access_col.into_any_element(),
            ),
            hint_row(
                "db-form-agent-default-hint",
                "Default",
                "The connection an agent gets when it names none. One per project. Setting it \
                 here clears it elsewhere. Needs some access.",
                div()
                    .flex_none()
                    .w(px(CONTROL_WIDTH))
                    .child(default_row)
                    .into_any_element(),
            ),
            field_row(
                "db-form-agent-description",
                "Description",
                "What the connection is for, as the agent reads it.",
                &inputs.description,
                window,
                cx,
            ),
        ],
    )
}

/// What the password row says about a server's password.
const PASSWORD_HINT: &str = "Write-only: a saved password is used by the host and never shown. \
                             Leave it empty to keep it.";

/// The write-only password: a field that is empty unless typed in, what the host holds, and the
/// two choices about keeping it. `label` is the row's label and hint: a token or a client secret
/// is kept the same way.
fn password_row(
    form: &DbConnForm,
    input: Entity<InputState>,
    keystore: Option<&DbKeystore>,
    label: (&str, &str),
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let sealable = !matches!(keystore, Some(DbKeystore::Unavailable(_)));
    let saved = form.saved != kubiq_proto::db::PasswordState::None;
    let mut column = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .w(px(CONTROL_WIDTH))
        .child(text_field_with(
            "db-conn-password",
            &input,
            Width::Fill,
            window,
            cx,
            |input| input.mask_toggle(),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(match form.saved {
                            kubiq_proto::db::PasswordState::Missing => theme::warning(),
                            _ => theme::text_faint(),
                        })
                        .child(form.saved_word()),
                )
                .children((saved && !form.forget_password).then(|| {
                    ghost_button(
                        "db-form-forget",
                        None,
                        "Forget password",
                        cx.listener(|this, _, _, cx| {
                            this.edit_db_form(cx, |form| form.forget_password = true)
                        }),
                    )
                })),
        );
    column = match sealable {
        true => column.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(check_box(
                    "db-form-remember",
                    form.remember,
                    cx.listener(|this, _, _, cx| {
                        this.edit_db_form(cx, |form| form.remember = !form.remember)
                    }),
                ))
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(theme::text())
                        .child("Remember on this machine"),
                ),
        ),
        false => column.child(status_line(
            Status::Warning,
            "Not kept: this install has no keychain, so it lasts until Kubiq closes.",
        )),
    };
    hint_row(
        "db-form-password-hint",
        label.0,
        label.1,
        column.into_any_element(),
    )
}

/// A labelled text field in the right-hand column.
fn field_row(
    id: &'static str,
    label: &str,
    hint: &str,
    input: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    hint_row(
        id,
        label,
        // A field with nothing to explain still gets a `?` of its own; `hint_row` wants a sentence.
        match hint.is_empty() {
            true => label,
            false => hint,
        },
        text_field(
            format!("{id}-field"),
            input,
            Width::Fixed(px(CONTROL_WIDTH)),
            window,
            cx,
        )
        .into_any_element(),
    )
}
