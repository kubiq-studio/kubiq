//! The project picker.
//!
//! Richer than the shared `Picker`, because a project is not just a value: it is open in some
//! window or only remembered, it can be closed, forgotten, and — when its folder has gone —
//! pointed somewhere else. Rename and recolour live in project settings, next to the title chip.
//!
//! Three groups, top to bottom — open in this window, open in another window, history — so the
//! picker is the one place that answers "where is everything I have open?". A row moves between
//! groups as the project moves between windows; the projection behind that is
//! `crates/kubiq/src/state/windows.rs`, and the catalogue it projects belongs to the host.

use chrono::Utc;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, ElementId, Focusable, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, StatefulInteractiveElement, Styled, Window, WindowId, anchored, deferred, div,
    px,
};
use gpui_component::input::{Backspace, Delete, Input};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::projects::ProjectSnapshot;

use crate::app::{AppState, HostRef, focus_window, open_project_window};
use crate::state::{MenuId, RowAction, when};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{field, mono, section_label};

/// Where a row sits, which is what decides the actions it carries.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// Open in this window.
    Here,
    /// Open in another window, named by its letter.
    Elsewhere(char, WindowId),
    /// Not open anywhere.
    History,
}

/// How wide the panel is. A row carries the name only. The folder is the name's tooltip.
const PANEL_WIDTH: f32 = 420.0;

/// How many of History the panel draws before it hands the rest off to the "All projects" modal.
/// A menu is a glance, not a browse — past nine rows it is no longer faster than the modal it
/// would otherwise never be worth opening.
const HISTORY_SHOWN: usize = 9;

/// The context the picker and the "All projects" modal answer their keys in. Both views wear it on
/// the box that holds their search field, so one set of bindings serves both.
const CONTEXT: &str = "ProjectPicker";
const FIELD_CONTEXT: &str = "ProjectPicker > Input";

gpui::actions!(
    kubiq_project_picker,
    [
        PickerUp,
        PickerDown,
        PickerEnter,
        PickerNewWindow,
        PickerDismiss,
        PickerBackspace,
        PickerDelete,
        OpenProjectPicker,
        OpenAllProjects
    ]
);

/// The keys of both project lists, bound twice each for the reason `ui::navigator::key_bindings`
/// gives: the caret is in a field the component library has already bound these keys for.
///
/// **Backspace and Delete are bound too**, because the list needs them when the field is empty. The
/// handler hands the key back to the field whenever it holds text — see [`remove`].
pub fn key_bindings() -> Vec<KeyBinding> {
    fn both<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(CONTEXT)),
            KeyBinding::new(key, action, Some(FIELD_CONTEXT)),
        ]
    }
    [
        both("up", PickerUp),
        both("down", PickerDown),
        both("enter", PickerEnter),
        // Cmd on macOS, Ctrl elsewhere.
        both(crate::ui::secondary!("enter"), PickerNewWindow),
        both("escape", PickerDismiss),
        both("backspace", PickerBackspace),
        both("delete", PickerDelete),
    ]
    .into_iter()
    .flatten()
    .chain(
        // Window-wide, from a buffer too (`Input`), like the navigator's chord. Cmd only, on
        // every platform: Ctrl+E is end-of-line in a terminal and in an input.
        ["Workbench", "Input"].into_iter().flat_map(|context| {
            [
                KeyBinding::new("cmd-e", OpenProjectPicker, Some(context)),
                KeyBinding::new("cmd-shift-e", OpenAllProjects, Some(context)),
            ]
        }),
    )
    .collect()
}

/// Which of the two lists a key press is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Surface {
    Menu,
    All,
}

/// One row the keyboard can land on.
#[derive(Clone, Copy)]
enum Entry {
    Project(ProjectId, Group),
    Add,
    CloneRepo,
    Remote,
    Others,
}

