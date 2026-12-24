//! The size controls, drawn once and used twice.
//!
//! The status bar's popover and the Size settings section offer the *same* two sliders and the
//! *same* row of preset pills — and the popover carries the Appearance section's text-brightness
//! pills too, built here for the same reason. They are built here rather than written out in both places — the
//! discipline `_docs/inbox/partial/component-reuse-proposal.md` argues for, and the reason a change to
//! either control is one edit.
//!
//! **No number, no unit and no `px` appears in any of it.** The old status-bar dropdown said
//! `13 px` and moved four unrelated surfaces; what replaced it says *smaller* and *larger* with
//! two icons and a track, because a size is chosen by eye. The pills carry names, which are the
//! only words on the panel.

use std::rc::Rc;

use gpui::{
    AnyElement, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::app::AppState;
use crate::state::{MenuId, SizePrompt};
use crate::theme;
use crate::ui::handler;
use crate::ui::kit::{
    KubiqIcon, ListHeader, RowAction, Slider, Width, choice_group, choice_pill, ghost_button,
    list_row, popover, primary_button_if, prompt_modal, record_list, row_action,
    row_delete_confirm, section_label, state_chip, text_field,
};

/// How wide the popover draws. Wide enough that a slider has a track worth dragging and the four
/// preset names sit on one line at the default scale.
const PANEL_WIDTH: f32 = 260.;

/// The row of preset pills, one lit — or none, when the axes spell no preset and the trigger
/// reads *Custom*.
///
/// `prefix` namespaces the element ids, because the popover and the settings page can both be on
/// screen and a duplicated id is a row that answers for the other one.
pub fn preset_pills(
    app: &AppState,
    prefix: &'static str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let active = app.active_size_preset().map(|preset| preset.name);
    let pills: Vec<AnyElement> = app
        .size_presets()
        .into_iter()
        .map(|preset| {
            let lit = active.as_deref() == Some(preset.name.as_str());
            let label: SharedString = preset.name.clone().into();
            choice_pill(
                ElementId::Name(format!("{prefix}-preset-{}", preset.name).into()),
                label,
                lit,
                cx.listener(move |this, _, window, cx| this.apply_size_preset(&preset, window, cx)),
            )
            .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(pills)
        .into_any_element()
}

/// The UI-scale slider: every dimension in the window, small window to large window.
pub fn interface_slider(app: &AppState, id: &'static str) -> AnyElement {
    Slider::new(
        id,
        &app.ui_scale_slider,
        "How big the whole window is drawn \u{2014} every row, every icon and the text with them",
    )
    .leading(KubiqIcon::SizeInterfaceSmall)
    .trailing(KubiqIcon::SizeInterfaceLarge)
    .into_any_element()
}

/// The text-ratio slider: type only, within that window.
pub fn text_slider(app: &AppState, id: &'static str) -> AnyElement {
    Slider::new(
        id,
        &app.text_ratio_slider,
        "How big text is drawn inside that window \u{2014} denser or airier type, same furniture",
    )
    .leading(KubiqIcon::SizeTextSmall)
    .trailing(KubiqIcon::SizeTextLarge)
    .into_any_element()
}

/// The text-brightness pills: every text token in the window brighter or dimmer, on the four
/// shades the markdown reading options offer — `Primary` is the palette as written. Shared by the
/// popover and the Appearance settings section; `prefix` namespaces the ids as in
/// [`preset_pills`].
pub fn brightness_pills(prefix: &'static str, cx: &mut Context<AppState>) -> AnyElement {
    let current = theme::text_brightness();
    let levels = crate::state::editor::TextShade::ALL;
    let labels: Vec<(&str, Option<&str>)> =
        levels.iter().map(|level| (level.label(), None)).collect();
    let view = cx.entity();
    choice_group(
        ElementId::Name(format!("{prefix}-brightness").into()),
        &labels,
        levels
            .iter()
            .position(|level| *level == current)
            .unwrap_or(usize::MAX),
        true,
        crate::ui::indexed(&view, move |this, ix, _, cx| {
            if let Some(level) = levels.get(ix) {
                this.set_text_brightness(*level, cx);
            }
        }),
    )
    .into_any_element()
}

/// What the popover's trigger says on hover: the preset the axes spell, or *Custom*.
pub fn trigger_tooltip(app: &AppState) -> String {
    match app.active_size_preset() {
        Some(preset) => format!("Size \u{2014} {}", preset.name),
        None => "Size \u{2014} Custom".to_string(),
    }
}

/// The anchored panel the status bar's trigger opens.
///
/// **Not a modal**: no scrim, nothing behind it is occluded, and it is peeled by the same Escape
/// and the same outside click every other menu is — it is `MenuId::Size`, so `cancel_dialog`
/// already has it and it needs no rung of its own. It is drawn upward, because the strip it hangs
/// from is the bottom of the window.
pub fn panel(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();

    popover(
        ElementId::Name("size-popover".into()),
        px(PANEL_WIDTH),
        Some("size-popover"),
        Some(Rc::new(handler(&view, |this, _, cx| this.close_menu(cx)))),
        vec![
            div()
                .px_2()
                .pt_1()
                .child(section_label("presets"))
                .into_any_element(),
            div()
                .px_2()
                .pb_1()
                .child(preset_pills(app, "size-popover", cx))
                .into_any_element(),
            div()
                .px_2()
                .py_1()
                .child(interface_slider(app, "size-popover-interface"))
                .into_any_element(),
            div()
                .px_2()
                .py_1()
                .child(text_slider(app, "size-popover-text"))
                .into_any_element(),
            div()
                .px_2()
                .pt_1()
                .child(section_label("text brightness"))
                .into_any_element(),
            div()
                .px_2()
                .pb_1()
                .child(brightness_pills("size-popover", cx))
                .into_any_element(),
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_1()
                .pt_1()
                .child(ghost_button(
                    "size-popover-save",
                    None,
                    "Save preset\u{2026}",
                    cx.listener(|this, _, window, cx| this.ask_size_preset_name(window, cx)),
                ))
                .child(ghost_button(
                    "size-popover-reset",
                    None,
                    "Reset",
                    cx.listener(|this, _, window, cx| this.reset_size(window, cx)),
                ))
                .into_any_element(),
        ],
    )
}

/// Whether the popover is up.
pub fn is_open(app: &AppState) -> bool {
    app.workbench.open_menu == Some(MenuId::Size)
}

/// The name prompt the popover's *Save preset…* raises. The settings list renames a preset in
/// its own row ([`preset_list`]), so a rename draws nothing here.
pub fn name_prompt(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(prompt @ SizePrompt::Save) = app.workbench.size_prompt.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let value = app.size_name_input.read(cx).value().to_string();
    let enabled = crate::app::size_name_valid(&value, &prompt);

    prompt_modal(
        "size-preset-name",
        "Save size preset",
        Some(
            "The two sliders as they stand, under a name. A name already in use is replaced \
             rather than doubled, and a preset carries no palette \u{2014} only the two sizes.",
        ),
        "Name",
        &app.size_name_input,
        "Save",
        enabled,
        handler(&view, |this, _, cx| this.confirm_size_prompt(cx)),
        handler(&view, |this, _, cx| this.close_size_prompt(cx)),
        window,
        cx,
    )
}

/// The Size section's preset list: every preset, built-in and saved. A row applies its preset,
/// and a preset the user saved can also be renamed and deleted. Saving the current size is the
/// status bar's size control, not a verb here.
pub fn preset_list(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let presets = app.size_presets();
    let active = app.active_size_preset().map(|preset| preset.name);
    let pending = app.workbench.settings.row_confirm.clone();
    let count = presets.len();
    let rows: Vec<AnyElement> = presets
        .into_iter()
        .map(|preset| {
            let name = preset.name.clone();
            let lit = active.as_deref() == Some(name.as_str());
            let saved = app.size_preset_is_saved(&name);
            let delete_key = format!("app-settings-size-delete-{name}");
            let apply = preset.clone();
            // Only the active preset is marked. A click on the row applies a preset.
            let chips = if lit {
                vec![state_chip("Active", theme::accent(), 1.0).into_any_element()]
            } else {
                Vec::new()
            };
            let mut actions: Vec<AnyElement> = Vec::new();
            let renaming = matches!(
                &app.workbench.size_prompt,
                Some(SizePrompt::Rename { name: old }) if *old == name
            );
            if saved && renaming {
                let value = app.size_name_input.read(cx).value().to_string();
                let prompt = SizePrompt::Rename { name: name.clone() };
                let ready = crate::app::size_name_valid(&value, &prompt);
                actions = vec![
                    text_field(
                        ElementId::Name(format!("app-settings-size-rename-{name}-field").into()),
                        &app.size_name_input,
                        Width::Fixed(px(theme::scaled(180.))),
                        window,
                        cx,
                    )
                    .into_any_element(),
                    ghost_button(
                        ElementId::Name(format!("app-settings-size-rename-{name}-cancel").into()),
                        None,
                        "Cancel",
                        cx.listener(|this, _, _, cx| this.close_size_prompt(cx)),
                    )
                    .into_any_element(),
                    primary_button_if(
                        ElementId::Name(format!("app-settings-size-rename-{name}-save").into()),
                        None,
                        "Save",
                        ready,
                        "Type a new name first",
                        cx.listener(|this, _, _, cx| this.confirm_size_prompt(cx)),
                    )
                    .into_any_element(),
                ];
            } else if saved && pending.as_deref() == Some(delete_key.as_str()) {
                let forget = name.clone();
                actions.push(row_delete_confirm(
                    &delete_key,
                    "this preset",
                    cx.listener(move |this, _, _, cx| {
                        this.keep_row(cx);
                        this.delete_size_preset(&forget, cx)
                    }),
                    cx.listener(|this, _, _, cx| this.keep_row(cx)),
                ));
            } else if saved {
                let rename = name.clone();
                actions.push(
                    row_action(
                        ElementId::Name(format!("app-settings-size-rename-{name}").into()),
                        RowAction::Rename,
                        cx.listener(move |this, _, window, cx| {
                            // The row's own click applies the preset: this one is not that.
                            cx.stop_propagation();
                            this.ask_size_preset_rename(rename.clone(), window, cx)
                        }),
                    )
                    .tip("Rename")
                    .into_any_element(),
                );
                actions.push(
                    row_action(
                        ElementId::Name(delete_key.clone().into()),
                        RowAction::Delete,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.ask_row_delete(delete_key.clone(), cx)
                        }),
                    )
                    .into_any_element(),
                );
            }
            let row = list_row(
                ElementId::Name(format!("app-settings-size-row-{name}").into()),
                &name,
                if saved { "Saved" } else { "Built in" },
                chips,
                actions,
            );
            div()
                .id(ElementId::Name(
                    format!("app-settings-size-preset-{name}").into(),
                ))
                .w(gpui::relative(1.))
                .cursor_pointer()
                .child(row)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.apply_size_preset(&apply, window, cx)
                }))
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(record_list(
            "app-settings-size-presets",
            ListHeader {
                title: "Presets".into(),
                count,
                filter: None,
                add: None,
            },
            rows,
            div().into_any_element(),
        ))
        .child(
            div()
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta))
                .text_color(theme::text_muted())
                .child("Save the current size from the size control in the status bar."),
        )
        .into_any_element()
}

/// A slider in a settings row, at the width every control on that page is given, with its value
/// as a percentage beside it.
pub fn settings_slider(control: AnyElement, value: f32) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .child(div().w(px(theme::scaled(220.))).flex_none().child(control))
        .child(
            div()
                .w(px(theme::scaled(40.)))
                .flex_none()
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta))
                .text_color(theme::text_muted())
                .child(SharedString::from(format!("{:.0}%", value * 100.0))),
        )
        .into_any_element()
}
