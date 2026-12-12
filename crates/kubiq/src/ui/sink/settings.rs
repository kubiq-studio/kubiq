//! Application settings, composed from the kit: a nav, setting rows, and a harness accordion.
//!
//! **Nothing here is a new primitive.** The page is how those primitives sit together as a
//! settings screen — the shared nav-and-body split with its pinned search and group labels, a
//! pinned section bar, a record list, a heading plus a column of label/control rows, radio cards,
//! and harnesses that open with `slab` the way every other surface does. The values are fixtures
//! on [`crate::state::sink::SettingsDemo`]; a control that cannot hold a value is not being
//! tested.

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::{Input, Textarea};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use crate::state::sink::{
    AUTH_CHOICES, DENSITY_CHOICES, HARNESS_FIXTURES, MODE_CHOICES, MODEL_CHOICES, PERMISSIONS,
    SettingsMenu, SettingsNav, THEME_CHOICES, THINKING_CHOICES, WORKTREE_FIXTURES, WorktreePage,
};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    ListHeader, NavGroup, Picker, PickerStyle, RowAction, banner, card, check_box, choice_pill,
    column, detail_footer, detail_page, discard_confirm, draft_footer, form_group, form_page,
    ghost_button, heading, icon_button, label_block, list_row_with, meter, mono, nav_item, pill,
    primary_button, record_list, requires_record, row_action, section_bar, section_page,
    setting_row, setting_row_status, settings_search, settings_split, slab, state_chip, status_dot,
    status_line, stepper,
};
use crate::ui::sink::style::{framed_active, input_on, textarea_on};
use crate::ui::{handler, indexed};

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    // A drill-in page drawn below registers its Back for this window.
    crate::ui::kit::clear_detail_back(window);
    // The page draws the settings body as a dialog of the window's height would.
    theme::set_detail_height(Some(theme::dialog_detail_height(
        f32::from(window.viewport_size().height),
        0.,
    )));
    div()
        .id("sink-settings")
        .flex()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(settings_split(
            "sink-settings",
            Some(settings_search(&app.sink_search, window, cx)),
            nav(app, cx),
            body(app, window, cx),
            window,
        ))
        .into_any_element()
}

/// Two labelled groups. Keyboard is drawn disabled, with its reason on hover.
fn nav(app: &AppState, cx: &mut Context<AppState>) -> Vec<NavGroup> {
    let query = app.sink_search.read(cx).value().to_lowercase();
    let current = app.sink.settings.nav;
    let groups: [(&str, &[SettingsNav]); 2] = [
        (
            "Workbench",
            &[
                SettingsNav::Appearance,
                SettingsNav::Harnesses,
                SettingsNav::AgentDefaults,
            ],
        ),
        (
            "System",
            &[
                SettingsNav::Sessions,
                SettingsNav::Keyboard,
                SettingsNav::Privacy,
            ],
        ),
    ];
    groups
        .into_iter()
        .filter_map(|(label, items)| {
            let listed: Vec<SettingsNav> = items
                .iter()
                .copied()
                .filter(|item| query.is_empty() || item.label().to_lowercase().contains(&query))
                .collect();
            if listed.is_empty() {
                return None;
            }
            let selected = listed.iter().position(|item| *item == current);
            let rows = listed
                .into_iter()
                .map(|item| {
                    nav_item(
                        ElementId::Name(format!("sink-settings-nav-{}", item.label()).into()),
                        nav_icon(item),
                        item.label(),
                        item == current,
                        item != SettingsNav::Keyboard,
                        cx.listener(move |this, _, _, cx| this.set_sink_settings_nav(item, cx)),
                    )
                    .disabled_reason("Bindings are edited in the keymap file.")
                    .into_any_element()
                })
                .collect();
            Some(NavGroup::new(rows).label(label).selected(selected))
        })
        .collect()
}