/// The picker's selectable rows, top to bottom, in the order [`panel`] draws them.
fn entries(app: &AppState, cx: &App) -> Vec<Entry> {
    let groups = app.project_groups(cx);
    let empty = crate::state::WindowRegistry::read(cx).is_empty();
    let mut out = Vec::new();
    if !empty {
        out.extend(groups.here.iter().map(|p| Entry::Project(*p, Group::Here)));
        out.extend(
            groups
                .elsewhere
                .iter()
                .map(|(p, label, id)| Entry::Project(*p, Group::Elsewhere(*label, *id))),
        );
    }
    out.push(Entry::Add);
    out.push(Entry::CloneRepo);
    if app.dials_remotes() {
        out.push(Entry::Remote);
    }
    if !empty {
        out.extend(
            groups
                .history
                .iter()
                .take(HISTORY_SHOWN)
                .map(|p| Entry::Project(*p, Group::History)),
        );
        if groups.history.len() > HISTORY_SHOWN {
            out.push(Entry::Others);
        }
    }
    out
}

/// The row under the keyboard: how many rows there are, which one, and what it is. `None` when the
/// list is empty. The cursor is clamped here, because a filter can shrink the list under it.
fn current(app: &AppState, surface: Surface, cx: &App) -> Option<(usize, usize, Entry)> {
    let (all, cursor) = match surface {
        Surface::Menu => (entries(app, cx), app.workbench.project_cursor),
        Surface::All => {
            let state = app.workbench.all_projects.as_ref()?;
            let here = app.project_groups_unfiltered(cx).here;
            let all = crate::state::WindowRegistry::read(cx)
                .all_matching(&state.filter)
                .into_iter()
                .map(|id| match here.contains(&id) {
                    true => Entry::Project(id, Group::Here),
                    false => Entry::Project(id, Group::History),
                })
                .collect();
            (all, state.cursor)
        }
    };
    let at = cursor.min(all.len().checked_sub(1)?);
    Some((all.len(), at, all[at]))
}

/// The project the keyboard is on in the "All projects" modal, for its row highlight.
pub(crate) fn cursor_project(app: &AppState, cx: &App) -> Option<ProjectId> {
    match current(app, Surface::All, cx)? {
        (_, _, Entry::Project(id, _)) => Some(id),
        _ => None,
    }
}

