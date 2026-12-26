//! The APIs section of the explorer: source → folders → requests, and one Environments row for each
//! source. The first row has the environment picker, `+` and the settings. A press on a request or an environment
//! opens its tab. The right-click menu: Open, the New entries, Rename, Copy path, Delete.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use super::{at, menu, menu_keys, method_mark, parts, quiet};
use crate::app::AppState;
use crate::state::api::{ApiState, MenuOwner, Node, Row};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    Disclosure, KubiqIcon, RootStatus, Status, banner, elided_with, panel, primary_button,
    root_status, section_loading, state_chip, status_line, tree_line,
};
use crate::ui::{choice_dropdown, empty};

/// The APIs section. Called by `ui::explorer::render_sections`.
pub fn render(app: &AppState, _window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // One row: the environment that every request uses, `+` and the settings. The section's own
    // title is over it.
    let header = parts::bar()
        .child(environment_picker(app, cx))
        .child(parts::rule())
        .child(parts::icon_action(
            "api-add",
            IconName::Plus,
            "New request, folder, environment or source",
            app.api(cx).is_some_and(|api| api.loaded),
            cx.listener(|this, event: &ClickEvent, _, cx| {
                this.open_api_menu(MenuOwner::Add, at(event), cx)
            }),
        ))
        .child(parts::rule())
        .child(parts::icon_action(
            "api-settings",
            IconName::Settings,
            "API settings",
            true,
            cx.listener(|this, _, _, cx| this.open_api_settings(cx)),
        ));
    let mut body = menu_keys(panel(), cx)
        .border_r_1()
        .border_color(theme::border())
        .child(header);
    let Some(api) = app.api(cx) else {
        return body.into_any_element();
    };
    if let Some(problem) = &api.problem {
        body = body.child(div().px_2().pb_1().child(banner(
            "api-problem",
            Status::Error,
            problem,
            Some(Box::new(
                cx.listener(|this, _, _, cx| this.dismiss_api_problem(cx)),
            )),
        )));
    }
    if let Some(reason) = &api.refusal {
        return body
            .child(div().p_2().child(status_line(Status::Error, reason)))
            .into_any_element();
    }
    if !api.loaded {
        return body
            .child(section_loading("api-loading", "Loading\u{2026}"))
            .into_any_element();
    }
    if api.sources.is_empty() {
        return body
            .child(first_page(app, api, cx))
            .children(menu(app, |owner| *owner == MenuOwner::Add, cx))
            .into_any_element();
    }
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let rows: Vec<AnyElement> = api
        .rows()
        .iter()
        .enumerate()
        .map(|(ix, row)| line(ix, row, api, font, cx))
        .collect();
    body.child(crate::ui::kit::scroll_area(
        div()
            .id("api-tree")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .children(rows),
    ))
    .children(menu(
        app,
        |owner| matches!(owner, MenuOwner::Add | MenuOwner::Row(_)),
        cx,
    ))
    .into_any_element()
}

/// The environment that every request uses. With none in any source, an empty room.
fn environment_picker(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let choices = app.api(cx).map(ApiState::environments).unwrap_or_default();
    let room = div().h_full().flex().flex_1().min_w(px(0.)).items_center();
    if choices.is_empty() {
        return room.into_any_element();
    }
    let chosen = app.project(cx).and_then(|id| app.api_environment(id));
    let selected = chosen
        .as_ref()
        .and_then(|name| choices.iter().position(|choice| choice.name == *name));
    let protected = selected.is_some_and(|at| choices[at].protected);
    let options: Vec<(&str, Option<&str>)> = std::iter::once(("No environment", None))
        .chain(choices.iter().map(|choice| {
            (
                choice.name.as_str(),
                choice
                    .protected
                    .then_some("Protected: a request that changes data asks first."),
            )
        }))
        .collect();
    let names: Vec<String> = choices.iter().map(|choice| choice.name.clone()).collect();
    let view = cx.entity();
    let picker = choice_dropdown(
        &view,
        app.workbench.open_menu,
        "api-environment",
        &options,
        selected.map_or(0, |at| at + 1),
        {
            let view = view.clone();
            move |index, _, cx| {
                let name = index.checked_sub(1).and_then(|at| names.get(at)).cloned();
                view.update(cx, |this, cx| this.choose_api_environment(name, cx));
            }
        },
    );
    let mut room = room.child(div().flex_1().min_w(px(0.)).child(picker));
    if protected {
        room = room.child(state_chip("Protected", theme::danger(), 1.0));
    }
    room.into_any_element()
}

