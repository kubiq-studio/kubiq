//! The APIs section of the project settings dialog: the sources, the collections found in the
//! project, and the page of one source, which draws in place of the list.

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::IconName;
use kubiq_proto::api::{ApiSource, CollectionPlace};

use super::explorer::found_rows;
use super::quiet;
use crate::app::AppState;
use crate::state::api::ApiState;
use crate::state::workbench::{ProjectLeave, ProjectSettingsMode};
use crate::theme;
use crate::ui::kit::{
    ListHeader, RowAction, Status, Width, choice_group, delete_control, detail_footer, detail_page,
    form_group, ghost_button, hint_row, inline_confirm, list_row_with, loading, primary_button,
    record_list, requires_record, row_action, section_bar, section_page, status_line, text_field,
};
use crate::ui::sink::project::Form;

const CONTROL_WIDTH: f32 = theme::SETTINGS_CONTROL_WIDTH;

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
            "project-apis",
            section_bar("project-apis", "APIs", None, None, None, None),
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
    let Some(api) = app.api(cx) else {
        return div().into_any_element();
    };
    if api.form.is_some() {
        return source_page(app, api, window, cx);
    }
    let bar = section_bar(
        "project-apis",
        "APIs",
        api.loaded.then_some(api.sources.len()),
        None,
        None,
        api.loaded.then(|| {
            primary_button(
                "project-apis-add",
                Some(IconName::Plus),
                "Add source",
                cx.listener(|this, _, window, cx| this.open_api_form(None, window, cx)),
            )
            .into_any_element()
        }),
    );
    let mut body = Vec::new();
    if let Some(reason) = &api.refusal {
        body.push(status_line(Status::Error, reason));
        return section_page("project-apis", bar, body);
    }
    if !api.loaded {
        body.push(loading("project-apis-loading", Some("Loading\u{2026}")).into_any_element());
        return section_page("project-apis", bar, body);
    }
    let rows = api
        .sources
        .iter()
        .map(|source| source_row(api, source, cx))
        .collect();
    body.push(record_list(
        "project-apis-list",
        ListHeader::untitled(api.sources.len(), None),
        rows,
        quiet("No sources. Add one.").into_any_element(),
    ));
    let found = found_rows(app, api, cx);
    if !found.is_empty() {
        body.push(form_group("Found in this project", found));
    }
    section_page("project-apis", bar, body)
}

fn source_row(api: &ApiState, source: &ApiSource, cx: &mut Context<AppState>) -> AnyElement {
    let id = source.id;
    let place = match &source.collection {
        CollectionPlace::Folder { path } => path.as_str(),
        CollectionPlace::Internal => "In Kubiq's data folder",
    };
    let sub = api
        .trees
        .get(&id)
        .and_then(|tree| tree.problem.as_deref())
        .map(|problem| status_line(Status::Warning, problem));
    list_row_with(
        crate::ui::eid("project-apis-row", id),
        &source.name,
        place,
        Vec::new(),
        vec![
            row_action(
                crate::ui::eid("project-apis-edit", id),
                RowAction::Edit,
                cx.listener(move |this, _, window, cx| this.open_api_form(Some(id), window, cx)),
            )
            .into_any_element(),
        ],
        sub,
    )
}

/// The page of one source.
fn source_page(
    app: &AppState,
    api: &ApiState,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(form) = &api.form else {
        return div().into_any_element();
    };
    let id = "api-form";
    let view = cx.entity();
    let pick = view.clone();
    let mut rows = vec![
        hint_row(
            "api-form-name-hint",
            "Name",
            "What the explorer calls this source.",
            text_field(
                "api-form-name",
                &form.name,
                Width::Fixed(px(CONTROL_WIDTH)),
                window,
                cx,
            )
            .into_any_element(),
        ),
        hint_row(
            "api-form-place-hint",
            "Files",
            "A folder is shared with the project's other users through git. Kubiq's data folder \
             is on this machine alone.",
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(choice_group(
                    "api-form-place",
                    &[("A folder", None), ("Kubiq's data folder", None)],
                    usize::from(form.internal),
                    true,
                    move |index, _, cx| {
                        pick.update(cx, |this, cx| this.set_api_form_internal(index == 1, cx))
                    },
                ))
                .into_any_element(),
        ),
    ];
    if !form.internal {
        rows.push(hint_row(
            "api-form-path-hint",
            "Folder",
            "The folder with the opencollection.yml. Kubiq writes that file into an empty folder. \
             A path in the project is relative to it.",
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .w(px(CONTROL_WIDTH))
                .child(text_field(
                    "api-form-path",
                    &form.path,
                    Width::Grow,
                    window,
                    cx,
                ))
                .child(ghost_button(
                    "api-form-browse",
                    None,
                    "Browse\u{2026}",
                    cx.listener(|this, _, window, cx| this.browse_api_folder(window, cx)),
                ))
                .into_any_element(),
        ));
    }
    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "api-form-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_api_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let source = form.id;
    let delete = (!form.is_new).then(|| {
        delete_control(
            id,
            "this source? Its files stay",
            app.workbench.settings.detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| this.delete_api_source(source, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let missing = app.api_form_source(cx).err();
    let footer = detail_footer(
        id,
        missing.is_none(),
        missing.unwrap_or(""),
        delete,
        cx.listener(|this, _, _, cx| this.close_api_form(cx)),
        cx.listener(|this, _, _, cx| this.save_api_form(cx)),
    );
    let name = form.name.read(cx).value().trim().to_string();
    let crumb = match (form.is_new, name.is_empty()) {
        (true, _) => "Add source".to_string(),
        (false, true) => "Edit source".to_string(),
        (false, false) => name,
    };
    detail_page(
        id,
        &["APIs", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.api_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_api_form(cx);
                }
            })
        },
        banner,
        vec![form_group("Source", rows)],
        footer,
    )
}
