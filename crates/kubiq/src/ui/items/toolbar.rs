//! The two rows over the work items: which providers, what can be started, and the filters.

use std::rc::Rc;

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::IconName;
use kubiq_proto::providers::{CycleFilter, FieldKind};

use super::parts::{assignee_filter, click, muted, provider_selector, segments};
use crate::app::AppState;
use crate::state::items::{ItemsLayout, WorkMenu, age};
use crate::state::items_dialogs::BrowseFor;
use crate::theme;
use crate::ui::kit::{
    Picker, PickerStyle, Width, ghost_button, icon_button, removable_tag, text_field,
};
use crate::ui::{eid, handler, indexed};

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let choice = app.items_choice(cx);
    let offered = app.trackers();
    let one = app.only(&choice).cloned();
    let shown = choice.shown(&offered);
    let picked: Vec<_> = choice
        .providers
        .iter()
        .copied()
        .filter(|id| offered.contains(id))
        .collect();

    let read = match app.items.list.read_at() {
        Some(at) => match age(at, chrono::Utc::now()).as_str() {
            "now" => "Refresh now. It was read a moment ago.".to_string(),
            ago => format!("Refresh now. It was read {ago} ago."),
        },
        None => "Refresh now".to_string(),
    };
    let first = row()
        .child(provider_selector(
            app,
            "items-provider",
            &offered,
            &picked,
            |id| app.items.list.parts.get(&id)?.trouble.clone(),
            Rc::new(|this, id, cx| this.toggle_items_provider(false, id, cx)),
            &view,
        ))
        .child(div().flex_1().min_w(px(0.)))
        .child(ghost_button(
            "items-browse",
            Some(IconName::Search),
            "Browse\u{2026}",
            click(&view, |this, window, cx| {
                this.browse_items(BrowseFor::Open, window, cx)
            }),
        ))
        // With every provider view only there is nowhere to make one.
        .children((!app.makers().is_empty()).then(|| {
            ghost_button(
                "items-new",
                Some(IconName::Plus),
                "New item",
                click(&view, |this, window, cx| this.open_new_item(window, cx)),
            )
        }))
        .child(icon_button(
            "items-refresh",
            IconName::RefreshCw,
            read,
            false,
            click(&view, |this, _, cx| this.refresh_work_now(cx)),
        ))
        .child(icon_button(
            "items-settings",
            IconName::Settings,
            "Project provider settings",
            false,
            click(&view, |this, _, cx| this.open_providers_settings(cx)),
        ));

    let layout = ItemsLayout::ALL
        .iter()
        .position(|one| *one == choice.layout)
        .unwrap_or(0);
    let labels = ItemsLayout::ALL.map(|one| one.label().to_string());
    let whose = choice.whose(one.as_ref());
    let second = row()
        .children(app.items.inputs.as_ref().map(|inputs| {
            div().w(px(220.)).child(text_field(
                "items-search",
                &inputs.search,
                Width::Fill,
                window,
                cx,
            ))
        }))
        .child(assignee_filter(
            app, false, &whose, shown, &view, window, cx,
        ))
        .child(cycle(app, false, choice.cycle(one.as_ref()), cx))
        .children(fields(app, cx))
        .child(div().flex_1().min_w(px(0.)))
        .child(segments(
            "items-layout",
            &labels,
            layout,
            indexed(&view, |this, at, _, cx| {
                this.set_items_layout(ItemsLayout::ALL[at], cx)
            }),
        ));

    div()
        .flex()
        .flex_col()
        .flex_none()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .py_1p5()
        .gap_1p5()
        .child(first)
        .child(second)
        .into_any_element()
}

/// A row that folds onto a second line in a narrow window, so no control is out of reach.
fn row() -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
}

