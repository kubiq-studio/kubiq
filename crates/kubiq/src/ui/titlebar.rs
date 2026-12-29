//! The top row: what is open, where it lives, and the switches for the dock's three edge regions.

use gpui::prelude::FluentBuilder as _;
use std::time::Duration;

use gpui::{
    AnimationExt as _, App, ClickEvent, Context, Focusable, InteractiveElement as _, IntoElement,
    ParentElement, StatefulInteractiveElement as _, Styled, Window, div, pulsating_between, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};

use kubiq_proto::notifications::{KubiqLink, Level};

use crate::app::{AppState, NavBack, NavForward};
use crate::ext::ids;
use crate::state::MenuId;
use crate::state::ui_id::{self, UiId};
use crate::theme;
use crate::ui::ident::Identified as _;
use crate::ui::kit::{
    KubiqIcon, StripItem, StripRow, ToolStrip, badge, field, icon_button, mono, pulse_animation,
};
use crate::ui::{menus, navigator, project_menu};

/// The instant-help button's tooltip: what the mode is, how to use it and how to leave it.
pub const INSTANT_HELP_TIP: &str = "Click for instant help — then point at any control to see \
                                    what it does. Click again or press Esc to leave (⇧F1).";

/// The icon a titlebar control draws, by its name — what the onboarding shows beside the words
/// that name the control. Kept beside the buttons so a new icon on the strip is changed in one
/// file; `None` for a place with no single icon (the project, the command field, the clusters).
pub fn control_icon(id: &UiId, dark: bool) -> Option<Icon> {
    let icon: Icon = match id {
        id if *id == ui_id::TITLEBAR_NEW_PROJECT => IconName::Plus.into(),
        id if *id == ui_id::TITLEBAR_NAV_BACK => IconName::ChevronLeft.into(),
        id if *id == ui_id::TITLEBAR_NAV_FORWARD => IconName::ChevronRight.into(),
        id if *id == ui_id::TITLEBAR_NEW_PROJECT_MENU
            || *id == ui_id::TITLEBAR_HIDDEN_AGENTS
            || *id == ui_id::TITLEBAR_NEW_TERMINAL_MENU
            || *id == ui_id::TITLEBAR_OVERFLOW =>
        {
            IconName::ChevronDown.into()
        }
        id if *id == ui_id::TITLEBAR_REGION_LEFT => KubiqIcon::TitlebarPanelLeft.into(),
        id if *id == ui_id::TITLEBAR_REGION_BOTTOM => KubiqIcon::TitlebarPanelBottom.into(),
        id if *id == ui_id::TITLEBAR_REGION_RIGHT => KubiqIcon::TitlebarPanelRight.into(),
        id if *id == ui_id::TITLEBAR_NEW_AGENT => IconName::Bot.into(),
        id if *id == ui_id::TITLEBAR_NEW_TERMINAL => IconName::SquareTerminal.into(),
        id if *id == ui_id::TITLEBAR_SEARCH => KubiqIcon::TitlebarSearch.into(),
        id if *id == ui_id::TITLEBAR_NOTIFICATIONS => KubiqIcon::TitlebarNotifications.into(),
        id if *id == ui_id::TITLEBAR_FEEDBACK => KubiqIcon::BoardComment.into(),
        id if *id == ui_id::TITLEBAR_HELP => KubiqIcon::TitlebarHelp.into(),
        id if *id == ui_id::TITLEBAR_POINT_AT => KubiqIcon::TitlebarPointAt.into(),
        id if *id == ui_id::TITLEBAR_TOOLS => KubiqIcon::TitlebarTools.into(),
        id if *id == ui_id::TITLEBAR_SETTINGS => KubiqIcon::TitlebarSettings.into(),
        id if *id == ui_id::TITLEBAR_ABOUT => KubiqIcon::TitlebarAbout.into(),
        id if *id == ui_id::TITLEBAR_THEME => {
            if dark {
                KubiqIcon::TitlebarThemeLight.into()
            } else {
                KubiqIcon::TitlebarThemeDark.into()
            }
        }
        _ => return None,
    };
    Some(icon)
}