fn nav_icon(item: SettingsNav) -> IconName {
    match item {
        SettingsNav::Appearance => IconName::Palette,
        SettingsNav::Harnesses => IconName::Asterisk,
        SettingsNav::AgentDefaults => IconName::Cpu,
        SettingsNav::Sessions => IconName::Folder,
        SettingsNav::Keyboard => IconName::Menu,
        SettingsNav::Privacy => IconName::Inspector,
    }
}

fn body(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    match app.sink.settings.nav {
        SettingsNav::Appearance => appearance(app, cx),
        SettingsNav::Harnesses => harnesses(app, window, cx),
        SettingsNav::AgentDefaults => defaults(app, cx),
        SettingsNav::Sessions => sessions(app, cx),
        SettingsNav::Keyboard => keyboard(),
        SettingsNav::Privacy => privacy(app, cx),
    }
}

/// A section's banner, from its own entry in [`crate::state::sink::SettingsDemo::notices`].
fn notice(app: &AppState, nav: SettingsNav, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let notice = app.sink.settings.notices.get(&nav)?;
    Some(banner(
        &format!("sink-settings-notice-{}", nav as usize),
        notice.kind,
        &notice.text,
        Some(Box::new(cx.listener(move |this, _, _, cx| {
            this.dismiss_sink_settings_notice(nav, cx)
        }))),
    ))
}

fn appearance(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.sink.settings;

    let theme_pills: Vec<AnyElement> = THEME_CHOICES
        .iter()
        .enumerate()
        .map(|(index, label)| {
            choice_pill(
                ElementId::Name(format!("sink-settings-theme-{index}").into()),
                *label,
                settings.theme == index,
                cx.listener(move |this, _, _, cx| this.set_sink_settings_theme(index, cx)),
            )
            .into_any_element()
        })
        .collect();

    let density_pills: Vec<AnyElement> = DENSITY_CHOICES
        .iter()
        .enumerate()
        .map(|(index, label)| {
            choice_pill(
                ElementId::Name(format!("sink-settings-density-{index}").into()),
                *label,
                settings.density == index,
                cx.listener(move |this, _, _, cx| this.set_sink_settings_density(index, cx)),
            )
            .into_any_element()
        })
        .collect();

    column(vec![
        heading(
            "Appearance",
            "How the workbench looks. These apply to every project on this machine.",
        ),
        setting_row(
            "Theme",
            "Kubiq follows the operating system unless you pin a theme here.",
            div()
                .flex()
                .gap_1()
                .children(theme_pills)
                .into_any_element(),
        ),
        setting_row(
            "Accent follows the project",
            "Each project keeps its own color. The title chip, active rails and focus rings take it.",
            check_box(
                "sink-settings-accent",
                settings.accent_follows,
                cx.listener(|this, _, _, cx| this.toggle_sink_accent_follows(cx)),
            )
            .into_any_element(),
        ),
        setting_row(
            "Interface density",
            "Compact tightens the explorer, tabs and lists by about a fifth.",
            div()
                .flex()
                .gap_1()
                .children(density_pills)
                .into_any_element(),
        ),
        setting_row(
            "Editor font size",
            "Applies to the editor and both terminal panes.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(stepper(
                    "sink-settings-font",
                    format!("{}", settings.font_size),
                    cx.listener(|this, _, _, cx| this.nudge_sink_font(-1, cx)),
                    cx.listener(|this, _, _, cx| this.nudge_sink_font(1, cx)),
                ))
                .child(
                    mono("px", theme::text_faint())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .into_any_element(),
        ),
        setting_row(
            "Reduce motion",
            "Stops the state pulses and graph transitions. Follows the OS setting by default.",
            check_box(
                "sink-settings-motion",
                settings.reduce_motion,
                cx.listener(|this, _, _, cx| this.toggle_sink_reduce_motion(cx)),
            )
            .into_any_element(),
        ),
    ])
}

