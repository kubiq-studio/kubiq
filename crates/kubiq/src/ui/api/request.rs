//! The request form: the method, the URL, the example and Send in one row, the variables the request
//! uses, and the Params, Headers, Body, Auth and Docs subtabs.

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder as _, px,
    relative,
};
use gpui_component::IconName;
use gpui_component::input::{Editor, InputState};
use kubiq_http::model::{Auth, Body, KeyPlace, Request};
use kubiq_proto::api::{Layer, VariableView};

use super::tables::table;
use super::{MOD, at, parts, quiet};
use crate::app::AppState;
use crate::state::MenuId;
use crate::state::api::MenuOwner;
use crate::state::api::tab::{AUTH_KINDS, ApiTab, BODY_KINDS, Pane, auth_kind, body_kind};
use crate::state::api::widgets::{ApiWidgets, Table};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    Status, Width, popover_at, primary_button, primary_button_if, secondary_button, status_line,
    text_area, text_field,
};

/// Whether the subtab on screen takes all the height it gets: the editor of a text body.
pub(super) fn fills(tab: &ApiTab) -> bool {
    tab.pane == Pane::Body
        && tab
            .shown()
            .is_some_and(|request| matches!(request.body, Body::Raw { .. }))
}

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
        .map(|pane| match pane {
            Pane::Params => count(pane.label(), shown.params.len()),
            Pane::Headers => count(pane.label(), shown.headers.len()),
            Pane::Body if shown.body != Body::None => {
                format!("{}: {}", pane.label(), BODY_KINDS[body_kind(&shown.body)])
            }
            Pane::Auth => format!("{}: {}", pane.label(), auth_label(&shown.auth)),
            _ => pane.label().to_string(),
        })
        .collect();
    let active = Pane::ALL
        .iter()
        .position(|pane| *pane == tab.pane)
        .unwrap_or(0);
    let mut strip = parts::bar().child(parts::subtabs("api-panes", tabs, active, {
        move |index, _, cx| {
            if let Some(pane) = Pane::ALL.get(index).copied() {
                view.update(cx, |this, cx| this.show_api_pane(&k, pane, cx));
            }
        }
    }));
    // The kind of the body or of the auth is chosen in the same row.
    let kind = match tab.pane {
        Pane::Body => Some(parts::picker(
            "api-body-kind",
            BODY_KINDS[body_kind(&shown.body)],
            theme::text(),
            "The kind of the body",
            MenuOwner::Body(key.to_string()),
            cx,
        )),
        Pane::Auth => Some(parts::picker(
            "api-auth-kind",
            auth_label(&shown.auth),
            theme::text(),
            "The kind of the auth",
            MenuOwner::Auth(key.to_string()),
            cx,
        )),
        _ => None,
    };
    if let Some(kind) = kind {
        strip = strip.child(div().flex_1()).child(parts::rule()).child(kind);
    }
    let pane = match tab.pane {
        Pane::Params => scroll(table(tab, key, Table::Params, window, cx)),
        Pane::Headers => scroll(table(tab, key, Table::Headers, window, cx)),
        Pane::Body => body_pane(tab, widgets, &shown, key, window, cx),
        Pane::Auth => scroll(auth_pane(tab, widgets, &shown.auth, key, window, cx)),
        Pane::Docs => scroll(
            text_area("api-docs", &widgets.docs, window, cx)
                .border_l_0()
                .bg(theme::app_bg())
                .into_any_element(),
        ),
    };
    let frame = div()
        .w_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .child(url_row(tab, widgets, &shown, key, window, cx))
        .children(variables(app, tab, key, cx))
        .children(notes(request))
        .child(strip)
        .child(pane);
    match fills(tab) {
        true => frame.size_full().into_any_element(),
        false => frame.into_any_element(),
    }
}

/// Rows that scroll when they are higher than the room they have.
fn scroll(content: AnyElement) -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id("api-pane")
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(content),
    )
    .into_any_element()
}

/// A tooltip with what a button does and its shortcut.
fn key_tip(what: &str, key: &str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let tip = format!("{what} {MOD}{key}");
    move |window, cx| gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
}