/// What the section says with no source: the collections found in the project, and Add source.
fn first_page(app: &AppState, api: &ApiState, cx: &mut Context<AppState>) -> AnyElement {
    let found = found_rows(app, api, cx);
    let add = primary_button(
        "api-add-source",
        Some(IconName::Plus),
        "Add source",
        cx.listener(|this, _, window, cx| {
            this.open_api_settings(cx);
            this.open_api_form(None, window, cx)
        }),
    );
    let mut foot = div().flex().flex_col().items_center().gap_3();
    if !found.is_empty() {
        foot = foot.child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap_1()
                .child(quiet("Found in this project"))
                .children(found),
        );
    }
    empty::empty_page(
        "No API sources",
        "A source is a folder of HTTP requests in OpenCollection files. Add one to send its \
         requests from here.",
        KubiqIcon::ModeApi,
        Some(foot.child(add).into_any_element()),
    )
    .into_any_element()
}

/// The collections the host found and no source holds, each with its Add button.
pub(super) fn found_rows(
    app: &AppState,
    api: &ApiState,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    api.found
        .iter()
        .flatten()
        .filter(|found| app.api_source_of_folder(&found.path, cx).is_none())
        .enumerate()
        .map(|(ix, found)| {
            let add = found.clone();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(elided_with(
                            ("api-found-name", ix),
                            found.name.clone(),
                            found.name.clone(),
                            theme::text(),
                            theme::font(Family::Chrome, Role::Body),
                        ))
                        .child(elided_with(
                            ("api-found-path", ix),
                            found.path.clone(),
                            found.path.clone(),
                            theme::text_faint(),
                            theme::font(Family::Chrome, Role::Meta),
                        )),
                )
                .child(crate::ui::kit::ghost_button(
                    ("api-found-add", ix),
                    Some(IconName::Plus),
                    "Add",
                    cx.listener(move |this, _, _, cx| this.add_found_api(add.clone(), cx)),
                ))
                .into_any_element()
        })
        .collect()
}

/// One row of the section.
fn line(ix: usize, row: &Row, api: &ApiState, font: f32, cx: &mut Context<AppState>) -> AnyElement {
    let toggled = row.node.clone();
    let disclosure = match row.open {
        Some(open) => Disclosure::twisty(
            ("api-twisty", ix),
            open,
            cx.listener(move |this, _, _, cx| this.toggle_api_node(toggled.clone(), cx)),
        ),
        None => Disclosure::Gap,
    };
    let icon = |icon: Icon, tint| {
        icon.with_size(Size::Size(theme::icon_sm()))
            .text_color(tint)
            .into_any_element()
    };
    let mark = match &row.node {
        Node::Source(_) => icon(Icon::new(KubiqIcon::ModeApi), theme::accent()),
        Node::Folder(_) => icon(
            Icon::new(match row.open {
                Some(true) => IconName::FolderOpen,
                _ => IconName::Folder,
            }),
            theme::text_muted(),
        ),
        Node::Request(_) => match &row.method {
            // One width, so the names line up.
            Some(method) => method_mark(method)
                .w(px(theme::scaled(40.0)))
                .into_any_element(),
            None => icon(Icon::new(IconName::File), theme::text_faint()),
        },
        Node::Environments(_) => icon(Icon::new(IconName::Globe), theme::text_muted()),
        Node::Environment(_) => icon(
            Icon::new(IconName::Globe),
            match row.protected {
                true => theme::danger(),
                false => theme::text_faint(),
            },
        ),
    };
    let (colour, tooltip) = match &row.problem {
        Some(problem) => (theme::danger(), problem.clone()),
        None => (theme::text(), row.label.clone()),
    };
    let name = elided_with(
        ("api-name", ix),
        row.label.clone(),
        tooltip,
        colour,
        px(font),
    );
    let click = row.node.clone();
    let owner = MenuOwner::Row(row.node.clone());
    let mut line = tree_line(
        ("api-row", ix),
        row.depth,
        api.selected.as_ref() == Some(&row.node),
        font,
        disclosure,
        mark,
        name,
    )
    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.click_api_row(click.clone(), cx);
    }))
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.open_api_menu(
                owner.clone(),
                (f32::from(event.position.x), f32::from(event.position.y)),
                cx,
            );
        }),
    );
    if row.missing > 0 {
        let tip = match row.missing {
            1 => "1 secret has no value here".to_string(),
            n => format!("{n} secrets have no value here"),
        };
        line = line.child(
            div()
                .id(("api-missing", ix))
                .flex_none()
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .with_size(Size::Size(theme::icon_sm()))
                        .text_color(theme::warning()),
                ),
        );
    }
    let status = match (&row.problem, row.loading) {
        (Some(problem), _) => RootStatus::Error(problem.clone().into()),
        (None, true) => RootStatus::Loading,
        (None, false) => RootStatus::Idle,
    };
    line.children(root_status(("api-status", ix), status))
        .into_any_element()
}
