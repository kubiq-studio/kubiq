//! The request form: the method, the URL and Send, the variables the request uses, its examples,
//! and the Params, Headers, Body, Auth and Docs subtabs.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, point, px, relative,
};
use gpui_component::input::Editor;
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_http::model::{Auth, Body, KeyPlace, Request};
use kubiq_proto::api::{Layer, VariableView};

use super::tables::{row, table};
use super::{at, quiet};
use crate::app::AppState;
use crate::state::MenuId;
use crate::state::api::MenuOwner;
use crate::state::api::tab::{ApiTab, BODY_KINDS, Pane, body_kind};
use crate::state::api::widgets::{ApiWidgets, Table};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    RowAction, Status, Tab, Width, choice_pill, icon_button_if, pill, pill_row, popover_at,
    primary_button, primary_button_if, row_action, status_line, tab_strip, text_area, text_field,
    text_field_with,
};

/// The auth kinds the form offers, in the order they are drawn.
const AUTH_KINDS: [&str; 5] = ["Inherit", "None", "Basic", "Bearer", "API key"];

/// The upper half of a request tab.
pub(super) fn form(
    app: &AppState,
    tab: &ApiTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (Some(request), Some(shown), Some(widgets)) =
        (tab.request(), tab.shown(), tab.widgets.as_ref())
    else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let k = key.to_string();
    let count = |label: &str, count: usize| match count {
        0 => label.to_string(),
        n => format!("{label} {n}"),
    };
    let tabs = Pane::ALL
        .into_iter()
        .map(|pane| {
            Tab::new(match pane {
                Pane::Params => count(pane.label(), shown.params.len()),
                Pane::Headers => count(pane.label(), shown.headers.len()),
                Pane::Body if shown.body != Body::None => {
                    format!("{}: {}", pane.label(), BODY_KINDS[body_kind(&shown.body)])
                }
                Pane::Auth => format!("{}: {}", pane.label(), auth_label(&shown.auth)),
                _ => pane.label().to_string(),
            })
        })
        .collect();
    let active = Pane::ALL
        .iter()
        .position(|pane| *pane == tab.pane)
        .unwrap_or(0);
    let strip = tab_strip(
        "api-panes",
        tabs,
        active,
        move |index, _, cx| {
            if let Some(pane) = Pane::ALL.get(index).copied() {
                view.update(cx, |this, cx| this.show_api_pane(&k, pane, cx));
            }
        },
        None,
        None,
    );
    let pane = match tab.pane {
        Pane::Params => scroll(table(tab, key, Table::Params, window, cx)),
        Pane::Headers => scroll(table(tab, key, Table::Headers, window, cx)),
        Pane::Body => body_pane(tab, widgets, &shown, key, window, cx),
        Pane::Auth => scroll(auth_pane(tab, widgets, &shown.auth, key, window, cx)),
        Pane::Docs => scroll(
            div()
                .p_3()
                .child(text_area("api-docs", &widgets.docs, window, cx))
                .into_any_element(),
        ),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .child(url_row(tab, widgets, &shown, key, window, cx))
        .children(variables(app, tab, key, cx))
        .children(examples(tab, request, key, cx))
        .children(notes(request))
        .child(strip)
        .child(pane)
        .into_any_element()
}

fn scroll(content: AnyElement) -> AnyElement {
    div()
        .id("api-pane")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .py_1()
        .child(content)
        .into_any_element()
}

/// The method, the URL and Send. Send is Cancel while a send runs.
fn url_row(
    tab: &ApiTab,
    widgets: &ApiWidgets,
    shown: &Request,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let owner = MenuOwner::Method(key.to_string());
    let method = div()
        .id("api-method")
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h(px(28.))
        .px_2()
        .cursor_pointer()
        .bg(theme::surface())
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Dense))
                .text_color(theme::api_method(&shown.method))
                .child(shown.method.clone()),
        )
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.open_api_menu(owner.clone(), at(event), cx)
        }));
    let view = cx.entity();
    let k = key.to_string();
    let url = text_field_with(
        "api-url",
        &widgets.url,
        Width::Grow,
        window,
        cx,
        move |input| {
            // A pasted curl command fills the request. Any other text goes into the field.
            input.on_paste(move |item, _, cx| {
                let Some(text) = item.text() else {
                    return false;
                };
                view.update(cx, |this, cx| this.api_take_curl(&k, &text, cx))
            })
        },
    );
    let k = key.to_string();
    let send = match tab.running {
        Some(_) => crate::ui::kit::secondary_button(
            "api-cancel",
            Some(IconName::Close),
            "Cancel",
            cx.listener(move |this, _, _, cx| this.cancel_api_send(&k, cx)),
        )
        .into_any_element(),
        None => primary_button_if(
            "api-send",
            Some(IconName::Play),
            "Send",
            !shown.url.trim().is_empty(),
            "Type a URL.",
            cx.listener(move |this, _, _, cx| this.send_api(&k, cx)),
        )
        .into_any_element(),
    };
    row()
        .pt_2()
        .child(method)
        .child(url)
        .child(send)
        .into_any_element()
}

