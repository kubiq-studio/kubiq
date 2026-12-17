//! The Databases section of the project settings dialog.
//!
//! A `record_list` of connections under a `section_bar` with the one primary, *Add connection*. A
//! row has the name, where it points (elided), a "read-only" chip, what the host holds for its
//! password, and Test and Edit. The answer to Test is a `status_line` under the row. A warning
//! banner says when this install cannot keep a password.
//!
//! *Add connection* and Edit drill into [`conn_form`], a page drawn in place of the list. Delete is
//! in that page's footer.
//!
//! The section hangs off a record, as the knowledge base's does: until the project exists it draws
//! `requires_record`.

use gpui::{AnyElement, Context, ElementId, IntoElement, ParentElement, Styled, Window, div};
use gpui_component::IconName;

use kubiq_proto::db::{DbConnection, DbKeystore, DbKind, PasswordState};
use kubiq_proto::ids::DbProbeId;

use crate::app::AppState;
use crate::state::db::DbState;
use crate::state::workbench::{ProjectLeave, ProjectSettingsMode};
use crate::theme;
use crate::ui::kit::{
    ListHeader, RowAction, Status, banner, list_row_with, loading, primary_button, record_list,
    requires_record, row_action, row_verb, section_bar, section_page, state_chip, status_line,
    type_tag,
};
use crate::ui::sink::project::Form;

#[path = "conn_form.rs"]
pub mod conn_form;

/// The section's body.
pub fn render(
    app: &AppState,
    form: Form,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let live_record = form == Form::Live
        && matches!(
            app.workbench
                .project_settings
                .as_ref()
                .map(|settings| &settings.mode),
            Some(ProjectSettingsMode::Edit { .. })
        );
    if !live_record {
        return section_page(
            "project-db",
            section_bar("project-db", "Databases", None, None, None, None),
            vec![requires_record(cx.listener(|this, _, window, cx| {
                this.leave_project_settings(
                    ProjectLeave::Nav(crate::state::sink::ProjectNav(
                        crate::ext::ids::PROJECT_GENERAL,
                    )),
                    window,
                    cx,
                )
            }))],
        );
    }
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    if db.form.is_some() {
        return conn_form::page(app, window, cx);
    }

    let bar = section_bar(
        "project-db",
        "Databases",
        db.loaded.then_some(db.connections.len()),
        None,
        None,
        Some(
            primary_button(
                "project-db-add",
                Some(IconName::Plus),
                "Add connection",
                cx.listener(|this, _, window, cx| this.open_db_conn_form(None, window, cx)),
            )
            .into_any_element(),
        ),
    );

    let mut body = Vec::new();
    if let Some(DbKeystore::Unavailable(why)) = &db.keystore {
        body.push(banner(
            "project-db-keystore",
            Status::Warning,
            &format!(
                "Passwords cannot be saved on this machine. {}",
                crate::ui::kit::plain_error(why)
            ),
            None,
        ));
    }
    match db.loaded {
        false => {
            body.push(loading("project-db-loading", Some("Loading\u{2026}")).into_any_element())
        }
        true => {
            let rows = db
                .connections
                .iter()
                .map(|conn| connection_row(db, conn, cx))
                .collect();
            body.push(record_list(
                "project-db-list",
                ListHeader::untitled(db.connections.len(), None),
                rows,
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Label))
                    .text_color(theme::text_faint())
                    .child("No connections. Add one.")
                    .into_any_element(),
            ));
        }
    }
    section_page("project-db", bar, body)
}

/// Where a connection points, in one line: the file for SQLite, `host:port/database` otherwise.
pub fn describe(conn: &DbConnection) -> String {
    let config = &conn.config;
    if config.kind == DbKind::Sqlite {
        let path = config
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        return format!("{} \u{b7} {path}", config.kind.display_name());
    }
    let mut target = config.effective_host().to_string();
    if let Some(instance) = &config.instance {
        target = format!("{target}\\{instance}");
    }
    if let Some(port) = config.effective_port() {
        target = format!("{target}:{port}");
    }
    if let Some(database) = config.database.as_deref().filter(|d| !d.is_empty()) {
        target = format!("{target}/{database}");
    }
    format!("{} \u{b7} {target}", config.kind.display_name())
}