/// The green "something is live" dot on a titlebar button's top-right corner: a slow pulse, a hint
/// at the edge of vision rather than an alert. The button it sits on is `relative`. Shared with
/// contributed titlebar items (`ext::titlebar`).
pub fn live_dot(id: &'static str) -> impl IntoElement {
    div()
        .absolute()
        .top(px(6.))
        .right(px(6.))
        .size(px(7.))
        .rounded_full()
        .bg(theme::success())
        .with_animation(
            id,
            pulse_animation(Duration::from_millis(2_000)).with_easing(pulsating_between(0.3, 1.0)),
            |this, delta| this.opacity(delta),
        )
}

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> impl IntoElement {
    div()
        .h(px(theme::titlebar_height()))
        .pr_1()
        .flex()
        .flex_none()
        .items_center()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .ui_id(ui_id::TITLEBAR)
        // The window's letter sits before the picker rather than inside it: one says which
        // window, the other which project. Both return an opaque `impl IntoElement` from
        // `ui::project_menu` (out of this change's scope), so a thin wrapper — matching the
        // row's own flex settings — is what carries the `TITLEBAR_PROJECT` name; `.ui_id()`
        // cannot be chained on an opaque type from outside the module that names it.
        .child(
            div()
                .h_full()
                .flex()
                .flex_none()
                .items_center()
                .ui_id(ui_id::TITLEBAR_PROJECT)
                .children(project_menu::window_badge(app, cx))
                .child(project_menu::render(app, window, cx)),
        )
        // The two strips and the field between them all give way when the window is narrow. What
        // a strip has no room for moves into its More panel (`kit::ToolStrip`), so the two strips
        // never run into the field or each other.
        .child(project_strip(app, window, cx))
        .child(div().flex_1().min_w(px(0.)))
        .child(command_field(app, window, cx))
        .child(div().flex_1().min_w(px(0.)))
        .child(app_strip(app, cx))
}