/// Where a value comes from, in words.
fn layer_label(layer: Layer) -> &'static str {
    match layer {
        Layer::Request => "the request",
        Layer::Machine => "this machine",
        Layer::Secret => "the secret kept on this machine",
        Layer::Environment => "the environment",
        Layer::Folder => "the folder",
        Layer::Collection => "the collection",
        Layer::BuiltIn => "Kubiq",
    }
}

/// The variables the request uses, as chips. One with no value is in the danger colour, and a
/// press on it sets it.
fn variables(
    app: &AppState,
    tab: &ApiTab,
    key: &str,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if tab.variables.is_empty() {
        return None;
    }
    let chosen = app.project(cx).and_then(|id| app.api_environment(id));
    let mut chips = Vec::new();
    for (ix, variable) in tab.variables.iter().enumerate() {
        chips.push(variable_chip(ix, variable, chosen.is_some(), key, cx));
    }
    Some(
        row()
            .flex_wrap()
            .child(quiet(match &chosen {
                Some(name) => format!("Variables in {name}"),
                None => "Variables, no environment".to_string(),
            }))
            .children(chips)
            .into_any_element(),
    )
}

fn variable_chip(
    ix: usize,
    variable: &VariableView,
    settable: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let unset = variable.layer.is_none();
    let tip = match (variable.layer, variable.secret, &variable.value) {
        (None, _, _) if settable => "This variable has no value. Click to set it.".to_string(),
        (None, _, _) => "This variable has no value. Choose an environment to set it.".to_string(),
        (Some(layer), true, _) => {
            format!("\u{2022}\u{2022}\u{2022}, from {}", layer_label(layer))
        }
        (Some(layer), false, value) => format!(
            "{}\nFrom {}",
            value.as_deref().unwrap_or(""),
            layer_label(layer)
        ),
    };
    let (ink, edge) = match unset {
        true => (theme::danger(), theme::danger()),
        false => (theme::text_muted(), theme::border()),
    };
    let label = match variable.secret && !unset {
        true => format!("{} \u{2022}\u{2022}\u{2022}", variable.name),
        false => variable.name.clone(),
    };
    let mut chip = pill(edge)
        .id(("api-variable", ix))
        .flex_none()
        .px_2()
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Micro))
        .text_color(ink)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .child(label);
    if unset && settable {
        let (key, name, secret) = (key.to_string(), variable.name.clone(), variable.secret);
        chip = chip
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.open_api_value(&key, &name, secret, at(event), window, cx)
            }));
    }
    chip.into_any_element()
}

/// The popover that sets a variable with no value.
pub(super) fn value_popover(
    app: &AppState,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if app.workbench.open_menu != Some(MenuId::Api) {
        return None;
    }
    let popover = app
        .api(cx)?
        .popover
        .as_ref()
        .filter(|popover| popover.key == key)?;
    let environment = app.api_environment(app.project(cx)?)?;
    let what = match popover.secret {
        true => format!(
            "The secret {} for {environment}. It is kept sealed on this machine and never in the \
             file.",
            popover.name
        ),
        false => format!(
            "The value of {} for {environment}, on this machine alone. The file does not change.",
            popover.name
        ),
    };
    let content = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .child(quiet(what))
        .child(text_field(
            "api-value",
            &popover.input,
            Width::Fill,
            window,
            cx,
        ))
        .child(div().flex().justify_end().child(primary_button(
            "api-value-save",
            None,
            "Save",
            cx.listener(|this, _, _, cx| this.save_api_value(cx)),
        )))
        .into_any_element();
    let view = cx.entity();
    Some(popover_at(
        point(px(popover.at.0), px(popover.at.1)),
        "api-value-popover".into(),
        px(theme::scaled(280.0)),
        px(theme::scaled(360.0)),
        Some(std::rc::Rc::new(crate::ui::handler(
            &view,
            |this, _, cx| this.close_menu(cx),
        ))),
        [content],
    ))
}