fn harnesses(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.sink.settings;
    let enabled = settings.enabled_count();

    let cards: Vec<AnyElement> = HARNESS_FIXTURES
        .iter()
        .enumerate()
        .map(|(index, fixture)| harness_card(app, index, fixture, window, cx))
        .collect();

    let mut rows: Vec<AnyElement> = notice(app, SettingsNav::Harnesses, cx)
        .into_iter()
        .collect();
    rows.push(
        mono(
            format!(
                "{} registered · {} enabled",
                HARNESS_FIXTURES.len(),
                enabled
            ),
            theme::text_faint(),
        )
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .into_any_element(),
    );
    rows.push(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(cards)
            .into_any_element(),
    );
    section_page(
        "sink-settings-harnesses",
        section_bar(
            "sink-settings-harnesses",
            "Harnesses",
            Some(HARNESS_FIXTURES.len()),
            None,
            None,
            Some(
                primary_button(
                    "sink-settings-add-harness",
                    Some(IconName::Plus),
                    "Add harness",
                    |_, _, _| {},
                )
                .into_any_element(),
            ),
        ),
        rows,
    )
}

fn harness_card(
    app: &AppState,
    index: usize,
    fixture: &crate::state::sink::HarnessFixture,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let settings = &app.sink.settings;
    let open = settings.open_harness == Some(index);
    let on = settings.harness_on[index];
    let edge = if fixture.connected {
        theme::success()
    } else {
        theme::border()
    };

    let mut body = slab(edge).id(ElementId::Name(format!("sink-harness-{index}").into()));

    let header = div()
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .id(ElementId::Name(format!("sink-harness-head-{index}").into()))
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .gap_2()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme::text_faint()),
                )
                .child(
                    div()
                        .size(px(22.))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .bg(theme::surface_raised())
                        .child(
                            Icon::new(IconName::Asterisk)
                                .with_size(Size::XSmall)
                                .text_color(theme::accent()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(theme::font(Family::Chrome, Role::Body))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .child(SharedString::from(fixture.name)),
                        )
                        .child(
                            mono(
                                format!(
                                    "{} · {} · {} · {}",
                                    fixture.kind, fixture.auth, fixture.account, fixture.model
                                ),
                                theme::text_faint(),
                            )
                            .text_size(theme::font(Family::Chrome, Role::Meta)),
                        ),
                )
                .on_click(
                    cx.listener(move |this, _, _, cx| this.toggle_sink_harness_open(index, cx)),
                ),
        )
        .when(fixture.connected, |this| {
            this.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(status_dot(theme::success(), theme::success_soft()))
                    .child(
                        mono("connected", theme::success())
                            .text_size(theme::font(Family::Chrome, Role::Meta)),
                    ),
            )
        })
        .child(check_box(
            ElementId::Name(format!("sink-harness-on-{index}").into()),
            on,
            cx.listener(move |this, _, _, cx| this.toggle_sink_harness(index, cx)),
        ));

    body = body.child(header);
    if open {
        body = body.child(harness_form(app, window, cx));
    }
    body.into_any_element()
}