/// The method, the URL, the example and Send. Send is Stop while a send runs.
fn url_row(
    tab: &ApiTab,
    widgets: &ApiWidgets,
    shown: &Request,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let method = parts::picker(
        "api-method",
        shown.method.clone(),
        theme::api_method(&shown.method),
        "The method",
        MenuOwner::Method(key.to_string()),
        cx,
    )
    .font_family(theme::MONO_FONT);
    let (view, k) = (cx.entity(), key.to_string());
    let url = parts::input("api-url", &widgets.url, window, cx, move |input| {
        // A pasted curl command fills the request. Any other text goes into the field.
        input.on_paste(move |item, _, cx| {
            let Some(text) = item.text() else {
                return false;
            };
            view.update(cx, |this, cx| this.api_take_curl(&k, &text, cx))
        })
    });
    let chosen = tab
        .example
        .and_then(|at| tab.request()?.examples.get(at))
        .map(|example| example.name.clone());
    let example = parts::picker(
        "api-example",
        chosen.clone().unwrap_or_else(|| "No example".to_string()),
        match chosen {
            Some(_) => theme::accent(),
            None => theme::text_muted(),
        },
        "The example that the form shows and Send uses",
        MenuOwner::Example(key.to_string()),
        cx,
    );
    let k = key.to_string();
    let ready = !shown.url.trim().is_empty();
    // One id for both, so the keyboard stays on the button when a send starts and ends.
    let send = match tab.running {
        Some(_) => secondary_button(
            "api-send",
            Some(IconName::Close),
            "Stop",
            cx.listener(move |this, _, _, cx| this.cancel_api_send(&k, cx)),
        )
        .tooltip(key_tip("Stop", "."))
        .border_0(),
        None => primary_button_if(
            "api-send",
            Some(IconName::Play),
            "Send",
            ready,
            "Type a URL.",
            cx.listener(move |this, _, _, cx| this.send_api(&k, cx)),
        )
        // The button that is off has its reason there.
        .when(ready, |this| this.tooltip(key_tip("Send", "\u{21b5}"))),
    };
    parts::line()
        .child(method)
        .child(parts::rule())
        .child(url)
        .child(parts::rule())
        .child(example)
        .child(parts::rule())
        .child(
            send.h_full()
                .tab_index(0)
                .focus_visible(|this| this.bg(theme::accent_muted())),
        )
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
        div()
            .w_full()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
            .child(
                quiet(match &chosen {
                    Some(name) => name.clone(),
                    None => "No environment".to_string(),
                })
                .px_2p5(),
            )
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
    let ink = match unset {
        true => theme::danger(),
        false => theme::text_muted(),
    };
    let label = match variable.secret && !unset {
        true => format!("{} \u{2022}\u{2022}\u{2022}", variable.name),
        false => variable.name.clone(),
    };
    let mut chip = div()
        .id(("api-variable", ix))
        .h(px(theme::scaled(24.0)))
        .flex()
        .flex_none()
        .items_center()
        .px_2()
        .border_l(px(theme::hairline()))
        .border_color(theme::border())
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Content, Role::Micro))
        .text_color(ink)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .child(label);
    if unset && settable {
        let (key, name, secret) = (key.to_string(), variable.name.clone(), variable.secret);
        chip = parts::stop(chip)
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

/// What the file holds and Kubiq does not use.
fn notes(request: &Request) -> Option<AnyElement> {
    (!request.notes.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .px_2p5()
            .py_1()
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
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
    match &shown.body {
        Body::None => note_row("No body is sent."),
        Body::Raw { .. } => div()
            .flex_1()
            .min_h(px(0.))
            .child(
                Editor::new(&widgets.body)
                    .h(relative(1.))
                    .p_0()
                    .border_0()
                    .text_size(theme::font(Family::Content, Role::Body)),
            )
            .into_any_element(),
        Body::Form(_) => scroll(table(tab, key, Table::Form, window, cx)),
        Body::Multipart(_) => scroll(table(tab, key, Table::Parts, window, cx)),
        Body::File { .. } => scroll(
            div()
                .flex()
                .flex_col()
                .child(field(
                    "api-body-path",
                    "File",
                    &widgets.body_path,
                    window,
                    cx,
                ))
                .child(field(
                    "api-body-type",
                    "Content type",
                    &widgets.body_type,
                    window,
                    cx,
                ))
                .into_any_element(),
        ),
    }
}

/// A row that says one thing.
fn note_row(text: &str) -> AnyElement {
    parts::line()
        .child(quiet(text.to_string()).px_2p5())
        .into_any_element()
}

/// A row with a label and its field.
pub(super) fn field(
    id: &'static str,
    label: &str,
    input: &Entity<InputState>,
    window: &Window,
    cx: &App,
) -> AnyElement {
    parts::line()
        .child(parts::label(label))
        .child(parts::input(id, input, window, cx, |input| input))
        .into_any_element()
}

fn auth_label(auth: &Auth) -> &'static str {
    auth_kind(auth).map_or("Other", |kind| AUTH_KINDS[kind])
}

fn auth_pane(
    tab: &ApiTab,
    widgets: &ApiWidgets,
    auth: &Auth,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let [first, second] = &widgets.auth;
    let mut rows = match auth {
        Auth::Inherit => vec![note_row(
            "The nearest folder with an auth decides, then the collection.",
        )],
        Auth::None => vec![note_row("No auth is sent.")],
        Auth::Basic { .. } => vec![
            field("api-auth-user", "User name", first, window, cx),
            field("api-auth-password", "Password", second, window, cx),
        ],
        Auth::Bearer { .. } => vec![field("api-auth-token", "Token", first, window, cx)],
        Auth::ApiKey { .. } => vec![
            field("api-auth-key", "Name", first, window, cx),
            field("api-auth-value", "Value", second, window, cx),
        ],
        Auth::Unsupported(what) => vec![
            div()
                .p_2()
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
        let (view, k) = (cx.entity(), key.to_string());
        let (name, value) = (name.clone(), value.clone());
        let places = parts::subtabs(
            "api-auth-place",
            vec!["Header".to_string(), "Query".to_string()],
            usize::from(*place == KeyPlace::Query),
            move |index, _, cx| {
                let auth = Auth::ApiKey {
                    key: name.clone(),
                    value: value.clone(),
                    place: match index {
                        0 => KeyPlace::Header,
                        _ => KeyPlace::Query,
                    },
                };
                view.update(cx, |this, cx| this.set_api_auth(&k, auth, cx));
            },
        );
        rows.push(
            parts::line()
                .child(parts::label("Send in"))
                .child(places)
                .into_any_element(),
        );
    }
    if matches!(
        auth,
        Auth::Basic { .. } | Auth::Bearer { .. } | Auth::ApiKey { .. }
    ) {
        rows.push(note_row(
            "Write a secret as a variable, {{token}}. The file then has its name alone.",
        ));
    }
    if tab.example.is_some() {
        rows.push(note_row("Every example uses the request's auth."));
    }
    div().flex().flex_col().children(rows).into_any_element()
}
