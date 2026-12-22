//! The properties of an item, each one a control that follows its right.

use gpui::{
    AnyElement, Context, Focusable as _, IntoElement, ParentElement, SharedString, Styled, Window,
    div, px,
};
use kubiq_proto::providers::{
    Action, FieldInfo, FieldKind, ItemView, ItemWrite, Right, StandardField,
};

use super::parts::{self, chip, click, faint};
use crate::app::AppState;
use crate::state::items::WorkMenu;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{MultiPicker, Picker, PickerStyle, Width, ghost_button, text_field};
use crate::ui::providers::{category_colour, category_cue};
use crate::ui::{eid, handler, indexed};

/// One line of the properties: the name, the value or its control, and a note under it.
fn property(name: impl Into<SharedString>, value: AnyElement, note: Option<String>) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap_2()
        .child(
            parts::text(
                name,
                theme::text_muted(),
                theme::font(Family::Chrome, Role::Label),
            )
            .w(px(104.))
            .flex_none()
            .pt(px(4.)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_start()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(24.))
                .justify_center()
                .gap_0p5()
                .child(value)
                .children(note.map(faint)),
        )
        .into_any_element()
}

fn plain(value: impl Into<SharedString>) -> AnyElement {
    parts::text(
        value,
        theme::text(),
        theme::font(Family::Chrome, Role::Label),
    )
    .into_any_element()
}

/// The reason under a control that is off, or whom the control asks about.
pub fn right_note(right: &Right) -> Option<String> {
    match right {
        Right::Denied(why) => Some(why.clone()),
        Right::Ask(who) => Some(format!("Asks first \u{b7} {who}")),
        _ => None,
    }
}

