//! The frame of a request tab: the banners, the Request and YAML subtabs over one text, and Save.

use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Styled,
    Window, div, px, relative,
};
use gpui_component::IconName;
use gpui_component::input::Editor;

use super::{ApiSend, CONTEXT, at, environment, menu, request, response};
use crate::app::AppState;
use crate::state::api::tab::{ApiTab, Doc, Facet, FileLoad};
use crate::state::api::{MenuOwner, file_from_key, file_stem};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::{
    Status, banner, choice_group, elided, ghost_button, ghost_button_if, icon_button_if,
    inline_confirm, section_loading, status_line,
};
use crate::ui::viewer::note;

/// The tab: the request's name, a dot while it has changes, a pulse while a send runs.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let Some(tab) = app.api(cx).and_then(|api| api.tab(key)) else {
        let label = file_from_key(key).map_or_else(
            || "Request".to_string(),
            |file| file_stem(&file.path).to_string(),
        );
        return TabInfo {
            label: label.into(),
            ..TabInfo::default()
        };
    };
    let (dot_colour, dot_pulse) = match (tab.running.is_some(), tab.dirty()) {
        (true, _) => (Some(theme::info()), true),
        (false, true) => (Some(theme::warning()), false),
        (false, false) => (None, false),
    };
    let label = match tab.request().map(|request| request.method.trim()) {
        Some(method) if !method.is_empty() => format!("{method} {}", tab.title()),
        _ => tab.title(),
    };
    TabInfo {
        label: label.into(),
        dot_colour,
        dot_pulse,
        tooltip: Some(tab.file.path.clone().into()),
        icon: tab.is_environment().then_some(IconName::Globe),
        ..TabInfo::default()
    }
}

/// The tab's body.
pub fn render(
    app: &AppState,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = app.api(cx).and_then(|api| api.tab(key)) else {
        return note("Loading\u{2026}", theme::text_faint());
    };
    match &tab.load {
        FileLoad::Idle | FileLoad::Loading => {
            return section_loading("api-tab-loading", "Loading\u{2026}").into_any_element();
        }
        FileLoad::Failed(reason) => {
            return div()
                .p_3()
                .child(status_line(Status::Error, reason))
                .into_any_element();
        }
        FileLoad::Ready => {}
    }
    let send = key.to_string();
    let mut body = div()
        .key_context(CONTEXT)
        .on_action(cx.listener(move |this, _: &ApiSend, _, cx| this.send_api(&send, cx)))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .bg(theme::app_bg())
        .child(bar(tab, key, cx))
        .children(banners(tab, key, cx));
    body = match (tab.facet, &tab.doc) {
        (Facet::Yaml, _) => body.child(yaml(tab)),
        (Facet::Form, Doc::Broken(reason)) => body.child(broken(reason, key, cx)),
        (Facet::Form, Doc::Environment(_)) => {
            body.child(environment::form(app, tab, key, window, cx))
        }
        (Facet::Form, Doc::Request(_)) => body.child(
            div().flex_1().min_h(px(0.)).child(
                gpui_component::v_resizable(crate::ui::eid("api-split", key))
                    .child(
                        gpui_component::resizable_panel()
                            .size(px(theme::scaled(300.0)))
                            .size_range(px(theme::scaled(120.0))..gpui::Pixels::MAX)
                            .child(request::form(app, tab, key, window, cx)),
                    )
                    .child(gpui_component::resizable_panel().child(response::area(tab, key, cx))),
            ),
        ),
    };
    let mine = key.to_string();
    body.children(menu(
        app,
        move |owner| match owner {
            MenuOwner::Tab(key) | MenuOwner::Method(key) => *key == mine,
            _ => false,
        },
        cx,
    ))
    .children(request::value_popover(app, key, window, cx))
    .into_any_element()
}