/// The request itself and its examples, as pills.
fn examples(
    tab: &ApiTab,
    request: &Request,
    key: &str,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let mut pills = Vec::new();
    if !request.examples.is_empty() {
        let k = key.to_string();
        pills.push(
            choice_pill(
                "api-example-none",
                "Request",
                tab.example.is_none(),
                cx.listener(move |this, _, _, cx| this.pick_api_example(&k, None, cx)),
            )
            .into_any_element(),
        );
    }
    for (ix, example) in request.examples.iter().enumerate() {
        let k = key.to_string();
        pills.push(
            choice_pill(
                ("api-example", ix),
                example.name.clone(),
                tab.example == Some(ix),
                cx.listener(move |this, _, _, cx| this.pick_api_example(&k, Some(ix), cx)),
            )
            .into_any_element(),
        );
    }
    let k = key.to_string();
    pills.push(
        icon_button_if(
            "api-example-add",
            IconName::Plus,
            "Add an example with what the form shows",
            true,
            cx.listener(move |this, _, _, cx| this.add_api_example(&k, cx)),
        )
        .into_any_element(),
    );
    if tab.example.is_some() {
        let (rename, remove) = (key.to_string(), key.to_string());
        pills.push(
            row_action(
                "api-example-rename",
                RowAction::Rename,
                cx.listener(move |this, _, window, cx| {
                    this.rename_api_example(&rename, window, cx)
                }),
            )
            .tip("Rename the example")
            .into_any_element(),
        );
        pills.push(
            row_action(
                "api-example-remove",
                RowAction::Delete,
                cx.listener(move |this, _, _, cx| this.ask_remove_api_example(&remove, cx)),
            )
            .tip("Remove the example")
            .into_any_element(),
        );
    }
    Some(
        row()
            .child(quiet("Examples"))
            .child(pill_row(pills))
            .into_any_element(),
    )
}

/// What the file holds and Kubiq does not use.
fn notes(request: &Request) -> Option<AnyElement> {
    (!request.notes.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .px_3()
            .py_1()
            .children(request.notes.iter().map(|note| quiet(note.clone())))
            .into_any_element()
    })
}

fn body_pane(
    tab: &ApiTab,
    widgets: &ApiWidgets,
    shown: &Request,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let kind = body_kind(&shown.body);
    let pills = BODY_KINDS
        .into_iter()
        .enumerate()
        .map(|(ix, label)| {
            let k = key.to_string();
            choice_pill(
                ("api-body-kind", ix),
                label,
                ix == kind,
                cx.listener(move |this, _, _, cx| this.set_api_body_kind(&k, ix, cx)),
            )
            .into_any_element()
        })
        .collect::<Vec<_>>();
    let head = row().child(pill_row(pills));
    let content = match &shown.body {
        Body::None => row().child(quiet("No body is sent.")).into_any_element(),
        Body::Raw { .. } => div()
            .flex_1()
            .min_h(px(0.))
            .border_t_1()
            .border_color(theme::border())
            .child(
                Editor::new(&widgets.body)
                    .h(relative(1.))
                    .p_0()
                    .border_0()
                    .text_size(theme::font(Family::Content, Role::Body)),
            )
            .into_any_element(),
        Body::Form(_) => scroll(table(tab, key, Table::Form, window, cx)),
        Body::Multipart(_) => scroll(
            div()
                .flex()
                .flex_col()
                .child(table(tab, key, Table::Parts, window, cx))
                .child(row().child(quiet(
                    "A file part names files in the collection's folder. A comma separates two \
                     paths.",
                )))
                .into_any_element(),
        ),
        Body::File { .. } => div()
            .flex()
            .flex_col()
            .child(labelled(
                "File",
                text_field("api-body-path", &widgets.body_path, Width::Fill, window, cx)
                    .into_any_element(),
            ))
            .child(labelled(
                "Content type",
                text_field("api-body-type", &widgets.body_type, Width::Fill, window, cx)
                    .into_any_element(),
            ))
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(head)
        .child(content)
        .into_any_element()
}

/// A label and its field.
pub(super) fn labelled(label: &str, field: AnyElement) -> AnyElement {
    row()
        .child(
            div()
                .flex_none()
                .w(px(theme::scaled(96.0)))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(label.to_string()),
        )
        .child(field)
        .into_any_element()
}

fn auth_label(auth: &Auth) -> &'static str {
    match auth {
        Auth::Unsupported(_) => "Other",
        auth => AUTH_KINDS[auth_kind(auth).unwrap_or(0)],
    }
}

