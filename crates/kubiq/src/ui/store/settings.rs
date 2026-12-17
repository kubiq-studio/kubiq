//! The Storage section of the project settings dialog.
//!
//! A `record_list` of storage connections under a `section_bar` with the one primary, *Add
//! connection*. A row has the name, the driver's label, a Read-only tag, what the host holds for
//! its secret, a problem line, and Test and Edit. The answer to Test is a `status_line` under the
//! row.
//!
//! *Add connection* and Edit drill into [`conn_form`], a page drawn in place of the list. Delete is
//! in that page's footer. Until the project exists the section draws `requires_record`.

use gpui::{AnyElement, Context, ElementId, IntoElement, ParentElement, Styled, Window, div};
use gpui_component::IconName;

use kubiq_proto::store::{SecretState, StoreConnInfo};

use crate::app::AppState;
use crate::state::store::StoreState;
use crate::state::workbench::{ProjectLeave, ProjectSettingsMode};
use crate::theme;
use crate::ui::kit::{
    ListHeader, RowAction, Status, list_row_with, loading, primary_button, record_list,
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
            "project-storage",
            section_bar("project-storage", "Storage", None, None, None, None),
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
    let Some(store) = app.store(cx) else {
        return div().into_any_element();
    };
    if store.form.is_some() {
        return conn_form::page(app, window, cx);
    }

    let can_add = !store.drivers.is_empty();
    let bar = section_bar(
        "project-storage",
        "Storage",
        store.loaded.then_some(store.conns.len()),
        None,
        None,
        can_add.then(|| {
            primary_button(
                "project-storage-add",
                Some(IconName::Plus),
                "Add connection",
                cx.listener(|this, _, window, cx| this.open_store_form(None, window, cx)),
            )
            .into_any_element()
        }),
    );

    let mut body = Vec::new();
    if store.drivers_loaded && store.drivers.is_empty() {
        body.push(status_line(
            Status::Warning,
            "This host has no storage drivers. Storage connections cannot be added.",
        ));
    }
    match store.loaded {
        false => body
            .push(loading("project-storage-loading", Some("Loading\u{2026}")).into_any_element()),
        true => {
            let rows = store
                .conns
                .iter()
                .map(|info| connection_row(store, info, cx))
                .collect();
            body.push(record_list(
                "project-storage-list",
                ListHeader::untitled(store.conns.len(), None),
                rows,
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Label))
                    .text_color(theme::text_faint())
                    .child("No connections. Add one.")
                    .into_any_element(),
            ));
        }
    }
    section_page("project-storage", bar, body)
}

/// The answer to a Test: pending, or what came back. `None` when no Test was sent.
pub(crate) fn probe_line(store: &StoreState, probe: Option<&u64>) -> Option<AnyElement> {
    let probe = probe?;
    Some(match store.probes.get(probe) {
        None | Some(None) => status_line(Status::Pending, "Testing\u{2026}"),
        Some(Some(Ok(()))) => status_line(Status::Ok, "Connected"),
        Some(Some(Err(failure))) => status_line(
            Status::Error,
            &crate::ui::kit::plain_error(&failure.message),
        ),
    })
}

/// What the host holds for the secret, as a word and its colour. `None` when nothing is needed.
fn secret_word(secret: SecretState) -> Option<(&'static str, gpui::Rgba)> {
    match secret {
        SecretState::None => None,
        SecretState::Saved => Some(("Secret saved", theme::text_faint())),
        SecretState::Missing => Some(("Needs secret", theme::warning())),
    }
}

fn connection_row(
    store: &StoreState,
    info: &StoreConnInfo,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = info.conn.id;
    let driver = store
        .driver(&info.conn.driver)
        .map(|driver| driver.label.clone())
        .unwrap_or_else(|| info.conn.driver.clone());
    let mut chips = Vec::new();
    if info.conn.read_only {
        chips.push(type_tag("Read-only"));
    }
    if let Some((word, colour)) = secret_word(info.secret) {
        chips.push(state_chip(word, colour, 1.0).into_any_element());
    }
    let actions = vec![
        row_verb(
            crate::ui::eid("project-storage-test", id),
            "Test",
            true,
            "",
            cx.listener(move |this, _, _, cx| this.test_store_row(id, cx)),
        ),
        row_action(
            crate::ui::eid("project-storage-edit", id),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| this.open_store_form(Some(id), window, cx)),
        )
        .into_any_element(),
    ];
    let sub = probe_line(store, store.row_tests.get(&id)).or_else(|| {
        info.problem
            .as_deref()
            .map(|problem| status_line(Status::Warning, problem))
    });
    list_row_with(
        ElementId::Name(format!("project-storage-row-{id}").into()),
        &info.conn.name,
        &driver,
        chips,
        actions,
        sub,
    )
}