/// The top row: the subtabs, the file's path, Save and `⋯`.
fn bar(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let k = key.to_string();
    let first = match tab.is_environment() {
        true => "Environment",
        false => "Request",
    };
    let facets = choice_group(
        "api-facet",
        &[(first, None), ("YAML", None)],
        match tab.facet {
            Facet::Form => 0,
            Facet::Yaml => 1,
        },
        true,
        move |index, _, cx| {
            let facet = match index {
                0 => Facet::Form,
                _ => Facet::Yaml,
            };
            view.update(cx, |this, cx| this.show_api_facet(&k, facet, cx));
        },
    );
    let k = key.to_string();
    let (saving, dirty) = (tab.saving.is_some(), tab.dirty() && !tab.gone);
    let mut row = div()
        .h(px(34.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(facets)
        .child(div().flex_1().min_w(px(0.)).child(elided(
            "api-tab-path",
            tab.file.path.clone(),
            theme::text_faint(),
            theme::font(Family::Chrome, Role::Meta),
        )))
        .child(ghost_button_if(
            "api-save",
            None,
            if saving { "Saving\u{2026}" } else { "Save" },
            dirty && !saving,
            "There is nothing to save.",
            cx.listener(move |this, _, _, cx| this.save_api_tab(&k, cx)),
        ));
    if !tab.is_environment() {
        let owner = MenuOwner::Tab(key.to_string());
        row = row.child(icon_button_if(
            "api-tab-menu",
            IconName::Ellipsis,
            "More actions",
            true,
            cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.open_api_menu(owner.clone(), at(event), cx)
            }),
        ));
    }
    row.into_any_element()
}

/// What stands between the text and the file, and the last refused change.
fn banners(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if tab.gone {
        let k = key.to_string();
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(status_line(
                Status::Warning,
                "This file was deleted. The tab still holds your changes.",
            )));
        if !tab.is_environment() {
            row = row.child(ghost_button(
                "api-restore",
                None,
                "Save as a new request",
                cx.listener(move |this, _, _, cx| this.restore_api_file(&k, cx)),
            ));
        }
        out.push(row.into_any_element());
    }
    if tab.conflict.is_some() {
        let (reload, overwrite) = (key.to_string(), key.to_string());
        out.push(inline_confirm(
            "api-conflict",
            "This file changed after the tab read it. Reload loses your changes. Overwrite loses \
             the changes in the file.",
            "Overwrite",
            "Reload",
            true,
            cx.listener(move |this, _, _, cx| this.settle_api_conflict(&overwrite, true, cx)),
            cx.listener(move |this, _, _, cx| this.settle_api_conflict(&reload, false, cx)),
        ));
    }
    if let Some(error) = &tab.error {
        let k = key.to_string();
        out.push(banner(
            "api-error",
            Status::Error,
            error,
            Some(Box::new(cx.listener(move |this, _, _, cx| {
                this.dismiss_api_error(&k, cx)
            }))),
        ));
    }
    out.into_iter()
        .map(|item| {
            div()
                .flex_none()
                .px_3()
                .py_1()
                .child(item)
                .into_any_element()
        })
        .collect()
}

fn yaml(tab: &ApiTab) -> AnyElement {
    let Some(widgets) = &tab.widgets else {
        return div().flex_1().into_any_element();
    };
    div()
        .flex_1()
        .min_h(px(0.))
        .child(
            Editor::new(&widgets.yaml)
                .h(relative(1.))
                .p_0()
                .border_0()
                .text_size(theme::font(Family::Content, Role::Body)),
        )
        .into_any_element()
}

/// The form of a text that cannot be read.
fn broken(reason: &str, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let k = key.to_string();
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .p_3()
        .child(status_line(Status::Error, reason))
        .child(ghost_button(
            "api-broken-yaml",
            None,
            "Edit as YAML",
            cx.listener(move |this, _, _, cx| this.show_api_facet(&k, Facet::Yaml, cx)),
        ))
        .into_any_element()
}