/// What the host holds for the password, as a word and the colour it earns. A file database and
/// integrated auth have none to hold, and say nothing. Nor does a Databricks connection that signs
/// in through a Kubiq connection or the Azure CLI, a Cosmos DB connection that signs in with a
/// token, or a Cosmos DB emulator with no key saved (the emulator's public key applies).
fn password_word(conn: &DbConnection) -> Option<(&'static str, gpui::Rgba)> {
    use kubiq_db::conn::cosmos::{self, CosmosAuth};
    let no_secret = match conn.config.kind {
        DbKind::Databricks => {
            !kubiq_db::conn::databricks::DatabricksAuth::of(&conn.config).uses_password()
        }
        DbKind::Cosmos => match CosmosAuth::of(&conn.config) {
            CosmosAuth::Key => {
                cosmos::is_emulator(&conn.config) && conn.password == PasswordState::None
            }
            auth => !auth.uses_password(),
        },
        _ => false,
    };
    if conn.config.kind.is_file_based() || conn.config.integrated_auth || no_secret {
        return None;
    }
    Some(match conn.password {
        PasswordState::Saved => ("Saved", theme::text_faint()),
        PasswordState::None => ("No password saved", theme::text_faint()),
        PasswordState::Session => ("Session", theme::text_faint()),
        PasswordState::Missing => ("Needs password", theme::warning()),
    })
}

/// The answer to a Test: pending, or what came back. `None` when no Test was sent.
pub(crate) fn probe_line(db: &DbState, probe: Option<&DbProbeId>) -> Option<AnyElement> {
    let probe = probe?;
    Some(match db.probes.get(probe) {
        None => status_line(Status::Pending, "Testing\u{2026}"),
        Some(Ok(version)) => status_line(
            Status::Ok,
            &match version.is_empty() {
                true => "Connected".to_string(),
                false => format!("Connected \u{b7} {version}"),
            },
        ),
        Some(Err(failure)) => status_line(
            Status::Error,
            &crate::ui::kit::plain_error(&failure.message),
        ),
    })
}

fn connection_row(db: &DbState, conn: &DbConnection, cx: &mut Context<AppState>) -> AnyElement {
    let id = conn.id;

    let mut chips = Vec::new();
    if conn.config.read_only {
        chips.push(type_tag("Read-only"));
    }
    if let Some((word, colour)) = password_word(conn) {
        chips.push(state_chip(word, colour, 1.0).into_any_element());
    }

    let actions = vec![
        row_verb(
            crate::ui::eid("project-db-test", id),
            "Test",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.test_db_row(id, cx)),
        ),
        row_action(
            crate::ui::eid("project-db-edit", id),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| this.open_db_conn_form(Some(id), window, cx)),
        )
        .into_any_element(),
    ];

    list_row_with(
        ElementId::Name(format!("project-db-row-{id}").into()),
        &conn.config.name,
        &describe(conn),
        chips,
        actions,
        probe_line(db, db.tree.tests.get(&id)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::db::ConnectionConfig;
    use kubiq_proto::ids::DbConnId;

    fn saved(config: ConnectionConfig, password: PasswordState) -> DbConnection {
        DbConnection {
            id: DbConnId::generate(),
            config,
            password,
            agent: Default::default(),
            ssh: None,
            advanced: false,
        }
    }

    #[test]
    fn a_row_says_where_the_connection_points() {
        let mut config = ConnectionConfig::new(DbKind::Postgres);
        config.host = Some("db.internal".into());
        config.database = Some("orders".into());
        assert_eq!(
            describe(&saved(config, PasswordState::Saved)),
            "PostgreSQL \u{b7} db.internal:5432/orders"
        );
        let mut file = ConnectionConfig::new(DbKind::Sqlite);
        file.path = Some("data/cache.sqlite".into());
        assert_eq!(
            describe(&saved(file, PasswordState::None)),
            "SQLite \u{b7} data/cache.sqlite"
        );
    }

    #[test]
    fn a_file_database_has_no_password_word_and_a_lost_one_is_flagged() {
        let file = saved(ConnectionConfig::new(DbKind::Sqlite), PasswordState::None);
        assert!(password_word(&file).is_none());
        let lost = saved(ConnectionConfig::new(DbKind::MySql), PasswordState::Missing);
        assert_eq!(
            password_word(&lost).map(|(word, _)| word),
            Some("Needs password")
        );
        let kept = saved(ConnectionConfig::new(DbKind::MySql), PasswordState::Saved);
        assert_eq!(password_word(&kept).map(|(word, _)| word), Some("Saved"));
        let none = saved(ConnectionConfig::new(DbKind::MySql), PasswordState::None);
        assert_eq!(
            password_word(&none).map(|(word, _)| word),
            Some("No password saved")
        );
    }
}
