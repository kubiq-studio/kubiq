//! The style reference: every token, surface, control and field on one page.
//!
//! **One entry per thing the interface is built out of, and nothing that only exists here.** The
//! page draws the theme's tokens and the kit's primitives — the same functions every screen calls —
//! so a token whose value is wrong in one palette, a control whose off state reads as absent, or a
//! surface whose coloured edge floats a few pixels inside its container all show up on this page
//! before they show up on a screen.
//!
//! It is also where a primitive with no call site yet gets one. `Kbd` and the `border_focus` token
//! are drawn here, which is the difference between a convention that is available and a convention
//! nobody can see.
//!
//! Every interactive thing on the page is wired to real state on [`crate::state::sink::SinkState`],
//! because a control that cannot hold a value is not being tested. Nothing it holds means anything:
//! this is the sink.

use gpui::{
    AnyElement, App, Context, ElementId, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Rgba, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
    relative,
};
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::MenuId;
use kubiq_proto::notifications::{Family, KubiqLink, NotificationRequest};

use crate::state::sink::{CHOICES, FACETS, MENU_ITEMS, SinkModal};
use crate::theme;
use crate::ui::kit::{
    ContextItem, MultiPicker, Picker, PickerStyle, RIBBON_SIZE, RibbonCorner, RowAction, Tab,
    badge, bar_tab, card, check_box, check_label, choice_pill, colour_picker, context_panel,
    disclosure, file_row, filter_bar, ghost_button, hint_row, icon_button, keycap, kind_icon,
    label_hint, meter, mono, panel_header, pill, primary_button, progress_ring, progress_ring_pair,
    quota_ring, removable_tag, ribbon, row_action, row_font, secondary_button, section_label, slab,
    spark, state_chip, status_dot, stepper, tab_strip, tag, toggle_pill, view_switch,
};
use crate::ui::kit::{KubiqIcon, Slider};
use crate::ui::{handler, hsv, indexed};

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id("sink-style")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .bg(theme::app_bg())
            .overflow_y_scroll()
            .child(tokens())
            .child(typography())
            .child(surfaces(cx))
            .child(controls(app, cx))
            .child(ribbons())
            .child(files(app, cx))
            .child(colour(app, window, cx))
            .child(fields(app, window, cx))
            .child(settings_primitives(app, window, cx))
            .child(settings_kit(app, window, cx))
            .child(modals(cx))
            .child(notifications(cx)),
    )
    .into_any_element()
}

// ── Tokens ──────────────────────────────────────────────────────────

/// Every colour the interface has, by the name a call site reaches it under.
///
/// Grouped exactly as `theme.rs` groups them, because the grouping is the claim: a token names what
/// a colour is *for*, and two tokens in one group are two roles rather than two shades.
///
/// This page's own group **and** the theme editor's live specimen strip — one renderer, so what an
/// author is shown while writing a theme is literally what the reference shows of it.
pub fn tokens() -> AnyElement {
    let mut swatches: Vec<(&'static str, Rgba)> = vec![
        ("app_bg", theme::app_bg()),
        ("pane_bg", theme::pane_bg()),
        ("surface", theme::surface()),
        ("surface_raised", theme::surface_raised()),
        ("hover", theme::hover()),
        ("selected", theme::selected()),
        ("selected_focus", theme::selected_focus()),
        ("scrim", theme::scrim()),
        ("text", theme::text()),
        ("text_muted", theme::text_muted()),
        ("text_faint", theme::text_faint()),
        ("on_accent", theme::on_accent()),
        ("accent", theme::accent()),
        ("accent_muted", theme::accent_muted()),
        ("accent_soft", theme::accent_soft()),
        ("accent_selection", theme::accent_selection()),
        ("border", theme::border()),
        ("border_focus", theme::border_focus()),
        ("danger", theme::danger()),
        ("danger_soft", theme::danger_soft()),
        ("success", theme::success()),
        ("success_soft", theme::success_soft()),
        ("warning", theme::warning()),
        ("warning_soft", theme::warning_soft()),
        ("info", theme::info()),
        ("info_soft", theme::info_soft()),
        ("ribbon_alpha", theme::ribbon_alpha()),
        ("ribbon_beta", theme::ribbon_beta()),
        ("ribbon_ink", theme::ribbon_ink()),
        ("ribbon_experimental", theme::ribbon_experimental()),
        ("ribbon_experimental_ink", theme::ribbon_experimental_ink()),
        ("selection_background", theme::selection_background()),
        ("link_underline", theme::link_underline()),
        ("link_underline_hover", theme::link_underline_hover()),
        ("project_temporary", theme::project_temporary()),
    ];

    // The project group's members carry no role, so they are numbered rather than named.
    let projects: Vec<AnyElement> = (0..theme::project_colour_count())
        .map(|index| swatch_of(index.to_string(), theme::project_colour(index)))
        .collect();

    let named: Vec<AnyElement> = swatches
        .drain(..)
        .map(|(name, colour)| swatch_of(name.to_string(), colour))
        .collect();

    group(
        "Tokens",
        "Every accessor in theme.rs, in both palettes. A swatch that vanishes has no value in \
         this one.",
        vec![
            row(named),
            labelled(
                "project_colour(n)",
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(projects)
                    .into_any_element(),
            ),
        ],
    )
}

/// One colour, over its own name. The name sits under the block rather than on it, because a token
/// this page cannot read is exactly the token this page is for.
fn swatch_of(name: impl Into<SharedString>, colour: Rgba) -> AnyElement {
    div()
        .w(px(92.))
        .flex()
        .flex_none()
        .flex_col()
        .gap_1()
        .child(
            div()
                .h(px(34.))
                .w_full()
                .bg(colour)
                .border_1()
                .border_color(theme::border()),
        )
        .child(
            mono(name, theme::text_muted())
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro)),
        )
        .into_any_element()
}

// ── Type ────────────────────────────────────────────────────────────

/// The type scale, said at the sizes it resolves to: five roles down, three families across.
///
/// Each family has a base of its own, so a column moves on its own — the chrome and a
/// conversation are interface-scoped, the content family is the project's. Nothing here names a
/// number: what the roles resolve to is `theme::font`'s answer, which is the point.
fn typography() -> AnyElement {
    let families = [
        (theme::Family::Chrome, "chrome"),
        (theme::Family::Content, "content"),
        (theme::Family::Conversation, "conversation"),
    ];
    let roles = [
        (theme::Role::Title, "Title · a screen or section heading"),
        (theme::Role::Body, "Body · running text, the family's base"),
        (theme::Role::Label, "Label · a control, a row, a tab"),
        (theme::Role::Meta, "Meta · a timestamp, a count, a hint"),
        (theme::Role::Micro, "Micro · a badge, a chip"),
    ];

    let columns: Vec<AnyElement> = families
        .iter()
        .map(|(family, name)| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .flex_1()
                .min_w(px(0.))
                .child(section_label(name))
                .children(roles.iter().map(|(role, label)| {
                    div()
                        .text_size(theme::font(*family, *role))
                        .text_color(theme::text())
                        .child(SharedString::from(*label))
                        .into_any_element()
                }))
                .into_any_element()
        })
        .collect();

    let lines = vec![
        div()
            .flex()
            .gap_4()
            .items_start()
            .children(columns)
            .into_any_element(),
    ];

    group(
        "Type",
        "Five roles over three independently sized families, one mono family, and the three text tiers.",
        vec![
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(lines)
                .into_any_element(),
            row(vec![
                labelled("text", tinted("primary copy", theme::text())),
                labelled("text_muted", tinted("secondary copy", theme::text_muted())),
                labelled(
                    "text_faint",
                    tinted("a hint, a timestamp", theme::text_faint()),
                ),
            ]),
            row(vec![
                labelled(
                    "mono",
                    mono("crates/kubiq/src/theme.rs:42", theme::text()).into_any_element(),
                ),
                labelled(
                    "section_label",
                    section_label("a group heading").into_any_element(),
                ),
                labelled(
                    "badge",
                    div()
                        .flex()
                        .gap_2()
                        .child(badge("M", theme::warning()))
                        .child(badge("A", theme::success()))
                        .child(badge("!", theme::text_faint()))
                        .into_any_element(),
                ),
                labelled("keycap", keycap("cmd-s")),
                labelled("Icon", icons()),
            ]),
        ],
    )
}

