//! The frame of a request tab: the banners, the Request and YAML subtabs over one text, and Save.

use gpui::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement, Styled,
    Window, div, prelude::FluentBuilder as _, px, relative,
};
use gpui_component::IconName;
use gpui_component::input::Editor;

use super::{
    ApiSend, ApiStop, CONTEXT, at, environment, menu, menu_keys, parts, request, response,
};
use crate::app::{AppState, CloseEditor, SaveFile};
use crate::state::api::tab::{ApiTab, Doc, Facet, FileLoad};
use crate::state::api::{MenuOwner, file_from_key, file_stem};
use crate::state::overlay::Layer;
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::{
    KubiqIcon, Status, banner, elided, ghost_button, inline_confirm, section_loading, status_line,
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
        icon: tab.is_environment().then_some(IconName::Globe.into()),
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
    let (send, stop) = (key.to_string(), key.to_string());
    let (save, close) = (key.to_string(), key.to_string());
    let mut body = menu_keys(div(), cx)
        .key_context(CONTEXT)
        .when_some(tab.widgets.as_ref(), |this, widgets| {
            this.track_focus(&widgets.focus)
        })
        .on_action(cx.listener(move |this, _: &ApiStop, _, cx| this.cancel_api_send(&stop, cx)))
        .on_action(cx.listener(move |this, _: &ApiSend, _, cx| {
            // A question over the window comes first. An open menu is not one.
            if this.top_layer().is_none_or(|top| top == Layer::Menu) {
                this.send_api(&send, cx)
            }
        }))
        // The window's own Save and Close follow the last tab that came forward in any region, and
        // the keyboard is here.
        .on_action(cx.listener(move |this, _: &SaveFile, _, cx| this.save_api_tab(&save, cx)))
        .on_action(cx.listener(move |this, _: &CloseEditor, _, cx| this.close_api_tab(&close, cx)))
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
        (Facet::Form, Doc::Request(_)) => body.child(halves(app, tab, key, window, cx)),
    };
    let mine = key.to_string();
    body.children(menu(
        app,
        move |owner| owner.tab() == Some(mine.as_str()),
        cx,
    ))
    .children(request::value_popover(app, key, window, cx))
    .into_any_element()
}

/// The request over its answer. A text body shares the height with the answer, and the line
/// between them moves. Anything else takes the height that its rows need, up to a half, so no empty
/// room stands between the rows and the answer.
fn halves(
    app: &AppState,
    tab: &ApiTab,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let form = request::form(app, tab, key, window, cx);
    let answer = response::area(tab, key, cx);
    let frame = div().flex_1().min_h(px(0.)).w_full();
    let split = tab
        .widgets
        .as_ref()
        .filter(|_| request::fills(tab))
        .map(|widgets| widgets.split.clone());
    match split {
        Some(split) => frame.child(
            gpui_component::v_resizable(crate::ui::eid("api-split", key))
                .with_state(&split)
                .child(
                    gpui_component::resizable_panel()
                        .size(px(theme::scaled(260.0)))
                        .size_range(px(theme::scaled(120.0))..gpui::Pixels::MAX)
                        .child(form),
                )
                .child(gpui_component::resizable_panel().child(answer)),
        ),
        None => frame
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .max_h(relative(0.5))
                    .child(form),
            )
            .child(div().flex_1().min_h(px(0.)).child(answer)),
    }
    .into_any_element()
}

/// The top row: the subtabs, the file's path, Save and `⋯`.
fn bar(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let first = match tab.is_environment() {
        true => "Environment",
        false => "Request",
    };
    let (view, k) = (cx.entity(), key.to_string());
    let facets = parts::subtabs(
        "api-facet",
        vec![first.to_string(), "YAML".to_string()],
        match tab.facet {
            Facet::Form => 0,
            Facet::Yaml => 1,
        },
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
    let mut row = parts::bar()
        .child(facets)
        .child(div().flex_1().min_w(px(0.)).px_2().child(elided(
            "api-tab-path",
            tab.file.path.clone(),
            theme::text_faint(),
            theme::font(Family::Chrome, Role::Meta),
        )))
        .child(parts::rule())
        .child(parts::text_action(
            "api-save",
            None,
            if saving { "Saving\u{2026}" } else { "Save" },
            dirty && !saving,
            "There is nothing to save.",
            cx.listener(move |this, _, _, cx| this.save_api_tab(&k, cx)),
        ));
    if !tab.is_environment() {
        let (k, owner) = (key.to_string(), MenuOwner::Tab(key.to_string()));
        row = row
            .child(parts::rule())
            .child(parts::icon_action(
                "api-clone",
                KubiqIcon::ActionClone,
                "Clone this request",
                !matches!(tab.doc, Doc::Broken(_)),
                cx.listener(move |this, _, _, cx| {
                    let file = this
                        .api(cx)
                        .and_then(|api| api.tab(&k))
                        .map(|tab| tab.file.clone());
                    if let Some(file) = file {
                        this.clone_api_request(file, cx);
                    }
                }),
            ))
            .child(parts::rule())
            .child(parts::icon_action(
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
                .px_2()
                .py_1()
                .border_b(px(theme::hairline()))
                .border_color(theme::border())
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