pub fn properties(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let facts = &view.item.facts;
    let binding = app.binding(view.provider);
    let info = binding.and_then(|held| app.providers.info(held));
    let mut rows = vec![
        state(app, view, still, cx),
        assignee(app, view, still, window, cx),
    ];
    if let Some(cycle) = &facts.cycle {
        let word = info.map_or("Cycle", |info| info.traits.words.cycle.as_str());
        let mut value = cycle.name.clone();
        if let Some(due) = cycle.due.map(|due| due.to_string())
            && due != value
        {
            value.push_str(&format!(" \u{b7} until {due}"));
        }
        rows.push(property(word.to_string(), plain(value), None));
    }
    let fields = app
        .items
        .described
        .get(&view.provider)
        .map(|described| described.fields.as_slice())
        .unwrap_or_default();
    let setup = binding.map(|held| &held.setup);
    for standard in StandardField::ALL {
        let value = match standard {
            StandardField::Area => facts.area.clone(),
            StandardField::Estimate => facts.estimate.clone(),
            StandardField::Priority => facts.priority.as_ref().map(|one| one.name.clone()),
        };
        // A custom field can stand for a standard one. A write goes to that field.
        let filling = fields.iter().enumerate().find(|(_, field)| {
            setup
                .and_then(|setup| setup.fields.get(&field.key))
                .is_some_and(|held| held.fills == Some(standard))
        });
        match (filling, value) {
            (Some((at, field)), value) => {
                let value = value
                    .or_else(|| facts.fields.get(&field.key).cloned())
                    .unwrap_or_default();
                rows.push(custom(
                    app,
                    view,
                    standard.label(),
                    (at, field),
                    value,
                    Some(format!("From the custom field {}", field.label)),
                    still,
                    window,
                    cx,
                ));
            }
            (None, Some(value)) if !value.is_empty() => {
                rows.push(property(standard.label(), plain(value), None))
            }
            _ => {}
        }
    }
    if !view.item.labels.is_empty() {
        rows.push(property(
            "Labels",
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(
                    view.item
                        .labels
                        .iter()
                        .map(|label| chip(label.clone(), theme::text_muted())),
                )
                .into_any_element(),
            None,
        ));
    }
    for (at, field) in fields.iter().enumerate() {
        let shown = setup
            .and_then(|setup| setup.fields.get(&field.key))
            .is_some_and(|held| held.detail && held.fills.is_none());
        if shown {
            let value = facts.fields.get(&field.key).cloned().unwrap_or_default();
            rows.push(custom(
                app,
                view,
                &field.label,
                (at, field),
                value,
                None,
                still,
                window,
                cx,
            ));
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .children(rows)
        .into_any_element()
}

fn state(app: &AppState, view: &ItemView, still: bool, cx: &mut Context<AppState>) -> AnyElement {
    let entity = cx.entity();
    let right = view.rights.of(Action::State);
    let category = view.state.category;
    let why = view.state.derived.clone();
    if still || !right.usable() || view.states.is_empty() {
        let note = right_note(right).filter(|_| !still).or(why);
        return property(
            "State",
            category_cue(category, &view.state.name).into_any_element(),
            note,
        );
    }
    let at = view.re();
    let options = view.states.clone();
    let current = options.iter().position(|one| one.id == view.state.id);
    let shut: Vec<usize> = options
        .iter()
        .enumerate()
        .filter(|(at, one)| !one.reachable && Some(*at) != current)
        .map(|(at, _)| at)
        .collect();
    let mut notes: Vec<String> = Vec::new();
    notes.push(category.label().to_string());
    notes.extend(why);
    if !shut.is_empty() {
        notes.push("only the states this item can reach now".into());
    }
    notes.extend(right_note(right));
    let mut picker = Picker::new("item-state", view.state.name.clone())
        .items(options.iter().map(|one| one.name.clone()))
        .dots(
            options
                .iter()
                .map(|one| Some(category_colour(one.category))),
        )
        .disabled(shut)
        .style(PickerStyle::Chip)
        .open(app.work_menu_open(WorkMenu::State))
        .on_toggle(handler(&entity, |this, _, cx| {
            this.open_work_menu(WorkMenu::State, cx)
        }))
        .on_dismiss(handler(&entity, |this, _, cx| this.close_menu(cx)))
        .on_pick(indexed(&entity, move |this, picked, _, cx| {
            this.close_menu(cx);
            if let Some(one) = options.get(picked).filter(|_| Some(picked) != current) {
                this.write_item(at.clone(), ItemWrite::State(one.id.clone()), cx);
            }
        }));
    if let Some(current) = current {
        picker = picker.selected(current);
    }
    property(
        "State",
        picker.into_any_element(),
        (!notes.is_empty()).then(|| notes.join(" \u{b7} ")),
    )
}

fn assignee(
    app: &AppState,
    view: &ItemView,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let right = view.rights.of(Action::Assign);
    let held = &view.item.facts.people;
    let names = if held.is_empty() {
        plain("Unassigned")
    } else {
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(held.iter().map(|one| parts::person(one, true)))
            .into_any_element()
    };
    let Some(inputs) = app
        .items
        .inputs
        .as_ref()
        .filter(|_| !still && right.usable())
    else {
        let note = right_note(right).filter(|_| !still);
        return property("Assignee", names, note);
    };
    let query = inputs.person.read(cx).value().trim().to_lowercase();
    let mut offered = held.clone();
    for person in app.items.people.get(&view.provider).into_iter().flatten() {
        if !offered.iter().any(|one| one.id == person.id)
            && person.name.to_lowercase().contains(&query)
        {
            offered.push(person.clone());
        }
    }
    let at = view.re();
    let provider = at.provider;
    let take = at.clone();
    let focused = inputs.person.read(cx).focus_handle(cx).is_focused(window);
    let picker = MultiPicker::new("item-assignee", "Unassigned")
        .items(offered.iter().map(|one| one.name.clone()))
        .selected(0..held.len())
        .style(PickerStyle::Chip)
        .open(app.work_menu_open(WorkMenu::AssignTo))
        .search(&inputs.person, focused)
        .on_toggle(handler(&entity, move |this, window, cx| {
            this.open_people_menu(WorkMenu::AssignTo, vec![provider], window, cx)
        }))
        .on_dismiss(handler(&entity, |this, _, cx| this.close_menu(cx)))
        .on_pick(indexed(&entity, move |this, picked, _, cx| {
            this.close_menu(cx);
            if let Some(person) = offered.get(picked) {
                this.toggle_assignee(at.clone(), person.clone(), cx);
            }
        }));
    let mine = view.mine();
    property(
        "Assignee",
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(held.first().map(parts::avatar))
            .child(picker)
            .children((!mine).then(|| {
                ghost_button(
                    "item-take",
                    None,
                    "Assign to me",
                    click(&entity, move |this, _, cx| {
                        this.write_item(take.clone(), ItemWrite::AssignMe, cx)
                    }),
                )
            }))
            .into_any_element(),
        right_note(right),
    )
}

/// A custom field: a list for one with values, a text field for the others that can be written.
#[allow(clippy::too_many_arguments)]
fn custom(
    app: &AppState,
    view: &ItemView,
    label: &str,
    (ix, field): (usize, &FieldInfo),
    value: String,
    note: Option<String>,
    still: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let right = view.rights.of(Action::Field);
    let shown = if value.is_empty() {
        "\u{2014}".to_string()
    } else {
        value.clone()
    };
    let editable = !still && field.writable && right.usable();
    if !editable {
        let why = right_note(right).filter(|_| !still && field.writable);
        return property(label.to_string(), plain(shown), note.or(why));
    }
    let at = view.re();
    let key = field.key.clone();
    let menu = WorkMenu::Field(ix);
    let values = if field.kind == FieldKind::Bool && field.values.is_empty() {
        vec!["true".to_string(), "false".to_string()]
    } else {
        field.values.clone()
    };
    if matches!(field.kind, FieldKind::Choice | FieldKind::Bool) && !values.is_empty() {
        let mut picker = Picker::new(eid("item-field", ix), shown)
            .items(values.clone())
            .style(PickerStyle::Chip)
            .open(app.work_menu_open(menu))
            .on_toggle(handler(&entity, move |this, _, cx| {
                this.open_work_menu(menu, cx)
            }))
            .on_dismiss(handler(&entity, |this, _, cx| this.close_menu(cx)));
        if let Some(held) = values.iter().position(|one| *one == value) {
            picker = picker.selected(held);
        }
        let picker = picker.on_pick(indexed(&entity, move |this, picked, _, cx| {
            this.close_menu(cx);
            if let Some(value) = values.get(picked) {
                let write = ItemWrite::Field {
                    key: key.clone(),
                    value: value.clone(),
                };
                this.write_item(at.clone(), write, cx);
            }
        }));
        return property(label.to_string(), picker.into_any_element(), note);
    }
    let words = matches!(
        field.kind,
        FieldKind::Text | FieldKind::Number | FieldKind::Date
    );
    let Some(inputs) = app.items.inputs.as_ref().filter(|_| words) else {
        return property(label.to_string(), plain(shown), note);
    };
    if !app.work_menu_open(menu) {
        let edit = click(&entity, move |this, window, cx| {
            this.open_work_menu(menu, cx);
            if let Some(inputs) = &this.items.inputs {
                let field = inputs.value.clone();
                let value = value.clone();
                field.update(cx, |state, cx| {
                    state.set_value(value, window, cx);
                    state.focus(window, cx);
                });
            }
        });
        return property(
            label.to_string(),
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(plain(shown))
                .child(ghost_button(eid("item-field-edit", ix), None, "Edit", edit))
                .into_any_element(),
            note,
        );
    }
    property(
        label.to_string(),
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().min_w(px(0.)).child(text_field(
                eid("item-field-text", ix),
                &inputs.value,
                Width::Fill,
                window,
                cx,
            )))
            .child(ghost_button(
                eid("item-field-save", ix),
                None,
                "Save",
                click(&entity, move |this, _, cx| {
                    let value = this
                        .items
                        .inputs
                        .as_ref()
                        .map(|inputs| inputs.value.read(cx).value().trim().to_string())
                        .unwrap_or_default();
                    this.close_menu(cx);
                    let write = ItemWrite::Field {
                        key: key.clone(),
                        value,
                    };
                    this.write_item(at.clone(), write, cx);
                }),
            ))
            .into_any_element(),
        note,
    )
}