fn tinted(text: &str, colour: Rgba) -> AnyElement {
    div()
        .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
        .text_color(colour)
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

// ── Surfaces ────────────────────────────────────────────────────────

/// The shape everything is drawn in, and the three things it becomes.
fn surfaces(cx: &mut Context<AppState>) -> AnyElement {
    let slabs = row(vec![
        labelled(
            "slab(accent)",
            slab(theme::accent())
                .w(px(180.))
                .p_2()
                .child(tinted("a surface", theme::text()))
                .into_any_element(),
        ),
        labelled(
            "slab(danger)",
            slab(theme::danger())
                .w(px(180.))
                .p_2()
                .child(tinted("something reported", theme::text()))
                .into_any_element(),
        ),
        labelled(
            "slab(border_focus)",
            slab(theme::border_focus())
                .w(px(180.))
                .p_2()
                .child(tinted("the focused surface", theme::text()))
                .into_any_element(),
        ),
    ]);

    let cards = row(vec![
        labelled(
            "card",
            card("sink-card", theme::success(), false)
                .w(px(200.))
                .p_2()
                .child(tinted("a card you can pick", theme::text()))
                .into_any_element(),
        ),
        labelled(
            "card · selected",
            card("sink-card-on", theme::success(), true)
                .w(px(200.))
                .p_2()
                .child(tinted("the one being looked at", theme::text()))
                .into_any_element(),
        ),
        labelled(
            "pill",
            pill(theme::info())
                .child(mono("a chip", theme::text()))
                .into_any_element(),
        ),
    ]);

    let chrome = div()
        .flex()
        .flex_col()
        .w(relative(1.))
        .bg(theme::pane_bg())
        .border_1()
        .border_color(theme::border())
        .child(panel_header(
            "panel_header",
            div()
                .flex()
                .gap_1()
                .child(ghost_button(
                    "sink-header-action",
                    Some(IconName::Plus),
                    "New",
                    |_, _, _| {},
                ))
                .child(icon_button(
                    "sink-header-icon",
                    IconName::Settings,
                    "Settings",
                    false,
                    |_, _, _| {},
                ))
                .into_any_element(),
        ))
        .child(tab_strip(
            "sink-demo-tabs",
            vec![
                Tab::new("open").dot(theme::success()).closable(true),
                Tab::new("dirty \u{2022}")
                    .dot(theme::warning())
                    .closable(true),
                Tab::new("failed").dot(theme::danger()).closable(true),
            ],
            0,
            |_, _, _| {},
            None,
            Some(
                mono("trailing", theme::text_faint())
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                    .into_any_element(),
            ),
        ))
        // Tabs that share their bar with other controls.
        .child(
            div()
                .h(px(theme::titlebar_height()))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .bg(theme::pane_bg())
                .border_b_1()
                .border_color(theme::border())
                .child(bar_tab(
                    "sink-bar-tab-agents",
                    Icon::new(KubiqIcon::ModeAgents),
                    "Agents",
                    true,
                    |_, _, _| {},
                ))
                .child(bar_tab(
                    "sink-bar-tab-teams",
                    Icon::new(KubiqIcon::ModeTeams),
                    "Teams",
                    false,
                    |_, _, _| {},
                ))
                .child(mono("the bar's own controls", theme::text_faint())),
        )
        .child(
            div()
                .p_3()
                .child(tinted("a panel's body", theme::text_muted())),
        )
        .child(disclosure(
            "sink-disclosure",
            "disclosure",
            mono("3 open", theme::text_faint())
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta))
                .into_any_element(),
            false,
            cx.listener(|this, _, _, cx| this.toggle_sink_disclosure(cx)),
        ))
        .into_any_element();

    group(
        "Surfaces",
        "Square, filled, identified by the left edge — and the edge sits on the container's own \
         boundary, never inset from it.",
        vec![slabs, cards, chrome],
    )
}

// ── Controls ────────────────────────────────────────────────────────

