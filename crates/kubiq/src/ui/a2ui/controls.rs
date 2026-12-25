//! The controls of the catalog: `IconButton`, `Select` and `Segmented`.
//!
//! Each one is a kit control. What is here is the reading of a payload's options and the order of
//! the two things a choice does: it writes the value, and then it fires `onChange`, so the model
//! an agent receives with the event already has the choice in it.

use std::cell::Cell;

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, App, IntoElement, ParentElement, SharedString, Styled, Window, div, px};
use serde_json::{Map, Value, json};

use crate::state::a2ui::data;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{self, ButtonStyle, Picker, PickerStyle, choice_group};

use super::icons;
use super::registry::ExtCtx;

/// A context of named values.
pub(super) fn context<const N: usize>(entries: [(&str, Value); N]) -> Map<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

pub(super) fn icon_button(ext: &ExtCtx) -> AnyElement {
    let name = ext.text("icon");
    let tip = match ext.text("label") {
        label if label.is_empty() => name.clone(),
        label => label,
    };
    let click = ext.event("onClick");
    let on_click = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
        if let Some(click) = &click {
            click(Map::new(), window, cx);
        }
    };
    let toned = ext.props.contains_key("tone");
    if ext.flag("disabled") {
        let reason = ext.text("disabledReason");
        return match icons::icon(&name) {
            Some(icon) => {
                let tip = if reason.is_empty() { tip } else { reason };
                kit::icon_button_if(ext.eid("icon"), icon, tip, false, on_click)
            }
            None => {
                let (id, ghost) = (ext.eid("icon"), ButtonStyle::Ghost);
                kit::text_button_if(id, ghost, None, tip, false, reason, on_click)
            }
        }
        .into_any_element();
    }
    match icons::icon(&name) {
        Some(icon) => {
            let active = ext.flag("active");
            match toned {
                true => {
                    let tone = ext.tone("tone");
                    kit::icon_button_toned(ext.eid("icon"), icon, tip, tone.ink, on_click)
                        .when(active, |this| this.bg(tone.soft))
                }
                false => kit::icon_button(ext.eid("icon"), icon, tip, active, on_click),
            }
            .into_any_element()
        }
        None => kit::text_button(ext.eid("icon"), ButtonStyle::Ghost, None, tip, on_click)
            .into_any_element(),
    }
}

/// The options of a choice: `{label, value}` each, or a bare value that is its own label.
fn options(ext: &ExtCtx) -> Vec<(String, Value)> {
    let read = |option: &Value| match option.get("value") {
        Some(value) => {
            let label = option.get("label").map(data::text);
            (label.unwrap_or_else(|| data::text(value)), value.clone())
        }
        None => (data::text(option), option.clone()),
    };
    let options = ext.value("options");
    options
        .as_array()
        .map(|options| options.iter().map(read).collect())
        .unwrap_or_default()
}

/// The place of the held value in the options. A model may hold `"5"` where the option says `5`.
fn chosen(ext: &ExtCtx, options: &[(String, Value)]) -> Option<usize> {
    let held = data::text(&ext.held("value"));
    options
        .iter()
        .position(|(_, value)| data::text(value) == held)
}

/// Write the choice, then say so.
fn choose(
    ext: &ExtCtx,
    options: &[(String, Value)],
) -> impl Fn(usize, &mut Window, &mut App) + 'static {
    let values: Vec<Value> = options.iter().map(|(_, value)| value.clone()).collect();
    let (hold, changed) = (ext.hold("value"), ext.event("onChange"));
    move |index, window, cx| {
        let Some(value) = values.get(index) else {
            return;
        };
        hold(value.clone(), window, cx);
        if let Some(changed) = &changed {
            changed(context([("value", value.clone())]), window, cx);
        }
    }
}

pub(super) fn select(ext: &ExtCtx) -> AnyElement {
    let options = options(ext);
    let picked = chosen(ext, &options);
    let label = match picked {
        Some(index) => options[index].0.clone(),
        None => match ext.text("placeholder") {
            hint if hint.is_empty() => "Choose\u{2026}".to_string(),
            hint => hint,
        },
    };
    let open = ext.remembered::<Cell<bool>>();
    let set = |to: bool| {
        let (open, redraw) = (open.clone(), ext.redraw());
        move |window: &mut Window, cx: &mut App| {
            open.set(to);
            redraw(window, cx);
        }
    };
    let pick = {
        let (choose, close) = (choose(ext, &options), set(false));
        move |index: usize, window: &mut Window, cx: &mut App| {
            close(window, cx);
            choose(index, window, cx);
        }
    };
    let mut picker = Picker::new(ext.eid("select"), label)
        .items(options.iter().map(|(label, _)| label.as_str()))
        .style(PickerStyle::Field)
        .ground(theme::surface_raised())
        .open(open.get())
        .on_toggle(set(true))
        .on_pick(pick)
        .on_dismiss(set(false));
    if let Some(index) = picked {
        picker = picker.selected(index);
    }
    let width = ext.number("width").unwrap_or(180.0).clamp(60.0, 2000.0) as f32;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .max_w_full()
        .gap_1()
        .w(px(theme::scaled(width)))
        .children(caption(ext.text("label")))
        .child(picker)
        .into_any_element()
}

pub(super) fn segmented(ext: &ExtCtx) -> AnyElement {
    let options = options(ext);
    // Past the end is no choice at all, which is what a value outside the options is.
    let picked = chosen(ext, &options).unwrap_or(usize::MAX);
    let shown: Vec<(&str, Option<&str>)> = options
        .iter()
        .map(|(label, _)| (label.as_str(), None))
        .collect();
    let label = ext.text("label");
    div()
        .flex()
        .flex_col()
        .flex_none()
        .max_w_full()
        .when(!label.is_empty(), |this| this.gap_1())
        .children(caption(label))
        .child(choice_group(
            ext.eid("segmented"),
            &shown,
            picked,
            true,
            choose(ext, &options),
        ))
        .into_any_element()
}

/// The label over a control, in the size every labelled input of a surface has.
pub(super) fn caption(label: String) -> Option<AnyElement> {
    (!label.is_empty()).then(|| {
        div()
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_muted())
            .child(SharedString::from(label))
            .into_any_element()
    })
}

/// The JSON of a place in a list.
pub(super) fn place(index: usize) -> Value {
    json!(index)
}