/// Put the project keys on the box that holds a list's search field.
pub(crate) fn keyed<E: InteractiveElement>(
    el: E,
    surface: Surface,
    cx: &mut Context<AppState>,
) -> E {
    el.key_context(CONTEXT)
        .on_action(cx.listener(move |this, _: &PickerUp, _, cx| step(this, surface, false, cx)))
        .on_action(cx.listener(move |this, _: &PickerDown, _, cx| step(this, surface, true, cx)))
        .on_action(cx.listener(move |this, _: &PickerEnter, window, cx| {
            press(this, surface, false, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &PickerNewWindow, window, cx| {
            press(this, surface, true, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &PickerDismiss, _, cx| dismiss(this, surface, cx)))
        .on_action(cx.listener(move |this, _: &PickerBackspace, window, cx| {
            remove(this, surface, false, window, cx)
        }))
        .on_action(cx.listener(move |this, _: &PickerDelete, window, cx| {
            remove(this, surface, true, window, cx)
        }))
}

fn step(this: &mut AppState, surface: Surface, down: bool, cx: &mut Context<AppState>) {
    let Some((len, at, _)) = current(this, surface, cx) else {
        return;
    };
    let to = match down {
        true => (at + 1).min(len - 1),
        false => at.saturating_sub(1),
    };
    match surface {
        Surface::Menu => this.workbench.project_cursor = to,
        Surface::All => {
            if let Some(state) = this.workbench.all_projects.as_mut() {
                state.cursor = to;
                state.scroll.scroll_to_item(to);
            }
        }
    }
    cx.notify();
}

fn dismiss(this: &mut AppState, surface: Surface, cx: &mut Context<AppState>) {
    match surface {
        // An open Forget question goes first: Escape answers it before it closes the menu.
        _ if this.workbench.row_action.is_some() => this.set_row_action(None, cx),
        Surface::Menu => this.close_menu(cx),
        Surface::All => this.close_all_projects(cx),
    }
}

/// Enter, or with `new_window` Cmd/Ctrl+Enter. A new window is for a project row only.
fn press(
    this: &mut AppState,
    surface: Surface,
    new_window: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let Some((_, _, entry)) = current(this, surface, cx) else {
        return;
    };
    match (entry, new_window) {
        (Entry::Project(project, group), true) => {
            if crate::IN_PAGE || matches!(group, Group::Elsewhere(..)) {
                return;
            }
            match surface {
                Surface::Menu => this.clear_project_filter(window, cx),
                Surface::All => this.close_all_projects(cx),
            }
            open_project_window(Some(project), cx);
        }
        (_, true) => {}
        (Entry::Project(project, group), false) => match surface {
            Surface::Menu => {
                // Enter on an open Forget question is its Forget button.
                if let Some((id, RowAction::ConfirmForget)) = this.workbench.row_action
                    && id == project
                {
                    clear_search(this, Surface::Menu, window, cx);
                    this.forget_project(project, cx);
                } else {
                    open_row(this, project, group, window, cx);
                }
            }
            Surface::All => {
                // Enter on an open Forget question is its Forget button.
                if let Some((id, RowAction::ConfirmForget)) = this.workbench.row_action
                    && id == project
                {
                    clear_search(this, Surface::All, window, cx);
                    this.forget_project(project, cx);
                    return;
                }
                match group {
                    Group::Here => this.activate_project(project, cx),
                    _ => this.take_project(project, cx),
                }
                this.close_all_projects(cx);
            }
        },
        (Entry::Add, false) => this.choose_folder(None, window, cx),
        (Entry::CloneRepo, false) => this.open_clone(None, window, cx),
        (Entry::Remote, false) => open_remote(this, window, cx),
        (Entry::Others, false) => this.open_all_projects(window, cx),
    }
}

/// Backspace or Delete. **A field with text keeps the key**: it goes back to the field as an edit.
/// Only an empty field turns it into "delete the project under the cursor".
fn remove(
    this: &mut AppState,
    surface: Surface,
    forward: bool,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let field = match surface {
        Surface::Menu => &this.project_search,
        Surface::All => &this.all_projects_search,
    };
    if !field.read(cx).value().is_empty() {
        match forward {
            true => window.dispatch_action(Box::new(Delete), cx),
            false => window.dispatch_action(Box::new(Backspace), cx),
        }
        return;
    }
    let Some((_, _, Entry::Project(project, group))) = current(this, surface, cx) else {
        return;
    };
    match (surface, group) {
        // An open project is closed by its button, never by a stray key.
        (_, Group::Here) => {}
        (Surface::Menu, _) => this.set_row_action(Some((project, RowAction::ConfirmForget)), cx),
        (Surface::All, _) => this.set_row_action(Some((project, RowAction::ConfirmForget)), cx),
    }
}

/// Empty the search field of the list a key or click is for.
fn clear_search(
    this: &mut AppState,
    surface: Surface,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    match surface {
        Surface::Menu => this.clear_project_filter(window, cx),
        Surface::All => {
            let search = this.all_projects_search.clone();
            search.update(cx, |state, cx| state.set_value("", window, cx));
        }
    }
}

/// What clicking a project row does for where it sits: point this window at it, go to the window
/// that has it, or open it here.
fn open_row(
    this: &mut AppState,
    project: ProjectId,
    group: Group,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    this.clear_project_filter(window, cx);
    match group {
        Group::Here => this.activate_project(project, cx),
        Group::Elsewhere(_, id) => {
            this.close_menu(cx);
            focus_window(id, cx);
        }
        Group::History => this.take_project(project, cx),
    }
}

/// The remote row's action: the folder browser when a host is attached, the connect modal if not.
fn open_remote(this: &mut AppState, window: &mut Window, cx: &mut Context<AppState>) {
    match this.preferred_remote_host() {
        Some((host, label)) => this.open_remote_project_picker(host, label, window, cx),
        None => this.open_remote_connect(window, cx),
    }
}

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> impl IntoElement {
    let colour = app.project_tint(cx);
    let open = app.workbench.open_menu == Some(MenuId::Project);
    let name = app.project_name(cx);

    let mut trigger = div()
        .id("project-picker")
        .relative()
        .h_full()
        // A floor rather than a size: a short project name still gives the chip a shape.
        .min_w(px(120.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        // The project's own colour, filled: the window says which project it is at a glance.
        .bg(colour)
        .text_color(theme::on_accent())
        .text_size(theme::font(Family::Chrome, Role::Body))
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(Size::XSmall)
                .text_color(theme::on_accent()),
        )
        .child(name)
        .on_click(cx.listener(|this, _, window, cx| this.open_project_picker(window, cx)));

    if open {
        trigger = trigger.child(panel(app, window, cx));
    }

    trigger
}

/// The window's letter, in a box of its own beside the picker.
///
/// **Beside rather than inside.** The picker's chip answers "which project", and a letter inside it
/// reads as part of that answer; the letter is about the window. Its own box, in the project's
/// tint, so the two still read as one piece of chrome. Absent while the session has one window,
/// which has nothing to be told apart from.
///
/// It takes the strip's full height, like the chip beside it, and is separated from it by a single
/// pixel: two boxes of the same height reading as one piece, with the seam visible. Its left edge
/// touches the window's, because there is nothing there to be separated from.
pub fn window_badge(app: &AppState, cx: &App) -> Option<impl IntoElement> {
    app.several_windows(cx).then(|| {
        div()
            .h_full()
            .w(px(26.))
            .mr(px(1.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .bg(app.project_tint(cx))
            .text_color(theme::on_accent())
            .text_size(theme::font(Family::Chrome, Role::Label))
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .child(app.window_label(cx).to_string())
    })
}

fn panel(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let groups = app.project_groups(cx);
    let empty = crate::state::WindowRegistry::read(cx).is_empty();
    let under = current(app, Surface::Menu, cx).map(|(_, _, entry)| entry);
    let focused = app
        .project_search
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);

    let mut body = div()
        .w(px(PANEL_WIDTH))
        .flex()
        .flex_col()
        .bg(theme::surface_raised())
        // The panel is a child of the trigger, which sets `on_accent` for its chip. Without its own
        // colour the search field inherits that, and it is near white in the light palette.
        .text_color(theme::text())
        .border_l(px(theme::accent_edge()))
        .border_color(app.project_tint(cx))
        .shadow_lg()
        // The panel's empty area and the gaps between rows hit nothing of their own, so without
        // this the click falls through to whatever panel is underneath.
        .occlude()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            field(app.project_tint(cx), focused)
                .h(px(34.))
                .pl_3()
                .flex_none()
                .gap_2()
                .border_b_1()
                .border_color(theme::border())
                .child(
                    Icon::new(IconName::Search)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(
                            Input::new(&app.project_search)
                                .appearance(false)
                                .text_color(theme::text()),
                        ),
                ),
        );
    body = keyed(body, Surface::Menu, cx);

    if let Some(error) = &app.workbench.project_error {
        body = body.child(banner(error.clone(), cx));
    }

    if empty {
        // A first run has nothing to list, and saying so is better than three empty headings.
        body = body.child(
            div()
                .px_3()
                .py_4()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("No projects yet."),
        );
    } else {
        let heading = match app.several_windows(cx) {
            true => format!("This window \u{b7} {}", app.window_label(cx)),
            false => "This window".to_string(),
        };
        body = group(
            body,
            &heading,
            groups
                .here
                .iter()
                .flat_map(|project| {
                    let mut rows = vec![row(app, *project, Group::Here, under, cx)];
                    rows.extend(crate::ui::workspace::project_menu_rows(app, *project, cx));
                    rows
                })
                .collect(),
        );

        body = group(
            body,
            "Other windows",
            groups
                .elsewhere
                .iter()
                .map(|(project, label, id)| {
                    row(app, *project, Group::Elsewhere(*label, *id), under, cx)
                })
                .collect(),
        );
    }

    // The three ways in, ahead of History rather than after it: what is already open answers
    // "where is everything", and how to add to that list is one topic, read together. History is
    // what has piled up, and reads better as the thing the panel ends on. Always drawn, because
    // on a first run it is the only thing there is to do.
    body = body
        .child(add_row(matches!(under, Some(Entry::Add)), cx))
        .child(clone_row(matches!(under, Some(Entry::CloneRepo)), cx))
        // Remote hosts are experimental (`Tier::Experimental`): no row while the switch is off.
        .when(
            app.offers(crate::state::settings::Tier::Experimental),
            |body| body.child(remote_row(app, matches!(under, Some(Entry::Remote)), cx)),
        );

    if !empty {
        let mut history_rows: Vec<AnyElement> = groups
            .history
            .iter()
            .take(HISTORY_SHOWN)
            .map(|project| row(app, *project, Group::History, under, cx))
            .collect();
        if groups.history.len() > HISTORY_SHOWN {
            history_rows.push(others_row(matches!(under, Some(Entry::Others)), cx));
        }
        body = group(body, "History", history_rows);
    }

    deferred(
        anchored()
            .snap_to_window_with_margin(px(8.))
            .child(body.on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_menu(cx)))),
    )
    .priority(1)
    .into_any_element()
}

/// A heading and its rows, or nothing at all. An empty group is not drawn: the filter would
/// otherwise leave three headings over one row.
fn group(body: gpui::Div, label: &str, rows: Vec<AnyElement>) -> gpui::Div {
    if rows.is_empty() {
        return body;
    }
    body.child(div().px_2().pt_2().pb_1().child(section_label(label)))
        .children(rows)
}

fn row(
    app: &AppState,
    project: ProjectId,
    group: Group,
    under: Option<Entry>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let selected = matches!(under, Some(Entry::Project(p, _)) if p == project);
    let registry = crate::state::WindowRegistry::read(cx);
    let Some(entry) = registry.project(project) else {
        return div().into_any_element();
    };
    let entry: ProjectSnapshot = entry.clone();
    let colour = theme::project_tint(
        entry.record.temporary,
        entry.record.colour,
        entry.record.custom_colour,
    );
    let is_current = group == Group::Here && app.project(cx) == Some(project);

    // One row at a time expands into a Forget confirmation, and it takes the row's place while
    // it is open. Rename and recolour live in project settings, not on the row.
    if let Some((id, RowAction::ConfirmForget)) = app.workbench.row_action
        && id == project
    {
        return forget_row(&entry, project, Surface::Menu, cx);
    }

    let healthy = entry.health.is_ok();
    let full_path = entry.record.path.clone();
    let tooltip = full_path;

    let mut line = div()
        .id(ElementId::Name(format!("project-{project}").into()))
        .h(px(30.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .when(selected, |this| this.bg(theme::selected_focus()))
        .hover(|this| this.bg(theme::hover()))
        .child(div().size(px(8.)).flex_none().rounded_full().bg(colour))
        // A project reported by a remote host carries that host's mark: a network icon for
        // the fact of remote, and the OS letter for which kind of machine it is — with the
        // whole of what the host has said as the tooltip. Local projects carry nothing: the
        // local machine is the default, and marking every row would mark nothing.
        .children(host_badge(app, project))
        .children(remote_dot(app, project))
        // The name takes the room the row has, and carries the whole path as its tooltip whether
        // or not the row was wide enough to print the folder beside it.
        .child(
            div()
                .id(ElementId::Name(format!("project-name-{project}").into()))
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(if is_current {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .truncate()
                .child(entry.record.name.clone())
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                }),
        );

    // A folder that is not there is marked, never quietly repaired and never removed.
    if !healthy {
        line = line.child(
            Icon::new(IconName::TriangleAlert)
                .with_size(Size::XSmall)
                .text_color(theme::warning()),
        );
    }

    // Every open project prints the window holding it; a remembered one prints how long ago.
    line = match group {
        Group::Here => line.children(
            app.several_windows(cx)
                .then(|| window_mark(app.window_label(cx), colour)),
        ),
        Group::Elsewhere(label, _) => line.child(window_mark(label, theme::text_muted())),
        Group::History => line.child(
            // Rendered now rather than stored: how long ago something was is a fact about the
            // moment it is drawn.
            mono(
                when::relative_opt(entry.record.last_opened_at, Utc::now()),
                theme::text_faint(),
            )
            .text_size(theme::font(Family::Chrome, Role::Micro)),
        ),
    };

    // A project whose folder has gone offers the two actions that can help. Not a drone-served
    // one: its folder is on the drone's machine, and a folder picked on this one would re-point
    // the record at the wrong disk — opening it again is what re-dials.
    if !healthy && entry.record.runs_on.is_none() && !crate::IN_PAGE {
        line = line.child(action(
            format!("project-locate-{project}"),
            IconName::FolderOpen,
            "Locate",
            cx.listener(move |this, _, window, cx| {
                this.clear_project_filter(window, cx);
                this.choose_folder(Some(project), window, cx)
            }),
        ));
    }

    // Take it from the window that holds it: the one action a project in another window needs.
    if matches!(group, Group::Elsewhere(..)) {
        line = line.child(action(
            format!("project-take-{project}"),
            IconName::ArrowLeft,
            "Take into this window",
            cx.listener(move |this, _, window, cx| {
                this.clear_project_filter(window, cx);
                this.take_project(project, cx)
            }),
        ));
    }

    // Send it to a window of its own. It leaves this window, and this window closes if it held
    // nothing else.
    if !crate::IN_PAGE && !matches!(group, Group::Elsewhere(..)) {
        line = line.child(action(
            format!("project-window-{project}"),
            IconName::ExternalLink,
            "Open in a new window",
            cx.listener(move |this, _, window, cx| {
                this.clear_project_filter(window, cx);
                open_project_window(Some(project), cx)
            }),
        ));
    }

    if group == Group::Here {
        line = line.child(action(
            format!("project-close-{project}"),
            IconName::Close,
            "Close in this window",
            cx.listener(move |this, _, window, cx| {
                this.clear_project_filter(window, cx);
                this.close_project(project, false, cx)
            }),
        ));
    } else {
        line = line.child(action(
            format!("project-forget-{project}"),
            IconName::Delete,
            "Forget",
            cx.listener(move |this, _, window, cx| {
                this.clear_project_filter(window, cx);
                this.set_row_action(Some((project, RowAction::ConfirmForget)), cx)
            }),
        ));
    }

    // Clicking the row does the obvious thing for where it sits: point this window at it, go to the
    // window that has it, or open it here.
    let click = cx.listener(move |this, _, window, cx| open_row(this, project, group, window, cx));

    line.on_click(click).into_any_element()
}

/// The connection dot beside a remote project's name: green while a drone serves it, grey while
/// it is pinned to a drone and none does. Local projects carry none.
fn remote_dot(app: &AppState, project: ProjectId) -> Option<AnyElement> {
    let (colour, tip) = if app.project_pinned_unserved(project) {
        (
            theme::text_faint(),
            "Remote project: its host is not attached",
        )
    } else if app.project_host(project) != HostRef::Local {
        (theme::success(), "Remote project: its host is attached")
    } else {
        return None;
    };
    Some(
        div()
            .id(ElementId::Name(format!("project-remote-{project}").into()))
            .size(px(6.))
            .flex_none()
            .rounded_full()
            .bg(colour)
            .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tip).build(window, cx))
            .into_any_element(),
    )
}

/// A remote project's host mark: the network icon plus the OS letter, or nothing for a local
/// project. The tooltip is everything the host has said about itself — hostname, OS and
/// triplet, resources — or the honest admission that nothing has arrived yet.
fn host_badge(app: &AppState, project: ProjectId) -> Option<AnyElement> {
    let host = app.project_host(project);
    if host == HostRef::Local {
        return None;
    }
    let (letter, tooltip) = match app.remote_host_meta(host) {
        Some(meta) => (os_letter(meta.os.as_deref()), meta.tooltip()),
        None => (
            "R".to_string(),
            "a remote host Kubiq has not heard from yet".to_string(),
        ),
    };
    Some(
        div()
            .id(ElementId::Name(format!("project-host-{project}").into()))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Icon::new(IconName::Network)
                    .with_size(Size::XSmall)
                    .text_color(theme::text_faint()),
            )
            .child(
                mono(letter, theme::text_faint())
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta)),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .into_any_element(),
    )
}

/// One letter for an OS: the first character, uppercased — `macos` reads `M`, `linux` `L`,
/// `windows` `W`. Unknown reads `?`, which is a fact about the host not having said, not a
/// guess about what it runs.
fn os_letter(os: Option<&str>) -> String {
    os.and_then(|os| os.chars().next())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

/// The last component of a path, with a leading `.../` when the path has a parent. A picker row
/// is one line; the full path is the tooltip.
pub(crate) fn path_tail(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    match trimmed.rsplit_once(['/', '\\']) {
        Some((_, leaf)) if !leaf.is_empty() => format!(".../{leaf}"),
        _ => path.to_string(),
    }
}

/// Forgetting is not deleting, and the confirmation says so.
pub(crate) fn forget_row(
    entry: &ProjectSnapshot,
    project: ProjectId,
    surface: Surface,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = entry.record.name.clone();
    div()
        .px_2()
        .py_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(theme::warning_soft())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::warning())
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child(format!(
                    "Forget {name}? Its view state goes; the folder is untouched."
                )),
        )
        .child(small_button(
            "forget-cancel",
            "Cancel",
            theme::text_muted(),
            cx.listener(|this, _, _, cx| this.set_row_action(None, cx)),
        ))
        .child(small_button(
            "forget-confirm",
            "Forget",
            theme::danger(),
            cx.listener(move |this, _, window, cx| {
                clear_search(this, surface, window, cx);
                this.forget_project(project, cx)
            }),
        ))
        .into_any_element()
}