/// Everything that takes a click, in both of its states where it has two.
fn controls(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let sink = &app.sink;

    let buttons = row(vec![
        labelled(
            "primary_button",
            primary_button("sink-primary", Some(IconName::Play), "Run", |_, _, _| {})
                .into_any_element(),
        ),
        labelled(
            "secondary_button",
            secondary_button(
                "sink-secondary",
                Some(IconName::Plus),
                "New mission",
                |_, _, _| {},
            )
            .into_any_element(),
        ),
        labelled(
            "ghost_button",
            ghost_button("sink-ghost", Some(IconName::Plus), "New chat", |_, _, _| {})
                .into_any_element(),
        ),
        labelled(
            "text_button \u{b7} any icon, and the danger style",
            crate::ui::kit::text_button(
                "sink-danger",
                crate::ui::kit::ButtonStyle::Danger,
                Some(IconName::Delete.into()),
                "Delete",
                |_, _, _| {},
            )
            .into_any_element(),
        ),
        labelled(
            "text_button_if \u{b7} each style, off",
            row([
                crate::ui::kit::ButtonStyle::Primary,
                crate::ui::kit::ButtonStyle::Secondary,
                crate::ui::kit::ButtonStyle::Danger,
                crate::ui::kit::ButtonStyle::Ghost,
            ]
            .into_iter()
            .map(|style| {
                crate::ui::kit::text_button_if(
                    ElementId::Name(format!("sink-off-{style:?}").into()),
                    style,
                    None,
                    format!("{style:?}"),
                    false,
                    "Nothing is picked.",
                    |_, _, _| {},
                )
                .into_any_element()
            })
            .collect()),
        ),
        labelled(
            "elided_middle",
            div()
                .flex()
                .w(px(160.))
                .child(crate::ui::kit::elided_middle(
                    "sink-elided-middle",
                    "payments-api-7f9c6d5b48-x2x9k",
                    theme::text(),
                    theme::font(theme::Family::Chrome, theme::Role::Body),
                ))
                .into_any_element(),
        ),
        labelled(
            "icon_button_toned",
            crate::ui::kit::icon_button_toned(
                "sink-icon-toned",
                IconName::Delete,
                "Delete",
                theme::danger(),
                |_, _, _| {},
            )
            .into_any_element(),
        ),
        labelled(
            "icon_button",
            div()
                .flex()
                .gap_1()
                .child(icon_button(
                    "sink-icon",
                    IconName::Search,
                    "Search",
                    false,
                    |_, _, _| {},
                ))
                .child(icon_button(
                    "sink-icon-on",
                    IconName::PanelBottom,
                    "Panel on",
                    true,
                    |_, _, _| {},
                ))
                .into_any_element(),
        ),
        labelled(
            "loading",
            div()
                .flex()
                .gap_4()
                .child(crate::ui::kit::loading("sink-loading", None))
                .child(crate::ui::kit::loading(
                    "sink-loading-label",
                    Some("Loading\u{2026}"),
                ))
                .into_any_element(),
        ),
        // A settings row's verbs in their canonical order, then the two variations a list may
        // ask for: a reworded tooltip and a verb that is not available right now.
        labelled(
            "row_action",
            div()
                .flex()
                .items_center()
                .children(
                    [
                        RowAction::Connect,
                        RowAction::Disconnect,
                        RowAction::Show,
                        RowAction::Hide,
                        RowAction::Start,
                        RowAction::Stop,
                        RowAction::Refresh,
                        RowAction::Check,
                        RowAction::Test,
                        RowAction::StopTest,
                        RowAction::Terminal,
                        RowAction::Copy,
                        RowAction::Forget,
                        RowAction::SignIn,
                        RowAction::SignOut,
                        RowAction::Edit,
                        RowAction::Rename,
                        RowAction::Clone,
                        RowAction::Delete,
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(index, action)| {
                        row_action(
                            ElementId::Name(format!("sink-row-action-{index}").into()),
                            action,
                            |_, _, _| {},
                        )
                    }),
                )
                .child(div().w(px(12.)))
                .child(
                    row_action("sink-row-action-forget", RowAction::Delete, |_, _, _| {})
                        .tip("Forget"),
                )
                .child(
                    row_action("sink-row-action-off", RowAction::Edit, |_, _, _| {}).enabled(false),
                )
                .into_any_element(),
        ),
        labelled(
            "Picker",
            Picker::new("sink-picker", MENU_ITEMS[sink.picked])
                .items(MENU_ITEMS)
                .selected(sink.picked)
                .style(PickerStyle::Chip)
                .open(app.workbench.open_menu == Some(MenuId::SinkPicker))
                .on_toggle(handler(&cx.entity(), |this, _, cx| {
                    this.open_menu(MenuId::SinkPicker, cx)
                }))
                .on_pick(indexed(&cx.entity(), |this, index, _, cx| {
                    this.pick_sink_menu(index, cx)
                }))
                .on_dismiss(handler(&cx.entity(), |this, _, cx| this.close_menu(cx)))
                .into_any_element(),
        ),
        // The picker's multi-select sibling, drawn beside it so the difference is the thing you
        // see: the trigger says every value that is ticked rather than the one that was picked,
        // and clicking a row leaves the list down. It opens with two already on, which is what a
        // form loading a record hands it.
        labelled(
            "MultiPicker",
            MultiPicker::new("sink-multi", "nothing chosen")
                .items(MENU_ITEMS)
                .selected(sink.multi.clone())
                .open(app.workbench.open_menu == Some(MenuId::SinkMulti))
                .on_toggle(handler(&cx.entity(), |this, _, cx| {
                    this.open_menu(MenuId::SinkMulti, cx)
                }))
                .on_pick(indexed(&cx.entity(), |this, index, _, cx| {
                    this.toggle_sink_multi(index, cx)
                }))
                .on_dismiss(handler(&cx.entity(), |this, _, cx| this.close_menu(cx)))
                .into_any_element(),
        ),
        // The same picker in the shape a form wants: a bordered box with the chevron at its right
        // edge, so a closed trigger reads as something to click rather than as a line of text.
        // Drawn closed — the list it would open is the one above.
        labelled(
            "Picker (Field)",
            div()
                .w(px(200.))
                .child(
                    Picker::new("sink-picker-field", MENU_ITEMS[sink.picked])
                        .items(MENU_ITEMS)
                        .selected(sink.picked)
                        .style(PickerStyle::Field),
                )
                .into_any_element(),
        ),
    ]);

    // The row a dense form is built out of: the label and the hint mark it carries on the left,
    // one control on the right, and the words themselves on the mark's hover.
    let hinted = row(vec![
        labelled(
            "label_hint",
            label_hint(
                "sink-label-hint",
                "Thinking effort",
                "How hard the model is asked to think.",
            ),
        ),
        labelled(
            "hint_row",
            div()
                .w(px(320.))
                .child(hint_row(
                    "sink-hint-row",
                    "Persistent",
                    "Persists across Kubiq restarts \u{2014} not yet built.",
                    check_box("sink-hint-row-check", true, |_, _, _| {}).into_any_element(),
                ))
                .into_any_element(),
        ),
        labelled(
            "check_label",
            div()
                .flex()
                .gap_3()
                .child(check_label(
                    "sink-check-label-on",
                    "Terminal",
                    true,
                    true,
                    |_, _, _| {},
                ))
                .child(check_label(
                    "sink-check-label-off",
                    "Persistent",
                    false,
                    true,
                    |_, _, _| {},
                ))
                .child(check_label(
                    "sink-check-label-fixed",
                    "Keep a copy",
                    true,
                    false,
                    |_, _, _| {},
                ))
                .into_any_element(),
        ),
    ]);

    let facets: Vec<AnyElement> = FACETS
        .iter()
        .enumerate()
        .map(|(index, label)| {
            toggle_pill(
                ElementId::Name(format!("sink-facet-{index}").into()),
                *label,
                bucket_colour(index),
                sink.facets[index],
                cx.listener(move |this, _, _, cx| this.toggle_sink_facet(index, cx)),
            )
            .into_any_element()
        })
        .collect();

    let choices: Vec<AnyElement> = CHOICES
        .iter()
        .enumerate()
        .map(|(index, label)| {
            choice_pill(
                ElementId::Name(format!("sink-choice-{index}").into()),
                *label,
                sink.choice == index,
                cx.listener(move |this, _, _, cx| this.set_sink_choice(index, cx)),
            )
            .into_any_element()
        })
        .collect();

    let pills = row(vec![
        labelled(
            "toggle_pill",
            div().flex().gap_1().children(facets).into_any_element(),
        ),
        labelled(
            "choice_pill",
            div().flex().gap_1().children(choices).into_any_element(),
        ),
    ]);

    // The three readings of the `fill`/`edge`/`colour` triple, side by side, because the triple is
    // the whole of what a call site chooses about a tag.
    let tags = row(vec![
        // The same three readings without the dismiss: what an attachment looks like once the
        // turn carrying it has been sent and taking it back off is no longer on offer.
        labelled(
            "tag",
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(tag(
                    "sink-plain-tag-neutral",
                    "neutral",
                    "A sent tag in the neutral reading",
                    theme::surface(),
                    theme::border(),
                    theme::text_muted(),
                    false,
                    |_, _, _| {},
                ))
                .child(tag(
                    "sink-plain-tag-warning",
                    "warning",
                    "A sent tag in the warning reading",
                    theme::warning_soft(),
                    theme::warning(),
                    theme::warning(),
                    false,
                    |_, _, _| {},
                ))
                .child(tag(
                    "sink-plain-tag-danger",
                    "danger",
                    "A sent tag in the danger reading",
                    theme::danger_soft(),
                    theme::danger(),
                    theme::danger(),
                    false,
                    |_, _, _| {},
                ))
                .into_any_element(),
        ),
        labelled(
            "removable_tag",
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(removable_tag(
                    "sink-tag-neutral",
                    "sink-tag-neutral-remove",
                    "neutral",
                    "A tag in the neutral reading",
                    theme::surface(),
                    theme::border(),
                    theme::text_muted(),
                    false,
                    |_, _, _| {},
                    |_, _, _| {},
                ))
                .child(removable_tag(
                    "sink-tag-warning",
                    "sink-tag-warning-remove",
                    "warning",
                    "A tag in the warning reading",
                    theme::warning_soft(),
                    theme::warning(),
                    theme::warning(),
                    false,
                    |_, _, _| {},
                    |_, _, _| {},
                ))
                .child(removable_tag(
                    "sink-tag-danger",
                    "sink-tag-danger-remove",
                    "danger",
                    "A tag in the danger reading",
                    theme::danger_soft(),
                    theme::danger(),
                    theme::danger(),
                    false,
                    |_, _, _| {},
                    |_, _, _| {},
                ))
                .child(removable_tag(
                    "sink-tag-dead",
                    "sink-tag-dead-remove",
                    "dead target",
                    "A tag whose target this window cannot currently see — T-84's dead attachment",
                    theme::surface(),
                    theme::text_faint(),
                    theme::text_faint(),
                    true,
                    |_, _, _| {},
                    |_, _, _| {},
                ))
                .into_any_element(),
        ),
    ]);

    let reports = row(vec![
        labelled(
            "status_dot",
            div()
                .flex()
                .gap_2()
                .child(status_dot(theme::success(), theme::success_soft()))
                .child(status_dot(theme::warning(), theme::warning_soft()))
                .child(status_dot(theme::danger(), theme::danger_soft()))
                .child(status_dot(theme::info(), theme::info_soft()))
                .into_any_element(),
        ),
        labelled(
            "state_chip",
            div()
                .flex()
                .gap_1()
                .child(state_chip("running", theme::success(), 1.0))
                .child(state_chip("waiting", theme::warning(), 1.0))
                .child(state_chip("error", theme::danger(), 1.0))
                .into_any_element(),
        ),
        labelled(
            "type_tag · row_verb",
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::ui::kit::type_tag("stdio"))
                .child(crate::ui::kit::type_tag("Inherited"))
                .child(crate::ui::kit::row_verb(
                    "sink-row-verb",
                    "Test",
                    true,
                    "",
                    |_, _, _| {},
                ))
                .child(crate::ui::kit::row_verb(
                    "sink-row-verb-off",
                    "Clone",
                    false,
                    "Nothing to clone",
                    |_, _, _| {},
                ))
                .into_any_element(),
        ),
    ]);

    // One value driving three controls, so a nudge is visible in all of them at once.
    let level = row(vec![
        labelled(
            "stepper",
            stepper(
                "sink-stepper",
                format!("{}%", sink.level),
                cx.listener(|this, _, window, cx| {
                    this.nudge_sink(-10, cx);
                    this.sync_sink_slider(window, cx);
                }),
                cx.listener(|this, _, window, cx| {
                    this.nudge_sink(10, cx);
                    this.sync_sink_slider(window, cx);
                }),
            )
            .into_any_element(),
        ),
        // The only continuous control in the kit, and the only one here that writes the value
        // rather than reading it. Its ladder is the stepper's: eleven stops, ten apart.
        labelled(
            "slider",
            div()
                .w(px(200.))
                .child(
                    Slider::new("sink-slider", &app.sink_slider, "The sink's level")
                        .leading(KubiqIcon::SizeInterfaceSmall)
                        .trailing(KubiqIcon::SizeInterfaceLarge),
                )
                .into_any_element(),
        ),
        labelled(
            "scroll_area",
            div()
                .w(px(200.))
                .h(px(80.))
                .flex()
                .flex_col()
                .border_1()
                .border_color(theme::border())
                .child(crate::ui::kit::scroll_area(
                    div()
                        .id("sink-scroll")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .children(
                            (1..=12).map(|n| div().px_2().flex_none().child(format!("Row {n}"))),
                        ),
                ))
                .into_any_element(),
        ),
        labelled(
            "meter",
            div()
                .w(px(160.))
                .child(meter(sink.fraction(), theme::accent()))
                .into_any_element(),
        ),
        labelled(
            "progress_ring",
            progress_ring(sink.level, 28.0).into_any_element(),
        ),
        labelled(
            "spark",
            div()
                .flex()
                .flex_row()
                .gap_2()
                .children((1..=4).map(|series| {
                    let values = [
                        3.0,
                        4.0,
                        3.5,
                        5.0,
                        4.2,
                        6.0,
                        5.5,
                        f64::from(sink.level) / 15.0,
                    ]
                    .iter()
                    .map(|v| v * series as f64)
                    .collect();
                    spark(values, theme::db_chart(series), 72.0, 22.0)
                }))
                .into_any_element(),
        ),
        labelled(
            "spark_fill \u{b7} with its wash, as wide as its box",
            div()
                .w(px(160.))
                .h(px(28.))
                .child(crate::ui::kit::spark_fill(
                    vec![3.0, 4.0, 3.5, 5.0, 4.2, 6.0, 5.5, 7.0],
                    theme::db_chart(1),
                    true,
                ))
                .into_any_element(),
        ),
        labelled(
            "progress_ring_pair",
            progress_ring_pair(
                (sink.level, theme::usage_tone(sink.level)),
                (100_u8.saturating_sub(sink.level), theme::info()),
                28.0,
            )
            .into_any_element(),
        ),
        labelled("quota_ring", {
            // Five hours, an hour in (20% elapsed): the outer band runs ahead of its tick, the
            // inner one (a week, 3 days in) is under pace.
            let now = chrono::Utc::now().timestamp();
            let gauge =
                |label: &str, used_pct: u8, resets_in: i64| kubiq_proto::quota::QuotaGauge {
                    label: label.to_string(),
                    reading: kubiq_proto::quota::QuotaReading::Window { used_pct },
                    resets_at: Some(now + resets_in),
                    window_secs: None,
                    detail: None,
                };
            let snapshot = kubiq_proto::quota::QuotaSnapshot {
                account: "sample".to_string(),
                harness: "claude-code".to_string(),
                plan: None,
                email: None,
                gauges: vec![
                    gauge("5 hours", 50, 4 * 3_600),
                    gauge("Week", 20, 4 * 86_400),
                ],
                as_of: now,
            };
            quota_ring("sink-quota-ring", &snapshot, 28.0, now * 1000)
                .unwrap_or_else(|| div().into_any_element())
        }),
    ]);

    // The tool strip twice: with room, and in a box too narrow for it. The narrow one moves the
    // controls that do not fit into its More panel; the split button and the rule show how a pair
    // and a group boundary behave there.
    let strip = |id: &'static str| {
        crate::ui::kit::ToolStrip::new(id)
            .items(
                [
                    ("strip-a", IconName::Search, "Search"),
                    ("strip-b", IconName::Copy, "Copy"),
                    ("strip-c", IconName::Eye, "Show"),
                    ("strip-d", IconName::Inbox, "Archive"),
                ]
                .into_iter()
                .map(|(id, icon, tip)| {
                    crate::ui::kit::StripItem::button(id, icon, tip, false, |_, _, _| {})
                }),
            )
            .item(crate::ui::kit::StripItem::rule())
            .item(
                crate::ui::kit::StripItem::button(
                    "strip-new",
                    IconName::Plus,
                    "New",
                    false,
                    |_, _, _| {},
                )
                .menu(
                    "strip-new-menu",
                    "More ways to make one",
                    false,
                    |_, _, _| {},
                ),
            )
    };
    let strips = row(vec![
        labelled(
            "ToolStrip",
            div()
                .h(px(30.))
                .w(px(260.))
                .flex()
                .child(strip("sink-strip-wide"))
                .into_any_element(),
        ),
        labelled(
            "ToolStrip (narrow)",
            div()
                .h(px(30.))
                .w(px(110.))
                .flex()
                .border_1()
                .border_color(theme::border())
                .child(strip("sink-strip-narrow"))
                .into_any_element(),
        ),
    ]);

    group(
        "Controls",
        "A toggle is an independent facet; a choice is one value of a set. Off keeps its outline \
         so turning it back on does not move the row.",
        vec![buttons, hinted, pills, tags, reports, level, strips],
    )
}