fn harness_form(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.sink.settings;
    let view = cx.entity();
    let open_menu = app.workbench.open_menu == Some(MenuId::SinkSettings);

    div()
        .flex()
        .flex_col()
        .px_3()
        .pb_3()
        .child(form_row(
            "Display name",
            "How this harness appears in agent pickers.",
            framed_active(
                theme::border(),
                input_on(&app.sink_harness_name, window, cx),
            )
            .w(px(240.))
            .h(px(30.))
            .items_center()
            .child(Input::new(&app.sink_harness_name).appearance(false))
            .into_any_element(),
        ))
        .child(form_row(
            "Executable",
            "Absolute path. Kubiq never uses your shell PATH.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    framed_active(
                        theme::border(),
                        input_on(&app.sink_harness_exec, window, cx),
                    )
                    .w(px(240.))
                    .h(px(30.))
                    .items_center()
                    .child(Input::new(&app.sink_harness_exec).appearance(false)),
                )
                .child(ghost_button(
                    "sink-harness-browse",
                    None,
                    "Browse\u{2026}",
                    |_, _, _| {},
                ))
                .into_any_element(),
        ))
        .child(form_row(
            "Authentication",
            "Two entries of the same tool may use different accounts.",
            Picker::new("sink-harness-auth", AUTH_CHOICES[settings.auth])
                .items(AUTH_CHOICES)
                .selected(settings.auth)
                .style(PickerStyle::Chip)
                .open(open_menu && settings.menu == Some(SettingsMenu::Auth))
                .on_toggle(handler(&view, |this, _, cx| {
                    this.open_sink_settings_menu(SettingsMenu::Auth, cx)
                }))
                .on_pick(indexed(&view, |this, index, _, cx| {
                    this.pick_sink_settings_menu(index, cx)
                }))
                .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
                .into_any_element(),
        ))
        .child(form_row(
            "Account",
            "Signed in through the provider. Re-run the flow to switch account.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    mono(HARNESS_FIXTURES[0].account, theme::text())
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                )
                .child(ghost_button(
                    "sink-harness-reauth",
                    None,
                    "Re-authenticate",
                    |_, _, _| {},
                ))
                .into_any_element(),
        ))
        .child(form_row(
            "Default model",
            "Agents start here. Each chat can change it.",
            Picker::new("sink-harness-model", MODEL_CHOICES[settings.model])
                .items(MODEL_CHOICES)
                .selected(settings.model)
                .style(PickerStyle::Chip)
                .open(open_menu && settings.menu == Some(SettingsMenu::Model))
                .on_toggle(handler(&view, |this, _, cx| {
                    this.open_sink_settings_menu(SettingsMenu::Model, cx)
                }))
                .on_pick(indexed(&view, |this, index, _, cx| {
                    this.pick_sink_settings_menu(index, cx)
                }))
                .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
                .into_any_element(),
        ))
        .child(form_row(
            "Default thinking & mode",
            "Starting budget and permissions for new agents.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Picker::new("sink-harness-thinking", THINKING_CHOICES[settings.thinking])
                        .items(THINKING_CHOICES)
                        .selected(settings.thinking)
                        .style(PickerStyle::Chip)
                        .open(open_menu && settings.menu == Some(SettingsMenu::Thinking))
                        .on_toggle(handler(&view, |this, _, cx| {
                            this.open_sink_settings_menu(SettingsMenu::Thinking, cx)
                        }))
                        .on_pick(indexed(&view, |this, index, _, cx| {
                            this.pick_sink_settings_menu(index, cx)
                        }))
                        .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx))),
                )
                .child(
                    Picker::new("sink-harness-mode", MODE_CHOICES[settings.mode])
                        .items(MODE_CHOICES)
                        .selected(settings.mode)
                        .style(PickerStyle::Chip)
                        .open(open_menu && settings.menu == Some(SettingsMenu::Mode))
                        .on_toggle(handler(&view, |this, _, cx| {
                            this.open_sink_settings_menu(SettingsMenu::Mode, cx)
                        }))
                        .on_pick(indexed(&view, |this, index, _, cx| {
                            this.pick_sink_settings_menu(index, cx)
                        }))
                        .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx))),
                )
                .into_any_element(),
        ))
        .child(
            div()
                .py_3()
                .flex()
                .flex_col()
                .gap_1p5()
                .border_t_1()
                .border_color(theme::border())
                .child(label_block(
                    "Initial prompt",
                    "Prepended to every agent on this harness, before the task. Keep it about \
                     house rules, not about one task.",
                ))
                .child(
                    framed_active(
                        theme::border(),
                        textarea_on(&app.sink_harness_prompt, window, cx),
                    )
                    .p_2()
                    .child(
                        Textarea::new(&app.sink_harness_prompt)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .text_size(theme::font(Family::Chrome, Role::Body)),
                    ),
                ),
        )
        .child(form_row(
            "Environment",
            "Extra variables for the process. Press Enter to add.",
            env_chips(app, window, cx),
        ))
        .into_any_element()
}