/// The place of an auth in [`AUTH_KINDS`].
fn auth_kind(auth: &Auth) -> Option<usize> {
    Some(match auth {
        Auth::Inherit => 0,
        Auth::None => 1,
        Auth::Basic { .. } => 2,
        Auth::Bearer { .. } => 3,
        Auth::ApiKey { .. } => 4,
        Auth::Unsupported(_) => return None,
    })
}

fn auth_pane(
    tab: &ApiTab,
    widgets: &ApiWidgets,
    auth: &Auth,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let kind = auth_kind(auth);
    let pills = AUTH_KINDS
        .into_iter()
        .enumerate()
        .map(|(ix, label)| {
            let k = key.to_string();
            choice_pill(
                ("api-auth-kind", ix),
                label,
                Some(ix) == kind,
                cx.listener(move |this, _, _, cx| {
                    let empty = String::new;
                    let auth = match ix {
                        0 => Auth::Inherit,
                        1 => Auth::None,
                        2 => Auth::Basic {
                            username: empty(),
                            password: empty(),
                        },
                        3 => Auth::Bearer { token: empty() },
                        _ => Auth::ApiKey {
                            key: empty(),
                            value: empty(),
                            place: KeyPlace::Header,
                        },
                    };
                    // The kind that is chosen keeps what is typed in it.
                    if Some(ix) != kind {
                        this.set_api_auth(&k, auth, cx);
                    }
                }),
            )
            .into_any_element()
        })
        .collect::<Vec<_>>();
    let [first, second] = &widgets.auth;
    let field = |id: &'static str, label: &str, input| {
        labelled(
            label,
            text_field(id, input, Width::Fill, window, cx).into_any_element(),
        )
    };
    let hint = "Write a secret as a variable, {{token}}. The file then has its name alone.";
    let mut rows = match auth {
        Auth::Inherit => vec![
            row()
                .child(quiet(
                    "The nearest folder with an auth decides, then the collection.",
                ))
                .into_any_element(),
        ],
        Auth::None => vec![row().child(quiet("No auth is sent.")).into_any_element()],
        Auth::Basic { .. } => vec![
            field("api-auth-user", "User name", first),
            field("api-auth-password", "Password", second),
        ],
        Auth::Bearer { .. } => vec![field("api-auth-token", "Token", first)],
        Auth::ApiKey { .. } => vec![
            field("api-auth-key", "Name", first),
            field("api-auth-value", "Value", second),
        ],
        Auth::Unsupported(what) => vec![
            row()
                .child(status_line(
                    Status::Warning,
                    &format!("Kubiq cannot send the auth {what}. The file keeps it."),
                ))
                .into_any_element(),
        ],
    };
    if let Auth::ApiKey {
        key: name,
        value,
        place,
    } = auth
    {
        let pills = [("Header", KeyPlace::Header), ("Query", KeyPlace::Query)]
            .into_iter()
            .enumerate()
            .map(|(ix, (label, to))| {
                let (k, name, value) = (key.to_string(), name.clone(), value.clone());
                choice_pill(
                    ("api-auth-place", ix),
                    label,
                    *place == to,
                    cx.listener(move |this, _, _, cx| {
                        let auth = Auth::ApiKey {
                            key: name.clone(),
                            value: value.clone(),
                            place: to,
                        };
                        this.set_api_auth(&k, auth, cx)
                    }),
                )
                .into_any_element()
            })
            .collect::<Vec<_>>();
        rows.push(labelled("Send in", pill_row(pills).into_any_element()));
    }
    if matches!(
        auth,
        Auth::Basic { .. } | Auth::Bearer { .. } | Auth::ApiKey { .. }
    ) {
        rows.push(row().child(quiet(hint)).into_any_element());
    }
    if tab.example.is_some() {
        rows.push(
            row()
                .child(quiet("Every example uses the request's auth."))
                .into_any_element(),
        );
    }
    div()
        .flex()
        .flex_col()
        .child(row().child(pill_row(pills)))
        .children(rows)
        .into_any_element()
}