/// One ribbon per corner, in a box the size of the band, so a missing rotation or a word that
/// no longer fits the diagonal shows up here rather than on a screen.
fn ribbons() -> AnyElement {
    let box_of = |name: &str, word: &str, corner: RibbonCorner, band: Rgba, ink: Rgba| {
        labelled(
            name,
            div()
                .relative()
                .size(px(RIBBON_SIZE))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .child(ribbon(word, corner, band, ink))
                .into_any_element(),
        )
    };

    group(
        "Ribbon",
        "A word across one corner of its parent. The parent is relative; the band is absolute. \
         The build ribbon and Git's experimental ribbon are this function with a different \
         corner, word and pair of tokens.",
        vec![row(vec![
            box_of(
                "BottomLeft",
                "alpha",
                RibbonCorner::BottomLeft,
                theme::ribbon_alpha(),
                theme::ribbon_ink(),
            ),
            box_of(
                "TopLeft",
                "experimental",
                RibbonCorner::TopLeft,
                theme::ribbon_experimental(),
                theme::ribbon_experimental_ink(),
            ),
            box_of(
                "TopRight",
                "beta",
                RibbonCorner::TopRight,
                theme::ribbon_beta(),
                theme::ribbon_ink(),
            ),
            box_of(
                "BottomRight",
                "wip",
                RibbonCorner::BottomRight,
                theme::ribbon_experimental(),
                theme::ribbon_experimental_ink(),
            ),
        ])],
    )
}