fn env_chips(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let chips: Vec<AnyElement> = app
        .sink
        .settings
        .env
        .iter()
        .enumerate()
        .map(|(index, pair)| {
            pill(theme::border())
                .gap_1()
                .child(
                    mono(pair.clone(), theme::text())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .child(
                    div()
                        .id(ElementId::Name(format!("sink-env-drop-{index}").into()))
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|this| this.bg(theme::hover()))
                        .child(
                            Icon::new(IconName::Close)
                                .with_size(Size::XSmall)
                                .text_color(theme::text_faint()),
                        )
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.remove_sink_env(index, cx)),
                        ),
                )
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .items_center()
        .gap_2()
        .flex_wrap()
        .children(chips)
        .child(
            framed_active(theme::border(), input_on(&app.sink_harness_env, window, cx))
                .w(px(140.))
                .h(px(26.))
                .items_center()
                .child(Input::new(&app.sink_harness_env).appearance(false)),
        )
        .child(icon_button(
            "sink-env-add",
            IconName::Plus,
            "Add variable",
            false,
            cx.listener(|this, _, window, cx| this.add_sink_env(window, cx)),
        ))
        .into_any_element()
}

fn defaults(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.sink.settings;

    let modes: Vec<AnyElement> = PERMISSIONS
        .iter()
        .enumerate()
        .map(|(index, (label, note))| {
            let selected = settings.permission == index;
            card(
                ElementId::Name(format!("sink-permission-{index}").into()),
                if selected {
                    theme::accent()
                } else {
                    theme::border()
                },
                selected,
            )
            .px_3()
            .py_2()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(status_dot(
                        if selected {
                            theme::accent()
                        } else {
                            theme::text_faint()
                        },
                        if selected {
                            theme::accent_soft()
                        } else {
                            theme::surface()
                        },
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0()
                            .child(
                                div()
                                    .text_size(theme::font(Family::Chrome, Role::Body))
                                    .text_color(theme::text())
                                    .child(SharedString::from(*label)),
                            )
                            .child(
                                div()
                                    .text_size(theme::font(Family::Chrome, Role::Meta))
                                    .text_color(theme::text_muted())
                                    .child(SharedString::from(*note)),
                            ),
                    ),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_sink_permission(index, cx)))
            .into_any_element()
        })
        .collect();

    column(vec![
        heading(
            "Agent defaults",
            "Applied to every new agent. A task or a single agent can override any of them.",
        ),
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_block(
                "Default permission mode",
                "What an agent may do before it asks you.",
            ))
            .child(div().flex().flex_col().gap_2().children(modes))
            .into_any_element(),
        setting_row(
            "Maximum concurrent agents",
            "Across every session in this window. Coordinators count too.",
            div()
                .flex()
                .items_center()
                .gap_3()
                .w(px(280.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(meter(settings.max_agents as f32 / 16.0, theme::accent())),
                )
                .child(stepper(
                    "sink-settings-agents",
                    format!("{} agents", settings.max_agents),
                    cx.listener(|this, _, _, cx| this.nudge_sink_agents(-1, cx)),
                    cx.listener(|this, _, _, cx| this.nudge_sink_agents(1, cx)),
                ))
                .into_any_element(),
        ),
        setting_row(
            "Context warning threshold",
            "The context ring turns amber past this share of the window.",
            div()
                .flex()
                .items_center()
                .gap_3()
                .w(px(280.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .child(meter(settings.context_warn as f32 / 100.0, theme::accent())),
                )
                .child(stepper(
                    "sink-settings-warn",
                    format!("{}%", settings.context_warn),
                    cx.listener(|this, _, _, cx| this.nudge_sink_warn(-5, cx)),
                    cx.listener(|this, _, _, cx| this.nudge_sink_warn(5, cx)),
                ))
                .into_any_element(),
        ),
        setting_row(
            "Retry once after a tool error",
            "A second failure stops the agent and marks the sub-task blocked.",
            check_box(
                "sink-settings-retry",
                settings.retry,
                cx.listener(|this, _, _, cx| this.toggle_sink_retry(cx)),
            )
            .into_any_element(),
        ),
        setting_row_status(
            "Idle timeout",
            "How long a waiting agent sits before it is marked idle.",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(stepper(
                    "sink-settings-idle",
                    format!("{}", settings.idle),
                    cx.listener(|this, _, _, cx| this.nudge_sink_idle(-5, cx)),
                    cx.listener(|this, _, _, cx| this.nudge_sink_idle(5, cx)),
                ))
                .child(
                    mono("min", theme::text_faint())
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .into_any_element(),
            settings
                .idle_status
                .as_ref()
                .filter(|status| status.shown())
                .map(|status| (status.kind, status.text.as_str())),
        ),
    ])
}

/// A section with a pinned bar over a record list: rows with a chip, four verbs and, where one
/// is, a status line under the row.
fn sessions(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    if let Some(page) = app.sink.settings.worktree_page {
        return worktree_page(app, page, cx);
    }
    let rows: Vec<AnyElement> = WORKTREE_FIXTURES
        .iter()
        .enumerate()
        .map(|(ix, (name, path, state, status))| {
            let colour = match *state {
                "clean" => theme::success(),
                "dirty" => theme::warning(),
                _ => theme::danger(),
            };
            let verbs = [
                RowAction::Terminal,
                RowAction::Copy,
                RowAction::Edit,
                RowAction::Delete,
            ]
            .into_iter()
            .enumerate()
            .map(|(at, verb)| {
                row_action(
                    ElementId::Name(format!("sink-settings-worktree-{ix}-{at}").into()),
                    verb,
                    cx.listener(move |this, _, _, cx| {
                        if verb == RowAction::Edit {
                            this.open_sink_worktree_page(Some(WorktreePage::Edit(ix)), cx);
                        }
                    }),
                )
                .into_any_element()
            })
            .collect();
            list_row_with(
                ElementId::Name(format!("sink-settings-worktree-{ix}").into()),
                name,
                path,
                vec![state_chip(*state, colour, 1.).into_any_element()],
                verbs,
                status.map(|(kind, text)| status_line(kind, text)),
            )
        })
        .collect();
    section_page(
        "sink-settings-sessions",
        section_bar(
            "sink-settings-sessions",
            "Sessions & worktrees",
            None,
            None,
            None,
            None,
        ),
        vec![
            record_list(
                "sink-settings-worktrees",
                ListHeader {
                    title: "Worktrees".into(),
                    count: WORKTREE_FIXTURES.len(),
                    filter: None,
                    add: Some(
                        primary_button(
                            "sink-settings-add-worktree",
                            Some(IconName::Plus),
                            "Add worktree",
                            cx.listener(|this, _, _, cx| {
                                this.open_sink_worktree_page(Some(WorktreePage::Add), cx)
                            }),
                        )
                        .into_any_element(),
                    ),
                },
                rows,
                mono("No worktrees.", theme::text_faint()).into_any_element(),
            ),
            sessions_rows(),
        ],
    )
}

/// The record section's drill-in and its draft form, end to end: list, page, dirty, discard
/// prompt. Edit is a detail page with a pinned [`detail_footer`]. Add is a [`form_page`] with a
/// [`draft_footer`]. Both ask before a dirty page goes.
fn worktree_page(app: &AppState, page: WorktreePage, cx: &mut Context<AppState>) -> AnyElement {
    let settings = &app.sink.settings;
    let (dirty, confirm) = (settings.worktree_dirty, settings.worktree_confirm);
    let field = setting_row(
        "Protected branch",
        "Tick it to make the page dirty.",
        check_box(
            "sink-settings-worktree-field",
            dirty,
            cx.listener(|this, _, _, cx| this.dirty_sink_worktree_page(cx)),
        )
        .into_any_element(),
    );
    let discard = || {
        discard_confirm(
            "sink-settings-worktree",
            cx.listener(|this, _, _, cx| this.open_sink_worktree_page(None, cx)),
            cx.listener(|this, _, _, cx| this.leave_sink_worktree_page(cx)),
        )
    };
    match page {
        WorktreePage::Edit(ix) => {
            let name = WORKTREE_FIXTURES.get(ix).map_or("", |row| row.0);
            let footer = if confirm {
                discard()
            } else {
                detail_footer(
                    "sink-settings-worktree",
                    dirty,
                    "Change something first.",
                    None,
                    cx.listener(|this, _, _, cx| this.leave_sink_worktree_page(cx)),
                    cx.listener(|this, _, _, cx| this.open_sink_worktree_page(None, cx)),
                )
            };
            detail_page(
                "sink-settings-worktree",
                &["Worktrees", name],
                cx.listener(|this, _, _, cx| this.leave_sink_worktree_page(cx)),
                None,
                vec![column(vec![field])],
                footer,
            )
        }
        WorktreePage::Add => {
            let footer = if confirm {
                discard()
            } else {
                draft_footer(
                    "sink-settings-worktree",
                    "Add worktree",
                    dirty,
                    "Change a field first.",
                    cx.listener(|this, _, _, cx| this.leave_sink_worktree_page(cx)),
                    cx.listener(|this, _, _, cx| this.open_sink_worktree_page(None, cx)),
                )
            };
            form_page(
                "sink-settings-worktree",
                Some(section_bar(
                    "sink-settings-worktree",
                    "Add worktree",
                    None,
                    None,
                    None,
                    None,
                )),
                vec![column(vec![field])],
                footer,
            )
        }
    }
}

fn sessions_rows() -> AnyElement {
    column(vec![
        setting_row(
            "Create a worktree for each session",
            "The session's folder is a git worktree, so two sessions never share a dirty tree.",
            check_box("sink-settings-worktree", true, |_, _, _| {}).into_any_element(),
        ),
        setting_row(
            "Restore the last session on open",
            "A window that closed with a session open comes back to it.",
            check_box("sink-settings-restore", true, |_, _, _| {}).into_any_element(),
        ),
    ])
}

fn keyboard() -> AnyElement {
    column(vec![
        heading(
            "Keyboard",
            "Bindings the workbench owns. A harness keeps its own, inside its pane.",
        ),
        setting_row(
            "Command palette",
            "Search commands, files and settings from the titlebar.",
            mono("cmd-k", theme::text_muted())
                .text_size(theme::font(Family::Chrome, Role::Body))
                .into_any_element(),
        ),
        setting_row(
            "Toggle the sink",
            "The application's own test bench, this page.",
            mono("cmd-shift-s", theme::text_muted())
                .text_size(theme::font(Family::Chrome, Role::Body))
                .into_any_element(),
        ),
    ])
}

/// A section banner (its own notice, dismissible) and a project-only group that has no record yet.
fn privacy(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let mut rows = vec![heading(
        "Privacy & data",
        "What Kubiq writes down, and what it sends nowhere.",
    )];
    rows.extend(notice(app, SettingsNav::Privacy, cx));
    rows.push(privacy_rows());
    rows.push(form_group(
        "This project's data",
        vec![requires_record(|_, _, _| {})],
    ));
    column(rows)
}

fn privacy_rows() -> AnyElement {
    column(vec![
        setting_row(
            "Keep a local log",
            "The console reads it. Nothing leaves this machine.",
            check_box("sink-settings-log", true, |_, _, _| {}).into_any_element(),
        ),
        setting_row(
            "Crash reports",
            "Off. A report would have to name a folder, and this page does not.",
            check_box("sink-settings-crash", false, |_, _, _| {}).into_any_element(),
        ),
    ])
}

fn form_row(label: &str, note: &str, control: AnyElement) -> AnyElement {
    setting_row(label, note, control)
}