/// The left strip: what belongs to the project on screen. Settings, its web link, its tools, a
/// rule, add a project, a rule, remote hosts, an edition's items, a rule, then back and forward.
fn project_strip(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> ToolStrip {
    // A pane runs in a project's folder, so with none open there is nothing a new one could be
    // started in and the action is not offered.
    let has_project = app.project(cx).is_some();
    // A temporary project (dropped in from outside the catalogue) offers "keep" rather than
    // settings — there is nothing to rename or recolour yet, only a decision to make it real.
    let temporary = app
        .project_snapshot(cx)
        .is_some_and(|snapshot| snapshot.record.temporary);
    let mut items = Vec::new();

    if has_project {
        let (icon, label) = if temporary {
            (IconName::Plus, "Keep this project")
        } else {
            (IconName::EllipsisVertical, "Project settings")
        };
        items.push(StripItem::button(
            "project-settings",
            icon,
            label,
            app.workbench.project_settings.is_some(),
            cx.listener(|this, _, _, cx| this.open_edit_project(cx)),
        ));
    }
    items.extend(repo_link(app, cx));
    // The project's runnable tools, beside its settings and its web link because that is what
    // they are: a property of the project rather than of a terminal. The triangle runs the first
    // tool the project offers; the chevron says what else there is. Both need a folder to run
    // in, the same reason the new-pane control does.
    if has_project {
        let first = app
            .workbench
            .run_tool_rows()
            .first()
            .map(|&at| app.workbench.tools[at].tool.name.clone());
        let tip: gpui::SharedString = match &first {
            Some(name) => format!("Run {name}").into(),
            None => "No tools for this project".into(),
        };
        items.push(
            StripItem::button(
                "run-tool",
                IconName::Play,
                tip,
                false,
                cx.listener(|this, _, _, cx| this.run_first_tool(cx)),
            )
            .menu(
                "run-tool-menu",
                "Run a tool",
                app.workbench.open_menu == Some(MenuId::RunTool),
                cx.listener(|this, event: &ClickEvent, window, cx| {
                    let at = (f32::from(event.position().x), f32::from(event.position().y));
                    this.open_run_tool_menu(at, window, cx);
                }),
            ),
        );
    }
    items.push(StripItem::rule());
    // Add a project and its chevron, one split button: the chevron offers the same three ways in
    // the project picker's foot does — add, clone, remote — reached without opening the picker
    // first.
    items.push(
        StripItem::button(
            "new-project",
            IconName::Plus,
            "Add a project",
            false,
            cx.listener(|this, _, window, cx| this.choose_folder(None, window, cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_NEW_PROJECT))
        .menu(
            "new-project-menu",
            "Open a project",
            app.workbench.open_menu == Some(MenuId::NewProject),
            cx.listener(|this, event: &ClickEvent, _, cx| {
                let at = (f32::from(event.position().x), f32::from(event.position().y));
                this.open_new_project_menu(at, cx);
            }),
        )
        .decorate_menu(|chevron| chevron.ui_id(ui_id::TITLEBAR_NEW_PROJECT_MENU)),
    );
    // Remote hosts: connect, and the chevron for the host manager and a second edition's remote
    // targets. Experimental, like every way in to a remote.
    if app.drone_modes_reachable() && !crate::IN_PAGE {
        let serving = app.workbench.drone_modes.any_serving();
        items.push(StripItem::rule());
        items.push(
            StripItem::button(
                "remote-connect",
                KubiqIcon::HostRemote,
                "Connect to a remote host",
                false,
                cx.listener(|this, _, window, cx| this.open_remote_connect(window, cx)),
            )
            // A drone mode is serving: a slow green pulse, a hint at the edge of vision rather
            // than an alert.
            .decorate(move |button| {
                button
                    .relative()
                    .when(serving, |this| this.child(live_dot("drone-serving-pulse")))
            })
            .menu(
                "remote-menu",
                "Remote hosts",
                app.workbench.open_menu == Some(MenuId::Remote),
                cx.listener(|this, event: &ClickEvent, _, cx| {
                    let at = (f32::from(event.position().x), f32::from(event.position().y));
                    this.open_remote_menu(at, cx);
                }),
            ),
        );
    }
    // What an edition contributes (`ext::titlebar`), each behind its own rule. In the More panel
    // each moves whole, because the base cannot name what it is.
    for (ix, item) in crate::ext::titlebar::items().iter().enumerate() {
        if let Some(element) = (item.render)(app, window, cx) {
            items.push(StripItem::rule());
            items.push(StripItem::element(format!("ext-{ix}"), 30., element));
        }
    }
    // Back and forward belong to the project they walk, so they sit beside it rather than beside
    // the field.
    items.push(StripItem::rule());
    let back = nav_label(app, true, cx);
    let forward = nav_label(app, false, cx);
    items.push(
        StripItem::element(
            "nav-back",
            30.,
            nav_control(
                "nav-back",
                IconName::ChevronLeft,
                back.clone(),
                ui_id::TITLEBAR_NAV_BACK,
                cx.listener(|this, _, window, cx| this.back(&NavBack, window, cx)),
            ),
        )
        .rows(vec![
            StripRow::new("Back")
                .icon(IconName::ChevronLeft)
                .enabled(back.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.back(&NavBack, window, cx))),
        ]),
    );
    items.push(
        StripItem::element(
            "nav-forward",
            30.,
            nav_control(
                "nav-forward",
                IconName::ChevronRight,
                forward.clone(),
                ui_id::TITLEBAR_NAV_FORWARD,
                cx.listener(|this, _, window, cx| this.forward(&NavForward, window, cx)),
            ),
        )
        .rows(vec![
            StripRow::new("Forward")
                .icon(IconName::ChevronRight)
                .enabled(forward.is_some())
                .on_click(cx.listener(|this, _, window, cx| this.forward(&NavForward, window, cx))),
        ]),
    );

    ToolStrip::new("titlebar-project")
        .flush()
        .gap(0.)
        .items(items)
}

/// The right strip: the application's controls. Settings stands last, pinned, with the More
/// chevron flush against it. The chevron holds the commands reached occasionally
/// (`ui::menus::overflow`) and, when the window is narrow, every control the strip has no room
/// for.
fn app_strip(app: &AppState, cx: &mut Context<AppState>) -> ToolStrip {
    // The three switches report the dock's own regions rather than a flag beside it: a region the
    // user collapsed by dragging its last panel out has to read as closed here too.
    let (left, bottom, right) = app.regions_open(cx);
    let has_project = app.project(cx).is_some();
    let view = cx.entity();
    let mut items = Vec::new();

    // All three switches, in every mode. Every mode now has side panels of its own — the IDE's
    // explorer and chat, Git's refs and changes, KB's documents, the board's task, the agents
    // list, Teams' chat — and a mode that happens to have nothing in a region still opens it onto
    // that region's own furniture.
    for (id, icon, tip, open, region, mark) in [
        (
            "toggle-left",
            KubiqIcon::TitlebarPanelLeft,
            "Toggle left panel",
            left,
            crate::state::Region::Left,
            ui_id::TITLEBAR_REGION_LEFT,
        ),
        (
            "toggle-bottom",
            KubiqIcon::TitlebarPanelBottom,
            "Toggle bottom panel",
            bottom,
            crate::state::Region::Bottom,
            ui_id::TITLEBAR_REGION_BOTTOM,
        ),
        (
            "toggle-right",
            KubiqIcon::TitlebarPanelRight,
            "Toggle right panel",
            right,
            crate::state::Region::Right,
            ui_id::TITLEBAR_REGION_RIGHT,
        ),
    ] {
        items.push(
            StripItem::button(
                id,
                icon,
                tip,
                open,
                cx.listener(move |this, _, window, cx| this.toggle_region(region, window, cx)),
            )
            .decorate(move |button| button.ui_id(mark)),
        );
    }
    items.push(StripItem::rule());
    // The two shortcuts a project offers: a fresh conversation and a fresh shell. Both need a
    // folder to run in, the same reason the new-pane control does.
    if has_project {
        // New agent and its chevron are one split button: no gap between them, and the chevron is
        // half the width of a control so the pair reads as one thing with a second, smaller way
        // in rather than as two buttons (`T-266`).
        items.push(
            StripItem::button(
                "new-agent",
                IconName::Bot,
                "New agent",
                false,
                cx.listener(|this, _, window, cx| this.open_new_agent_direct(window, cx)),
            )
            .decorate(|button| button.ui_id(ui_id::TITLEBAR_NEW_AGENT))
            .menu(
                "hidden-agents-menu",
                "Agents not on screen",
                app.workbench.open_menu == Some(MenuId::HiddenAgents),
                cx.listener(|this, event: &ClickEvent, _, cx| {
                    let at = (f32::from(event.position().x), f32::from(event.position().y));
                    this.open_hidden_agents_menu(at, cx);
                }),
            )
            .decorate_menu(|chevron| chevron.ui_id(ui_id::TITLEBAR_HIDDEN_AGENTS)),
        );
        // The terminal and its own chevron, the same pair: the button runs the default shell, the
        // chevron says what else this machine can run here.
        items.push(
            StripItem::button(
                "new-terminal",
                IconName::SquareTerminal,
                "New terminal",
                false,
                cx.listener(|this, _, window, cx| this.new_terminal(window, cx)),
            )
            .decorate(|button| button.ui_id(ui_id::TITLEBAR_NEW_TERMINAL))
            .menu(
                "new-terminal-menu",
                "Run in a new pane",
                app.workbench.open_menu == Some(MenuId::NewPane),
                cx.listener(|this, event: &ClickEvent, _, cx| {
                    let at = (f32::from(event.position().x), f32::from(event.position().y));
                    this.open_new_pane_menu(at, cx);
                }),
            )
            .decorate_menu(|chevron| chevron.ui_id(ui_id::TITLEBAR_NEW_TERMINAL_MENU)),
        );
    }
    items.push(
        StripItem::button(
            "search",
            KubiqIcon::TitlebarSearch,
            "Search",
            false,
            cx.listener(|this, _, window, cx| this.reveal_search(window, cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_SEARCH)),
    );
    let unread = app.notifications.wire.unread();
    items.push(StripItem::element("bell", 30., bell(app, cx)).rows(vec![
            StripRow::new(if unread > 0 {
                format!("Notifications ({unread})")
            } else {
                "Notifications".to_string()
            })
            .icon(KubiqIcon::TitlebarNotifications)
            .active(app.notifications.open)
            .on_click(cx.listener(|this, _, window, cx| this.toggle_notifications(window, cx))),
        ]));
    // The balloon: say something about Kubiq itself. Beside the bell because both are about the
    // application rather than about the project — and always offered, even in a build with no
    // destination, where the modal is what says so.
    items.push(
        StripItem::button(
            "feedback",
            KubiqIcon::BoardComment,
            "Send feedback",
            app.workbench.feedback.is_some(),
            cx.listener(|this, _, window, cx| this.open_feedback(window, cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_FEEDBACK)),
    );
    // Help: the same panel F1 and the More panel's row open, on the page for whatever the window
    // is showing. **Never disabled and never hidden** — a build with no content still opens it,
    // on the page that says how to build some. In the More panel it is the overflow menu's own
    // row, drawn once.
    if !crate::IN_PAGE {
        items.push(
            StripItem::button(
                "help",
                KubiqIcon::TitlebarHelp,
                "Help",
                false,
                cx.listener(|this, _, window, cx| this.reveal_help(window, cx)),
            )
            .decorate(|button| button.ui_id(ui_id::TITLEBAR_HELP)),
        );
    }
    // Click for instant help: the same question Help asks the other way round — Help opens the
    // page for where you are standing, this waits for you to point. Beside it for that reason,
    // and always offered, like Help itself. A toggle: while the mode is up its overlay takes the
    // click on this button and turns it off (`ui::help_target`), so this listener only ever sees
    // the mode down.
    if !crate::IN_PAGE {
        items.push(
            StripItem::button(
                "point-at",
                KubiqIcon::TitlebarPointAt,
                INSTANT_HELP_TIP,
                app.workbench.help_target.is_some(),
                cx.listener(|this, _, _, cx| this.toggle_help_target(cx)),
            )
            .label("Click for instant help")
            .decorate(|button| button.ui_id(ui_id::TITLEBAR_POINT_AT)),
        );
    }
    // Tools: encoders, decoders, converters and a diff, in a dialog laid out like settings.
    items.push(
        StripItem::button(
            "devtools",
            KubiqIcon::TitlebarTools,
            "Tools",
            app.workbench.devtools.is_some(),
            cx.listener(|this, _, window, cx| this.toggle_devtools(window, cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_TOOLS)),
    );
    items.push(
        StripItem::button(
            "theme",
            if app.workbench.theme_id.mode() == crate::theme::Mode::Dark {
                KubiqIcon::TitlebarThemeLight
            } else {
                KubiqIcon::TitlebarThemeDark
            },
            "Switch theme",
            false,
            cx.listener(|this, _, _, cx| this.toggle_theme(cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_THEME)),
    );
    // About: the mark, the version and the updater in one modal, with every release channel and
    // the open-source packages this build is made of.
    items.push(
        StripItem::button(
            "about",
            KubiqIcon::TitlebarAbout,
            "About Kubiq",
            app.workbench.about.is_some(),
            cx.listener(|this, _, _, cx| this.open_about(cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_ABOUT)),
    );
    // Settings and the More chevron, one split button: settings is reached often enough to stand
    // on the strip whatever its width, and the chevron holds the rest.
    items.push(
        StripItem::button(
            "settings",
            KubiqIcon::TitlebarSettings,
            "Settings",
            app.workbench.settings.open,
            cx.listener(|this, _, _, cx| this.toggle_settings(cx)),
        )
        .decorate(|button| button.ui_id(ui_id::TITLEBAR_SETTINGS))
        .pin(),
    );

    // The overflow menu's rows (`ui::menus::overflow`, through the `ext::menu` container), as the
    // panel's tail: always there, after whatever the strip had no room for.
    let tail = menus::entries(ids::MENU_OVERFLOW, app, cx)
        .into_iter()
        .map(|entry| strip_row(&view, entry))
        .collect();
    let open = (app.workbench.open_menu == Some(MenuId::Overflow))
        .then_some(app.workbench.overflow_menu)
        .flatten();

    ToolStrip::new("titlebar-app")
        .end()
        .flush()
        .gap(1.)
        .more_as_chevron()
        .items(items)
        .tail(tail)
        .open_state(
            open,
            {
                let view = view.clone();
                move |at, _: &mut Window, cx: &mut App| {
                    view.update(cx, |this, cx| this.open_overflow_menu(at, cx));
                }
            },
            crate::ui::handler(&view, |this, _, cx| this.dismiss_overflow_menu(cx)),
        )
        .decorate(|strip| strip.ui_id(ui_id::TITLEBAR_ACTIONS))
        .decorate_more(|chevron| chevron.ui_id(ui_id::TITLEBAR_OVERFLOW))
}

/// One bar-menu entry as a row of a strip's More panel. The row's action is the entry's own.
fn strip_row(view: &gpui::Entity<AppState>, entry: menus::MenuEntry) -> StripRow {
    if entry.separator {
        return StripRow::separator();
    }
    let mut row = StripRow::new(entry.label.clone()).enabled(entry.enabled);
    if let Some(icon) = entry.icon.clone() {
        row = row.icon(icon);
    }
    if let Some(action) = entry.action.clone() {
        let view = view.clone();
        row = row.on_click(move |_, window, cx| {
            view.update(cx, |this, cx| action(this, window, cx));
        });
    }
    row
}

/// The middle of the titlebar: one field for finding a file and for running a command.
fn command_field(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> impl IntoElement {
    let focused = app
        .command_input
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    let bar = field(theme::border(), focused)
        .w(px(420.))
        .min_w(px(160.))
        .flex_shrink(1.)
        .h_full()
        .px_2()
        .gap_2()
        .child(
            Icon::new(KubiqIcon::TitlebarSearch)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .child(Input::new(&app.command_input).appearance(false)),
        )
        .child(
            mono("\u{2318}K", theme::text_faint())
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro)),
        )
        .ui_id(ui_id::TITLEBAR_COMMAND);
    // The navigator hangs off the field it is typed into: its key context and its handlers go on
    // this div, because the keyboard is in the input inside it.
    navigator::attach(bar, app, cx)
}

/// What the press in one direction would land on, named the way the user reads places: a path
/// where there is one, and the project's name in front of it when it is not the one on screen.
fn nav_label(app: &AppState, back: bool, cx: &App) -> Option<String> {
    let dest = app.nav.peek(back)?;
    let label = dest.label();
    if Some(dest.project) == app.project(cx) {
        return Some(label);
    }
    let name = crate::state::WindowRegistry::read(cx)
        .project(dest.project)
        .map(|snapshot| snapshot.record.name.clone())?;
    Some(format!("{name} · {label}"))
}

/// Back and forward, flush in the row like every other piece of chrome.
///
/// Its own helper rather than [`icon_button`] because these two are the only controls with
/// nowhere to go: with no target they are drawn faint and answer neither the pointer nor a click.
fn nav_control(
    id: &'static str,
    icon: IconName,
    target: Option<String>,
    ui_id: UiId,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let live = target.is_some();
    div()
        .id(id)
        .ui_id(ui_id)
        .w(px(30.))
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).with_size(Size::Small).text_color(if live {
            theme::text_muted()
        } else {
            theme::text_faint()
        }))
        .when_some(target, |this, label| {
            this.cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(on_click)
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
                })
        })
}

/// The bell, its unread badge, and the flash that says something just arrived.
///
/// Its own helper rather than a bare [`icon_button`] for the reason [`nav_control`] is one: this
/// control carries two things the kit's square button has no room for — a count over the glyph,
/// and a tint that alternates while the bell is flashing. The glyph itself is the kit's, the
/// button's rhythm is the row's 30px, and the badge is drawn over it rather than beside it so the
/// strip's spacing does not shift when a count appears.
fn bell(app: &AppState, cx: &mut Context<AppState>) -> impl IntoElement {
    let state = &app.notifications;
    let unread = state.wire.unread();
    // The flash is the level's colour, on the beat the blink is on. Off the beat, and at rest,
    // the bell reads as any other control in the row.
    let flashing = state.flash_on.then_some(state.flash_level).flatten();
    let tint = flashing.map(|level| match level {
        Level::Info => theme::info(),
        Level::Warning => theme::warning(),
        Level::Error => theme::danger(),
    });
    // A flashing bell that carries a link goes there instead of opening the list, so the tooltip
    // says where rather than repeating the name of a control the user is already looking at.
    let tip: gpui::SharedString = match state
        .flash_until
        .is_some()
        .then_some(state.flash_link.as_ref())
        .flatten()
    {
        Some(link) => format!("Notifications — go to {}", link_label(link)).into(),
        None => "Notifications".into(),
    };

    div()
        .relative()
        .flex()
        .flex_none()
        .h_full()
        .ui_id(ui_id::TITLEBAR_NOTIFICATIONS)
        .child(
            icon_button(
                "bell",
                KubiqIcon::TitlebarNotifications,
                tip.clone(),
                state.open,
                cx.listener(|this, _, window, cx| this.toggle_notifications(window, cx)),
            )
            .h_full()
            .when_some(tint, |this, colour| {
                this.child(
                    div()
                        .absolute()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_full()
                        .child(
                            Icon::new(KubiqIcon::TitlebarNotifications)
                                .with_size(Size::Small)
                                .text_color(colour),
                        ),
                )
            }),
        )
        .when(unread > 0, |this| {
            // Past ninety-nine the number has stopped being information; that there are many is.
            let count = if unread > 99 {
                "99+".to_string()
            } else {
                unread.to_string()
            };
            this.child(
                div()
                    .absolute()
                    .top(px(3.))
                    .right(px(1.))
                    .px(px(3.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme::danger_soft())
                    .child(badge(&count, theme::danger())),
            )
        })
}

/// Where a link goes, in the few words a tooltip has room for. The ids name things this row
/// cannot resolve without the catalogue in front of it, so each says what kind of place it is.
fn link_label(link: &KubiqLink) -> &'static str {
    match link {
        KubiqLink::Pane(_) => "the pane",
        KubiqLink::Project(_) => "the project",
        KubiqLink::Agent(_) => "the conversation",
        KubiqLink::File { .. } => "the file",
        KubiqLink::Url(_) => "the page",
    }
}

/// The repository's page on its provider, when the project's default remote names one.
///
/// Nothing is drawn for a project that is not a repository, has no remote, or has a remote no
/// browser could open — a local path, or a host this does not know the page shape of.
fn repo_link(app: &AppState, cx: &App) -> Option<StripItem> {
    let overview = app.open_project(cx)?.git.as_ref()?;
    let remote = overview.remotes.iter().find(|remote| remote.is_default)?;
    let url = kubiq_proto::git::web_url(&remote.url)?;
    let label: gpui::SharedString = format!("Open {url}").into();
    Some(
        StripItem::button(
            "repo-link",
            KubiqIcon::TitlebarBrowser,
            label,
            false,
            move |_, _, cx| cx.open_url(&url),
        )
        .label("Open the repository page"),
    )
}