/// The file list the picker and the explorer share: the two arrangements, the filter, one row,
/// and the menu a right-click raises.
fn files(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let tree = app.sink.files_tree;
    let switch = labelled(
        "view_switch",
        view_switch(
            "sink-files-tree",
            "sink-files-list",
            tree,
            cx.listener(|this, _, _, cx| this.set_sink_files_tree(true, cx)),
            cx.listener(|this, _, _, cx| this.set_sink_files_tree(false, cx)),
        )
        .into_any_element(),
    );

    let filter = labelled(
        "filter_bar",
        filter_bar(
            mono("Go to file\u{2026}", theme::text_faint())
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body)),
            mono(
                if tree { "Tree view" } else { "List view" },
                theme::text_faint(),
            )
            .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
            .px_1()
            .bg(theme::surface_raised()),
            false,
        )
        .into_any_element(),
    );

    let specimen = labelled(
        "file_row",
        file_row("sink-file-row", 1, true, true, true, row_font())
            .child(kind_icon(false, theme::warning()))
            .child(
                mono("main.rs", theme::warning())
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Body)),
            )
            .child(badge("M", theme::warning()))
            .into_any_element(),
    );

    let menu = labelled(
        "context_menu",
        context_panel(
            "sink-context",
            vec![
                ContextItem::new("Open"),
                ContextItem::new("Copy path").detail("clipboard"),
                ContextItem::separator(),
                ContextItem::new("New file").disabled(),
            ],
            None,
            None,
        )
        .into_any_element(),
    );

    group(
        "Files",
        "The picker and the explorer draw the same chrome. Colour, a leading mark and a badge \
         are the caller's, so git state has somewhere to land.",
        vec![row(vec![switch, filter]), row(vec![specimen, menu])],
    )
}

/// The colour each bucket of agent states is drawn in. The same four the graph's filter row uses.
fn bucket_colour(index: usize) -> Rgba {
    match index {
        0 => theme::success(),
        1 => theme::warning(),
        2 => theme::text_muted(),
        _ => theme::danger(),
    }
}

// ── Fields ──────────────────────────────────────────────────────────

/// The component library's own inputs, on the surface Kubiq puts them on.
///
/// A field is a library widget in a Kubiq container: the widget draws no border of its own —
/// `appearance(false)` — and the container is the surface, with the coloured edge on its boundary.
/// The HSV surface, on the sink project's own colour field.
///
/// The swatch grid is the one place on this page where a colour is not a token: what the picker
/// draws is the colour being chosen, which is content in the same sense a scene's stroke is. Its
/// chrome — the cursor box, the preview's border, the hex field — is tokens, and that is what this
/// specimen is here to show.
fn colour(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let picked = app.sink.project.colour;
    let hex = app.sink_project_hex.clone();
    let view = cx.entity();
    group(
        "Colour",
        "One control, two callers: project settings picks a project's tint with it and the theme \
         editor picks a token's value. It reports a hue, a saturation and a value; what they mean \
         is the caller's.",
        vec![labelled(
            "colour_picker",
            colour_picker(
                "sink-colour",
                picked.hue,
                picked.sat,
                picked.val,
                theme::project_tint(false, picked.swatch, picked.custom),
                &hex,
                input_on(&hex, window, cx),
                hsv(&view, |this, hue, sat, val, window, cx| {
                    this.set_sink_project_hsv(hue, sat, val, window, cx)
                }),
            ),
        )],
    )
}

fn fields(app: &AppState, window: &Window, cx: &App) -> AnyElement {
    group(
        "Fields",
        "The library's Input and Textarea, drawn with their own appearance off so the container is \
         the surface. The active one is underlined.",
        vec![
            labelled(
                "Input",
                framed_active(theme::border(), input_on(&app.sink_input, window, cx))
                    .h(px(30.))
                    .items_center()
                    .child(Input::new(&app.sink_input).appearance(false))
                    .into_any_element(),
            ),
            labelled(
                "Input · focused edge",
                framed_active(theme::border_focus(), true)
                    .h(px(30.))
                    .items_center()
                    .child(mono(
                        "what a focused field's edge says",
                        theme::text_muted(),
                    ))
                    .into_any_element(),
            ),
            labelled(
                "Textarea",
                framed_active(theme::accent(), textarea_on(&app.sink_textarea, window, cx))
                    .p_2()
                    .child(
                        Textarea::new(&app.sink_textarea)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .text_size(theme::font(theme::Family::Chrome, theme::Role::Body)),
                    )
                    .into_any_element(),
            ),
        ],
    )
}

/// The container a field sits in: a surface with its edge on the boundary and nothing rounded.
pub fn framed(edge: Rgba) -> gpui::Div {
    framed_active(edge, false)
}

/// The same container, with the focused field's underline.
///
/// A field is identified on the left like every other surface; when it holds the keyboard the
/// bottom edge lights as well, so the active box is the one that is underlined.
pub fn framed_active(edge: Rgba, focused: bool) -> gpui::Div {
    let colour = if focused { theme::border_focus() } else { edge };
    let mut root = div()
        .w(relative(1.))
        .px_2()
        .flex()
        .bg(theme::surface())
        .border_l(px(theme::accent_edge()))
        .border_color(colour);
    if focused {
        root = root.border_b(px(theme::accent_edge()));
    }
    root
}

pub fn input_on(state: &Entity<InputState>, window: &Window, cx: &App) -> bool {
    state.read(cx).focus_handle(cx).is_focused(window)
}

pub fn textarea_on(state: &Entity<TextareaState>, window: &Window, cx: &App) -> bool {
    state.read(cx).focus_handle(cx).is_focused(window)
}

// ── Settings primitives ─────────────────────────────────────────────