/// The always-present way in for a project Kubiq has never seen. It opens the platform's own folder
/// dialog rather than a browser of Kubiq's; the folder is not added until project settings confirms.
fn add_row(selected: bool, cx: &mut Context<AppState>) -> impl IntoElement {
    div()
        .id("project-add")
        .h(px(34.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_t_1()
        .border_color(theme::border())
        .cursor_pointer()
        .when(selected, |this| this.bg(theme::selected_focus()))
        .hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::Plus)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("Add a project\u{2026}"),
        )
        .on_click(cx.listener(|this, _, window, cx| this.choose_folder(None, window, cx)))
}

/// The other way in: a project Kubiq has to fetch first.
///
/// Always enabled, connections or not — the paste half of the clone modal needs no identity, so
/// there is nothing here to disable.
fn clone_row(selected: bool, cx: &mut Context<AppState>) -> impl IntoElement {
    div()
        .id("project-clone")
        .h(px(34.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_t_1()
        .border_color(theme::border())
        .cursor_pointer()
        .when(selected, |this| this.bg(theme::selected_focus()))
        .hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::Globe)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("Clone a project\u{2026}"),
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_clone(None, window, cx)))
}

/// The third way in: a folder on a host reached over the network rather than sitting on this
/// machine.
///
/// **Always drawn, never disabled.** A row that vanishes or greys out until a host is attached
/// would leave a user who has never connected one with no visible path to the feature at all — the
/// row itself is the only place a first-time user learns this exists. So a click with nothing
/// attached opens the connect modal instead of the folder browser: the obvious next step is
/// finishing what the row asked for, not a dead end explaining why it cannot be done yet. Once
/// dialled, the click goes straight to the folder browser.
///
/// **More than one remote picks the active one.** The Hosts settings section is where that choice
/// is made explicit — `AppState::preferred_remote_host` reads `Bus::active`, so a user who cares
/// which remote this row opens sets it there first. With nothing chosen (the common case, since
/// `active` starts and mostly stays `Local`) this still resolves to a host — the first one
/// attached, on the same "usable the moment one remote exists" grounds the old attach-order
/// fallback stood on — so the row never goes from working to refusing to act just because a
/// second remote showed up.
fn remote_row(app: &AppState, selected: bool, cx: &mut Context<AppState>) -> impl IntoElement {
    let preferred = app.preferred_remote_host();
    let label = match &preferred {
        Some((_, label)) => format!("Open a project on {label}\u{2026}"),
        None => "Open remote project\u{2026}".to_string(),
    };

    div()
        .id("project-remote")
        .h(px(34.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_t_1()
        .border_color(theme::border())
        .cursor_pointer()
        .when(selected, |this| this.bg(theme::selected_focus()))
        .hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::Network)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(label),
        )
        .on_click(cx.listener(|this, _, window, cx| open_remote(this, window, cx)))
}