/// *Current* or *Any*, under the provider's own word for it.
pub fn cycle(
    app: &AppState,
    browse: bool,
    picked: CycleFilter,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let choice = match (&app.items.dialog, browse) {
        (Some(crate::state::items_dialogs::ItemsDialog::Browse(held)), true) => held.choice.clone(),
        _ => app.items_choice(cx),
    };
    let word = app
        .only(&choice)
        .and_then(|binding| app.providers.info(binding))
        .map_or_else(
            || "Cycle".to_string(),
            |info| info.traits.words.cycle.clone(),
        );
    let menu = WorkMenu::Cycle(browse);
    let picker = Picker::new(
        if browse {
            "browse-cycle"
        } else {
            "items-cycle"
        },
        if picked == CycleFilter::Any {
            "Any"
        } else {
            "Current"
        },
    )
    .items(["Current", "Any"])
    .selected(usize::from(picked == CycleFilter::Any))
    .style(PickerStyle::Chip)
    .open(app.work_menu_open(menu))
    .on_toggle(handler(&view, move |this, _, cx| {
        this.open_work_menu(menu, cx)
    }))
    .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
    .on_pick(indexed(&view, move |this, at, _, cx| {
        this.close_menu(cx);
        let cycle = if at == 0 {
            CycleFilter::Current
        } else {
            CycleFilter::Any
        };
        this.set_items_cycle(browse, cycle, cx)
    }));
    let picker = if browse { picker.above_modal() } else { picker };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(muted(format!("{word}:")))
        .child(picker)
        .into_any_element()
}

/// The custom fields that filter. They belong to one provider, so with several there are none.
fn fields(app: &AppState, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let view = cx.entity();
    let choice = app.items_choice(cx);
    let Some(binding) = app.only(&choice) else {
        return Vec::new();
    };
    let Some(described) = app.items.described.get(&binding.id) else {
        return Vec::new();
    };
    let offered: Vec<(String, String, Vec<String>)> = described
        .fields
        .iter()
        .filter(|field| {
            binding
                .setup
                .fields
                .get(&field.key)
                .is_some_and(|held| held.filter)
        })
        .map(|field| {
            let values = if field.kind == FieldKind::Bool && field.values.is_empty() {
                vec!["true".to_string(), "false".to_string()]
            } else {
                field.values.clone()
            };
            (field.key.clone(), field.label.clone(), values)
        })
        // A field with no list of values has nothing to pick from.
        .filter(|(_, _, values)| !values.is_empty())
        .collect();
    let mut out: Vec<AnyElement> = app
        .items
        .fields
        .iter()
        .map(|(key, value)| {
            let label = offered
                .iter()
                .find(|(held, ..)| held == key)
                .map_or(key.as_str(), |(_, label, _)| label);
            let remove = key.clone();
            removable_tag(
                eid("items-field", key),
                eid("items-field-off", key),
                format!("{label}: {value}"),
                format!("{label}: {value}"),
                theme::accent_soft(),
                theme::accent(),
                theme::text(),
                false,
                |_, _, _| {},
                click(&view, move |this, _, cx| {
                    this.items.filtering = Some(remove.clone());
                    this.filter_items_field(None, cx);
                }),
            )
            .into_any_element()
        })
        .collect();
    if offered.is_empty() {
        return out;
    }
    let picking = app.items.filtering.as_ref().and_then(|key| {
        offered
            .iter()
            .find(|(held, ..)| held == key)
            .filter(|_| app.work_menu_open(WorkMenu::FilterValue))
    });
    let picker = match picking {
        Some((_, label, values)) => {
            let picked = values.clone();
            Picker::new("items-filter-value", label.clone())
                .items(values.clone())
                .open(true)
                .on_pick(indexed(&view, move |this, at, _, cx| {
                    this.close_menu(cx);
                    this.filter_items_field(picked.get(at).cloned(), cx);
                }))
        }
        None => {
            let keys: Vec<String> = offered.iter().map(|(key, ..)| key.clone()).collect();
            Picker::new("items-filter", "+ Filter")
                .items(offered.iter().map(|(_, label, _)| label.clone()))
                .open(app.work_menu_open(WorkMenu::Filter))
                .on_pick(indexed(&view, move |this, at, _, cx| {
                    this.items.filtering = keys.get(at).cloned();
                    this.open_menu(
                        crate::state::workbench::MenuId::Work(WorkMenu::FilterValue),
                        cx,
                    );
                }))
        }
    };
    out.push(
        picker
            .style(PickerStyle::Chip)
            .on_toggle(handler(&view, |this, _, cx| {
                this.open_work_menu(WorkMenu::Filter, cx)
            }))
            .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
            .into_any_element(),
    );
    out
}