/// `pill_row`, `choice_group`, `text_field`, the gated buttons and `toast`.
fn settings_primitives(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::Status;
    use crate::ui::kit::{
        Width, choice_group, ghost_button_if, pill_row, primary_button_if, text_field,
        text_field_with,
    };

    #[allow(clippy::type_complexity)]
    let groups: [(&str, Vec<(&str, Option<&str>)>); 3] = [
        ("2 options", vec![("On", None), ("Off", None)]),
        (
            "3 options",
            vec![
                ("Ask", Some("Prompt each time")),
                ("Allow", None),
                ("Deny", None),
            ],
        ),
        (
            "5 options",
            vec![
                ("One", None),
                ("Two", None),
                ("Three", None),
                ("Four", None),
                ("Five", None),
            ],
        ),
    ];
    let mut rows: Vec<AnyElement> = groups
        .iter()
        .enumerate()
        .map(|(g, (name, options))| {
            labelled(
                &format!("choice_group · {name}"),
                choice_group(
                    ElementId::Name(format!("sink-group-{g}").into()),
                    options,
                    app.sink.groups[g],
                    true,
                    indexed(&cx.entity(), move |this, index, _, cx| {
                        this.set_sink_group(g, index, cx)
                    }),
                )
                .into_any_element(),
            )
        })
        .collect();
    rows.push(labelled(
        "choice_group · disabled, reason on hover",
        choice_group(
            "sink-group-off",
            &[
                ("Local", Some("Switch to a remote host first")),
                ("Remote", None),
            ],
            0,
            false,
            |_, _, _| {},
        )
        .into_any_element(),
    ));
    rows.push(labelled(
        "pill_row · 12 pills wrap in a 220px column",
        div()
            .w(px(220.))
            .child(pill_row((0..12).map(|n| {
                choice_pill(
                    ElementId::Name(format!("sink-pill-{n}").into()),
                    format!("Tag {n}"),
                    n == 3,
                    |_, _, _| {},
                )
                .into_any_element()
            })))
            .into_any_element(),
    ));
    rows.push(labelled(
        "text_field · fill (max 420)",
        text_field("sink-text-fill", &app.sink_input, Width::Fill, window, cx).into_any_element(),
    ));
    rows.push(labelled(
        "text_field · fixed 64",
        text_field(
            "sink-text-fixed",
            &app.sink_input,
            Width::Fixed(px(64.)),
            window,
            cx,
        )
        .into_any_element(),
    ));
    rows.push(labelled(
        "text_field_with · built with .mask_toggle()",
        text_field_with(
            "sink-text-with",
            &app.sink_input,
            Width::Fixed(px(160.)),
            window,
            cx,
            |input| input.mask_toggle(),
        )
        .into_any_element(),
    ));
    let gated = app.sink.gated;
    rows.push(labelled(
        "ghost_button_if / primary_button_if / icon_button_if / toggle_pill_if · off carries a reason",
        row(vec![
            ghost_button_if(
                "sink-gate-ghost",
                None,
                "Reset",
                gated,
                "Nothing to reset",
                |_, _, _| {},
            )
            .into_any_element(),
            primary_button_if(
                "sink-gate-primary",
                Some(IconName::Check),
                "Save",
                gated,
                "Fill in the required fields first",
                |_, _, _| {},
            )
            .into_any_element(),
            crate::ui::kit::check_box_if(
                "sink-gate-check",
                true,
                gated,
                "Set by another setting",
                |_, _, _| {},
            )
            .into_any_element(),
            crate::ui::kit::icon_button_if(
                "sink-gate-icon",
                IconName::Delete,
                "Delete",
                gated,
                |_, _, _| {},
            )
            .into_any_element(),
            crate::ui::kit::toggle_pill_if(
                "sink-gate-pill",
                "Files",
                theme::accent(),
                true,
                gated,
                "One mode stays on.",
                |_, _, _| {},
            )
            .into_any_element(),
            ghost_button(
                "sink-gate-flip",
                None,
                if gated { "Switch off" } else { "Switch on" },
                cx.listener(|this, _, _, cx| this.toggle_sink_gated(cx)),
            )
            .into_any_element(),
        ]),
    ));
    let kinds = [
        ("Pending", Status::Pending),
        ("Ok", Status::Ok),
        ("Warning", Status::Warning),
        ("Error", Status::Error),
    ];
    rows.push(labelled(
        "toast · one of each kind, gone after 3 s",
        row(kinds
            .into_iter()
            .map(|(label, kind)| {
                ghost_button(
                    ElementId::Name(format!("sink-toast-{label}").into()),
                    None,
                    label,
                    cx.listener(move |this, _, _, cx| this.toast(kind, label, cx)),
                )
                .into_any_element()
            })
            .collect()),
    ));
    group(
        "Settings primitives",
        "Choice groups wrap and own their spacing. A disabled control keeps its place and says why \
         on hover. A toast is a fire-and-forget result at the bottom of the window.",
        rows,
    )
}

// ── Modals ──────────────────────────────────────────────────────────

/// The three shapes a modal comes in, each raised by its own trigger.
fn modals(cx: &mut Context<AppState>) -> AnyElement {
    let mut triggers: Vec<AnyElement> = [
        (SinkModal::Confirm, "A question"),
        (SinkModal::Form, "A form"),
        (SinkModal::Danger, "Something irreversible"),
    ]
    .into_iter()
    .map(|(which, label)| {
        ghost_button(
            ElementId::Name(format!("sink-modal-{label}").into()),
            Some(IconName::Inspector),
            label,
            cx.listener(move |this, _, _, cx| this.open_sink_modal(which, cx)),
        )
        .into_any_element()
    })
    .collect();
    // `kit::modal_locked`, as the onboarding wizard draws it — the real one, raised by hand.
    triggers.push(
        ghost_button(
            "sink-modal-locked",
            Some(IconName::Inspector),
            "A locked walk",
            cx.listener(|this, _, _, cx| {
                this.open_onboarding(crate::state::onboarding::WELCOME, cx)
            }),
        )
        .into_any_element(),
    );

    group(
        "Modals",
        "One question, over the window. Dismissed by a click outside it or by its own close; the \
         scrim is a token, so both palettes dim by what their ground needs. A locked modal has \
         neither and leaves only through its footer.",
        vec![row(triggers)],
    )
}

// ── Notifications ───────────────────────────────────────────────────

/// The bell, raised by hand.
///
/// Nothing is wired to the notification system yet, so this is how a person checks the badge, the
/// flash, the list and the desktop's own notification: each button raises a real request, and the
/// host answers it exactly as it would answer a subsystem's.
fn notifications(cx: &mut Context<AppState>) -> AnyElement {
    // One button's label and the request it raises.
    type Raiser = (&'static str, fn() -> NotificationRequest);

    let raisers: [Raiser; 6] = [
        ("Info", || {
            NotificationRequest::info(Family::Kubiq, "The index finished walking the project.")
        }),
        ("Warning", || {
            NotificationRequest::warning(Family::Files, "Two files were skipped: they are too big.")
        }),
        ("Error", || {
            NotificationRequest::error(Family::Host, "A store would not write to disk.")
        }),
        ("With an origin", || {
            NotificationRequest::info(Family::Agents, "The turn finished.")
                .with_actor("claude")
                .with_category("turn")
        }),
        ("Quietly", || {
            NotificationRequest::info(Family::Terminal, "A pane exited on its own.").quietly()
        }),
        ("With a link", || {
            NotificationRequest::warning(Family::Connectors, "A sign-in wants finishing.")
                .with_link(KubiqLink::Url("https://example.com".to_string()))
                .with_os()
        }),
    ];

    let triggers: Vec<AnyElement> = raisers
        .into_iter()
        .map(|(label, build)| {
            ghost_button(
                ElementId::Name(format!("sink-notification-{label}").into()),
                Some(IconName::Bell),
                label,
                cx.listener(move |this, _, _, _| this.raise_notification(build())),
            )
            .into_any_element()
        })
        .collect();

    group(
        "Notifications",
        "Each raises a real one. A loud one flashes the bell and counts against the badge; a \
         quiet one only counts; the last also asks the desktop and carries somewhere to go.",
        vec![row(triggers)],
    )
}

// ── The page's own furniture ─────────────────────────────────────────

/// One group of the reference: what it is called, what its rule is, and the specimens.
pub fn group(title: &str, note: &str, children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap_3()
        .px_4()
        .py_4()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section_label(title))
                .child(
                    div()
                        .max_w(px(620.))
                        .text_size(theme::font(theme::Family::Chrome, theme::Role::Label))
                        .text_color(theme::text_muted())
                        .child(SharedString::from(note.to_string())),
                ),
        )
        .children(children)
        .into_any_element()
}

/// A row of specimens that wraps rather than pushing the page sideways.
///
/// Public for the same reason [`labelled`] is: the picker page is another page of the sink, and one
/// page shape is what makes the sink readable as one bench.
pub fn row(children: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_4()
        .children(children)
        .into_any_element()
}

/// One specimen, under the name a call site reaches it by.
///
/// Public because the style reference's form modal wants a field labelled the same way, and one
/// label shape is the point of the page.
pub fn labelled(name: &str, child: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .flex_col()
        .gap_1p5()
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                .text_color(theme::text_faint())
                .child(SharedString::from(name.to_string())),
        )
        .child(child)
        .into_any_element()
}

/// A few of the glyphs the window is built out of.
///
/// The page names them because they are the one thing the kit does not own: Kubiq ships no icon set,
/// so every glyph is the nearest one in the component library's bundle — which is a gap in
/// `_docs/backlog.md`, and a gap that is easier to argue about while looking at it.
fn icons() -> AnyElement {
    let glyphs = [
        IconName::LayoutDashboard,
        IconName::SquareTerminal,
        IconName::Asterisk,
        IconName::BookOpen,
        IconName::CircleCheck,
        IconName::Palette,
    ];

    div()
        .flex()
        .items_center()
        .gap_2()
        .children(glyphs.map(|glyph| {
            Icon::new(glyph)
                .with_size(Size::Medium)
                .text_color(theme::text_muted())
        }))
        .into_any_element()
}