/// History's own tenth row, drawn only when the group is hiding more than it shows: the way to
/// the rest of the catalogue, searchable and with its own actions, rather than a panel that just
/// keeps growing.
fn others_row(selected: bool, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .id("project-history-others")
        .h(px(30.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .when(selected, |this| this.bg(theme::selected_focus()))
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child("Others\u{2026}"),
        )
        .on_click(cx.listener(|this, _, window, cx| this.open_all_projects(window, cx)))
        .into_any_element()
}

/// What the host last refused to do. Dismissible, because it is history the moment it is read.
fn banner(error: String, cx: &mut Context<AppState>) -> impl IntoElement {
    div()
        .px_2()
        .py_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .bg(theme::danger_soft())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::danger())
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child(error),
        )
        .child(
            small_button(
                "project-error-dismiss",
                "Dismiss",
                theme::text_muted(),
                cx.listener(|this, _, _, cx| this.dismiss_project_error(cx)),
            )
            .debug_selector(|| "project-error-dismiss".into()),
        )
}

/// A window's letter, in the small outlined square the picker prints beside every open project.
/// The titlebar's own is [`window_badge`], which is filled and is about this window rather than
/// about a row.
fn window_mark(label: char, colour: gpui::Rgba) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(colour)
        .border_1()
        .border_color(colour)
        .child(label.to_string())
}

pub(crate) fn action(
    id: String,
    icon: IconName,
    tooltip: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(id.into()))
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .tooltip(move |window, cx| gpui_component::tooltip::Tooltip::new(tooltip).build(window, cx))
        .child(
            Icon::new(icon)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        // The row beneath carries its own `on_click` — locating, taking, closing or forgetting
        // must not also fire it, so the click stops here rather than bubbling.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click)
}

fn small_button(
    id: &'static str,
    label: &'static str,
    colour: gpui::Rgba,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(22.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .bg(theme::surface())
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(colour)
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(label)
        .on_click(on_click)
}

#[cfg(test)]
mod tests {
    use super::path_tail;

    #[test]
    fn a_nested_path_shows_the_leaf_with_a_leading_ellipsis() {
        assert_eq!(path_tail("/Users/mdn/works/kubiq"), ".../kubiq");
    }

    #[test]
    fn a_leaf_is_shown_whole() {
        assert_eq!(path_tail("kubiq"), "kubiq");
    }

    #[test]
    fn a_trailing_separator_does_not_invent_an_empty_leaf() {
        assert_eq!(path_tail("/Users/mdn/works/kubiq/"), ".../kubiq");
    }
}