// ── Settings kit ────────────────────────────────────────────────────

/// A fixed-size box a settings specimen is drawn in, so a page-sized primitive shows its edges.
fn settings_box(width: f32, height: Option<f32>, child: AnyElement) -> AnyElement {
    let mut frame = div().w(px(width));
    if let Some(height) = height {
        frame = frame.h(px(height));
    }
    frame
        .flex()
        .flex_col()
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::border())
        .child(child)
        .into_any_element()
}

/// `section_bar`, the nav search slot, `nav_item`'s reason, `record_list`, `list_row_with`,
/// `status_line`, `banner`, `setting_row_status`, a clamped `detail_page` and `requires_record`.
fn settings_kit(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    use crate::state::settings::Status;
    use crate::ui::kit::{
        ListHeader, NavGroup, banner, detail_footer, detail_page, form_group, list_row_marked,
        list_row_with, nav_item, record_list, requires_record, section_bar, setting_row_status,
        settings_search, settings_split, status_line, type_tag,
    };
    // The specimen's detail page registers a Back for the window it is drawn in: name this one,
    // and the call at the end takes the Back away again.
    crate::ui::kit::clear_detail_back(window);

    let query = app.sink_search.read(cx).value().to_lowercase();
    let add = |id: &str| {
        primary_button(
            ElementId::Name(id.to_string().into()),
            Some(IconName::Plus),
            "Add",
            |_, _, _| {},
        )
        .into_any_element()
    };
    let verbs = |id: &str| -> Vec<AnyElement> {
        [
            RowAction::Refresh,
            RowAction::Copy,
            RowAction::Edit,
            RowAction::Delete,
        ]
        .into_iter()
        .enumerate()
        .map(|(at, verb)| {
            row_action(
                ElementId::Name(format!("{id}-{at}").into()),
                verb,
                |_, _, _| {},
            )
            .into_any_element()
        })
        .collect()
    };
    let record = |id: String, name: String| {
        list_row_with(
            ElementId::Name(id.clone().into()),
            &name,
            "~/dev/agent-manager",
            vec![],
            verbs(&id),
            None,
        )
    };

    // section_bar
    let tabs = tab_strip(
        "sink-kit-bar-tabs",
        vec![Tab::new("Hosts"), Tab::new("Drones"), Tab::new("Tunnels")],
        0,
        |_, _, _| {},
        None,
        None,
    )
    .into_any_element();
    let bars = vec![
        labelled(
            "section_bar · every slot",
            settings_box(
                620.,
                None,
                section_bar(
                    "sink-kit-bar-all",
                    "Remote",
                    Some(12),
                    Some(tabs),
                    Some(settings_search(&app.sink_search, window, cx)),
                    Some(add("sink-kit-bar-all-add")),
                ),
            ),
        ),
        labelled(
            "section_bar · title only",
            settings_box(
                620.,
                None,
                section_bar("sink-kit-bar-title", "Appearance", None, None, None, None),
            ),
        ),
        labelled(
            "section_bar · narrow",
            settings_box(
                300.,
                None,
                section_bar(
                    "sink-kit-bar-narrow",
                    "Tools",
                    Some(3),
                    None,
                    Some(settings_search(&app.sink_search, window, cx)),
                    Some(add("sink-kit-bar-narrow-add")),
                ),
            ),
        ),
    ];

    // settings_split with a pinned search, group labels and the last row selected; nav_item with a
    // reason.
    let selected = app.sink.kit.nav;
    let nav_rows = |range: std::ops::Range<usize>, cx: &mut Context<AppState>| -> Vec<AnyElement> {
        range
            .map(|ix| {
                nav_item(
                    ElementId::Name(format!("sink-kit-nav-{ix}").into()),
                    IconName::Settings,
                    &format!("Section {}", ix + 1),
                    ix == selected,
                    ix != 3,
                    cx.listener(move |this, _, _, cx| this.set_sink_kit_nav(ix, cx)),
                )
                .disabled_reason("Turn on Experimental first.")
                .into_any_element()
            })
            .collect()
    };
    let first = NavGroup::new(nav_rows(0..12, cx))
        .label("Workbench")
        .selected((selected < 12).then_some(selected));
    let second = NavGroup::new(nav_rows(12..25, cx))
        .label("System")
        .selected(selected.checked_sub(12));
    let split = labelled(
        "settings_split · 25 rows, last selected, search pinned · row 4 disabled with a reason",
        settings_box(
            560.,
            Some(300.),
            settings_split(
                "sink-kit-split",
                Some(settings_search(&app.sink_search, window, cx)),
                vec![first, second],
                status_line(
                    Status::Pending,
                    &format!("Section {} is open.", selected + 1),
                ),
                window,
            ),
        ),
    );

    // record_list
    let three: Vec<AnyElement> = (0..3)
        .map(|ix| record(format!("sink-kit-three-{ix}"), format!("record-{ix}")))
        .collect();
    let forty: Vec<AnyElement> = (0..40)
        .map(|ix| format!("record-{ix:02}"))
        .filter(|name| query.is_empty() || name.contains(&query))
        .map(|name| record(format!("sink-kit-forty-{name}"), name))
        .collect();
    let empty = || {
        div()
            .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
            .text_color(theme::text_faint())
            .child("No records yet.")
            .into_any_element()
    };
    let lists = vec![
        labelled(
            "record_list · 3 rows (no filter)",
            settings_box(
                520.,
                None,
                record_list(
                    "sink-kit-three",
                    ListHeader {
                        title: "Tools".into(),
                        count: 3,
                        filter: Some(settings_search(&app.sink_search, window, cx)),
                        add: Some(add("sink-kit-three-add")),
                    },
                    three,
                    empty(),
                ),
            ),
        ),
        labelled(
            "record_list · 40 rows + filter, own scroller",
            settings_box(
                520.,
                Some(320.),
                record_list(
                    "sink-kit-forty",
                    ListHeader {
                        title: "Policies".into(),
                        count: 40,
                        filter: Some(settings_search(&app.sink_search, window, cx)),
                        add: Some(add("sink-kit-forty-add")),
                    },
                    forty,
                    empty(),
                ),
            ),
        ),
        labelled(
            "record_list · empty",
            settings_box(
                520.,
                None,
                record_list(
                    "sink-kit-empty",
                    ListHeader {
                        title: "Databases".into(),
                        count: 0,
                        filter: None,
                        add: Some(add("sink-kit-empty-add")),
                    },
                    vec![],
                    empty(),
                ),
            ),
        ),
    ];

    // list_row_with: a long id, a chip and four verbs in a narrow row, and a status under it.
    let long_row = labelled(
        "list_row_with · long id + chip + 4 verbs + status line",
        settings_box(
            380.,
            None,
            list_row_with(
                "sink-kit-long-row",
                "mcp-server-with-an-unreasonably-long-identifier-0123456789",
                "npx -y @scope/an-mcp-server --config ~/.config/somewhere/very/deep/server.json",
                vec![
                    state_chip("signed in", theme::success(), 1.).into_any_element(),
                    state_chip("inherited", theme::text_muted(), 1.).into_any_element(),
                ],
                verbs("sink-kit-long-row"),
                Some(status_line(
                    Status::Error,
                    "Sign-in failed: the authorization server refused the redirect URI.",
                )),
            ),
        ),
    );

    // list_row_marked: a glyph before the title, and what is under the row in line with the title.
    let marked_row = labelled(
        "list_row_marked · glyph + tag + state + status line",
        settings_box(
            520.,
            None,
            list_row_marked(
                "sink-kit-marked-row",
                Some(Icon::new(crate::ui::kit::harness_icon("codex")).text_color(theme::text())),
                "Codex",
                "Your own configuration",
                vec![
                    type_tag("Default"),
                    state_chip("Signed in", theme::success(), 1.).into_any_element(),
                ],
                verbs("sink-kit-marked-row"),
                Some(status_line(Status::Ok, "Saved.")),
            ),
        ),
    );

    // status_line: four kinds, and an error that wraps to three lines.
    let lines = labelled(
        "status_line · Pending · Ok · Warning · Error · a 3-line error",
        settings_box(
            300.,
            None,
            div()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .child(status_line(Status::Pending, "Checking the connection…"))
                .child(status_line(Status::Ok, "Saved"))
                .child(status_line(Status::Warning, "No key is stored."))
                .child(status_line(
                    Status::Error,
                    "Test failed: connection refused.",
                ))
                .child(status_line(
                    Status::Error,
                    "Clone failed: the repository at github.com/example/a-long-repository-name \
                     needs credentials, and the keychain has none for this host.",
                ))
                .into_any_element(),
        ),
    );

    // banner: warning and error, with and without Dismiss.
    let dismiss = |ix: usize, cx: &mut Context<AppState>| -> crate::ui::kit::OnClick {
        Box::new(cx.listener(move |this, _, _, cx| this.dismiss_sink_kit_banner(ix, cx)))
    };
    let mut banners = vec![
        banner(
            "sink-kit-banner-w",
            Status::Warning,
            "Updates are off: this build was installed by a package manager.",
            None,
        ),
        banner(
            "sink-kit-banner-e",
            Status::Error,
            "Sign-out failed: the keychain is locked.",
            None,
        ),
    ];
    if app.sink.kit.banners[0] {
        banners.push(banner(
            "sink-kit-banner-wd",
            Status::Warning,
            "The registry is unreachable. The list shows the last copy.",
            Some(dismiss(0, cx)),
        ));
    }
    if app.sink.kit.banners[1] {
        banners.push(banner(
            "sink-kit-banner-ed",
            Status::Error,
            "Rename failed: a project with that name exists.",
            Some(dismiss(1, cx)),
        ));
    }
    let banners = labelled(
        "banner · warning, error · without and with Dismiss",
        settings_box(
            520.,
            None,
            div()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .children(banners)
                .into_any_element(),
        ),
    );

    // setting_row_status: one Saved, one Error.
    let committed = labelled(
        "setting_row_status · Saved · Error",
        settings_box(
            520.,
            None,
            div()
                .px_3()
                .flex()
                .flex_col()
                .child(setting_row_status(
                    "Mission term",
                    "What a mission is called on the board.",
                    mono("Mission", theme::text()).into_any_element(),
                    Some((Status::Ok, "Saved")),
                ))
                .child(setting_row_status(
                    "Feedback URL",
                    "Where a report is sent.",
                    mono("htp:/example", theme::text()).into_any_element(),
                    Some((Status::Error, "URL not saved: it has no scheme.")),
                ))
                .into_any_element(),
        ),
    );

    // secret_row: the read state (set, with a source badge), the edit state, the Clear question.
    let secret_verbs = |clear: bool| crate::ui::kit::SecretVerbs {
        on_edit: Box::new(|_, _, _| {}),
        on_save: Box::new(|_, _, _| {}),
        on_cancel: Box::new(|_, _, _| {}),
        clear: clear.then(|| crate::ui::kit::SecretClear {
            on_ask: Box::new(|_, _, _| {}),
            on_yes: Box::new(|_, _, _| {}),
            on_no: Box::new(|_, _, _| {}),
        }),
    };
    let secrets = labelled(
        "secret_row · Set · Edit (empty) · Clear question · Not set",
        settings_box(
            520.,
            None,
            div()
                .px_3()
                .flex()
                .flex_col()
                .child(crate::ui::kit::secret_row(
                    "sink-secret-set",
                    "Key override",
                    "The intake key for reports.",
                    crate::ui::kit::SecretState::Read {
                        set: true,
                        source: Some(badge("override", theme::accent()).into_any_element()),
                    },
                    Some((Status::Ok, "Saved.")),
                    secret_verbs(true),
                ))
                .child(crate::ui::kit::secret_row(
                    "sink-secret-edit",
                    "Key override",
                    "The intake key for reports.",
                    crate::ui::kit::SecretState::Edit {
                        field: crate::ui::kit::field(theme::border(), false)
                            .h(px(30.))
                            .w(px(180.))
                            .px_2()
                            .child(mono(
                                "\u{2022}\u{2022}\u{2022}\u{2022}",
                                theme::text_muted(),
                            ))
                            .into_any_element(),
                        ready: false,
                    },
                    None,
                    secret_verbs(true),
                ))
                .child(crate::ui::kit::secret_row(
                    "sink-secret-clear",
                    "Key override",
                    "The intake key for reports.",
                    crate::ui::kit::SecretState::Clearing,
                    None,
                    secret_verbs(true),
                ))
                .child(crate::ui::kit::secret_row(
                    "sink-secret-none",
                    "Key override",
                    "The intake key for reports.",
                    crate::ui::kit::SecretState::Read {
                        set: false,
                        source: None,
                    },
                    None,
                    secret_verbs(false),
                ))
                .into_any_element(),
        ),
    );

    // detail_page, clamped to the body of a 640-high dialog, and requires_record.
    let height = theme::dialog_detail_height(640., 0.);
    theme::set_detail_height(Some(height));
    let page = detail_page(
        "sink-kit-detail",
        &["Tools", "build-and-test"],
        |_, _, _| {},
        None,
        (0..12)
            .map(|ix| {
                form_group(
                    &format!("Group {}", ix + 1),
                    vec![mono("A field in the group.", theme::text_muted()).into_any_element()],
                )
            })
            .collect(),
        detail_footer(
            "sink-kit-detail",
            true,
            "",
            None,
            |_, _, _| {},
            |_, _, _| {},
        ),
    );
    // form_page: a draft form with its pinned footer, and the leave guard's question in it.
    let draft = |id: &str, footer: AnyElement| {
        crate::ui::kit::form_page(
            id,
            None,
            vec![
                mono(
                    "The name, the colour and the initials.",
                    theme::text_muted(),
                )
                .into_any_element(),
            ],
            footer,
        )
    };
    let draft_page = draft(
        "sink-kit-draft",
        crate::ui::kit::draft_footer(
            "sink-kit-draft",
            "Create project",
            false,
            "Give the project a name first.",
            |_, _, _| {},
            |_, _, _| {},
        ),
    );
    let discard_page = draft(
        "sink-kit-discard",
        crate::ui::kit::discard_confirm("sink-kit-discard", |_, _, _| {}, |_, _, _| {}),
    );
    // The specimen is no drill-in of a dialog: it leaves neither its height nor its Back behind.
    theme::set_detail_height(None);
    crate::ui::kit::clear_detail_back(window);
    let forms = labelled(
        "form_page + draft_footer · discard_confirm",
        div()
            .flex()
            .gap_3()
            .child(settings_box(320., Some(height), draft_page))
            .child(settings_box(320., Some(height), discard_page))
            .into_any_element(),
    );
    let detail = labelled(
        "detail_page · in a 640-high dialog, footer pinned",
        settings_box(520., Some(height), page),
    );
    let gate = labelled(
        "requires_record",
        settings_box(
            320.,
            None,
            div()
                .px_3()
                .child(requires_record(|_, _, _| {}))
                .into_any_element(),
        ),
    );

    let mut children = bars;
    children.push(row(vec![split, long_row, marked_row, lines]));
    children.extend(lists);
    children.push(row(vec![banners, committed]));
    children.push(row(vec![secrets]));
    children.push(row(vec![detail, gate]));
    children.push(forms);
    group(
        "Settings kit",
        "The furniture every settings section is built from: a pinned section bar, a nav with a \
         pinned search, a record list, one-line rows with a status line under them, scoped \
         banners, a row's commit status, a drill-in page clamped to the dialog, and the pointer \
         a project section draws before the project exists.",
        children,
    )
}
