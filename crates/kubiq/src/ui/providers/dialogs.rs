//! The two dialogs over the project settings: *Add project provider*, and *Explore*.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use kubiq_proto::ids::ConnectionId;

use super::{Choice, click, faint};
use crate::app::AppState;
use crate::state::Layer;
use crate::state::providers::named;
use crate::state::providers_page::{ExploreTab, ProvidersMenu};
use crate::state::settings::Status;
use crate::theme::{self, Family, Role};
use crate::ui::dismiss;
use crate::ui::kit::{
    Tab, ghost_button, label_block, loading, modal, modal_note, modal_sized, mono,
    primary_button_if, settings_search, status_line, tab_strip,
};

/// Rows the Explore dialog draws at most. It is for looking, and the filter finds the rest.
const EXPLORE_ROWS: usize = 200;

/// *Add project provider*: only the connection. Everything else is on the draft's own page.
pub fn add_dialog(
    app: &AppState,
    picked: Option<ConnectionId>,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let offered = app
        .providers
        .connections(&app.workbench.settings.host.connections);
    let ids: Vec<ConnectionId> = offered.iter().map(|one| one.id).collect();
    let mut items: Vec<String> = offered
        .iter()
        .map(|one| named(one.provider.label(), &one.label))
        .collect();
    items.push("New connection\u{2026}".into());
    let selected = ids.iter().position(|id| Some(*id) == picked);
    let choice = Choice {
        id: "providers-add-connection".into(),
        menu: ProvidersMenu::AddConnection,
        unset: "Choose\u{2026}",
        items,
        selected,
        search: false,
    }
    .draw(app, &view, move |this, at, window, cx| match ids.get(at) {
        Some(id) => this.pick_add_connection(*id, cx),
        None => this.new_provider_connection(window, cx),
    });
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(modal_note(
            "Pick the connection. The project provider starts as a draft: configure it, test it, \
             then activate it.",
        ))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(label_block("Connection", ""))
                .child(choice),
        )
        .into_any_element();
    let footer = div()
        .w_full()
        .flex()
        .items_center()
        .justify_end()
        .gap_2()
        .child(ghost_button(
            "providers-add-cancel",
            None,
            "Cancel",
            click(&view, |this, _, cx| this.close_add_provider(cx)),
        ))
        .child(primary_button_if(
            "providers-add-create",
            None,
            "Create draft",
            picked.is_some(),
            "Choose a connection first",
            click(&view, move |this, _, cx| {
                if let Some(id) = picked {
                    this.create_provider_draft(id, cx);
                }
            }),
        ))
        .into_any_element();
    modal(
        "providers-add-dialog",
        theme::accent(),
        "Add project provider",
        body,
        footer,
        dismiss(&view, Layer::ProviderAdd, |this, _, cx| {
            this.close_add_provider(cx)
        }),
        window,
    )
}

/// *Explore*: what the settings on the page give. It only reads.
pub fn explore_dialog(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(explore) = app.providers.explore.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let binding = &explore.binding;
    let info = app.providers.info(binding);
    let traits = info.map(|info| info.traits.clone()).unwrap_or_default();
    let tabs = explore.tabs(&traits);
    let active = tabs
        .iter()
        .position(|(tab, _)| *tab == explore.tab)
        .unwrap_or(0);
    let order: Vec<ExploreTab> = tabs.iter().map(|(tab, _)| *tab).collect();
    let strip = tab_strip(
        "providers-explore-tabs",
        tabs.into_iter().map(|(_, label)| Tab::new(label)).collect(),
        active,
        {
            let view = view.clone();
            move |at, _, cx| {
                if let Some(tab) = order.get(at).copied() {
                    view.update(cx, |this, cx| this.set_explore_tab(tab, cx));
                }
            }
        },
        None,
        None,
    );
    let typed = explore
        .filter
        .as_ref()
        .map(|input| input.read(cx).value().to_string())
        .unwrap_or_default();
    let list: AnyElement = if let Some(why) = &explore.refused {
        status_line(Status::Error, &why.to_string())
    } else if explore.found.is_none() {
        loading("providers-explore-loading", Some("Reading\u{2026}")).into_any_element()
    } else {
        let rows = explore.rows(&typed);
        if rows.is_empty() {
            faint(if typed.trim().is_empty() {
                "Nothing here."
            } else {
                "Nothing matches the filter."
            })
            .into_any_element()
        } else {
            let more = rows.len().saturating_sub(EXPLORE_ROWS);
            div()
                .flex()
                .flex_col()
                .children(rows.into_iter().take(EXPLORE_ROWS).map(explore_row))
                .children((more > 0).then(|| faint(&format!("{more} more. Use the filter."))))
                .into_any_element()
        }
    };
    let words = info.map_or(binding.provider.as_str(), |info| info.label);
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .size_full()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(faint(&format!(
                    "{words} \u{b7} {} \u{b7} read-only",
                    crate::state::providers_page::container_name(binding)
                )))
                .child(div().flex_1())
                .children(
                    explore
                        .filter
                        .as_ref()
                        .map(|input| div().w(px(280.)).child(settings_search(input, window, cx))),
                ),
        )
        .child(strip)
        .child(crate::ui::kit::scroll_area(
            div()
                .id("providers-explore-list")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(list),
        ))
        .into_any_element();
    let footer = div()
        .w_full()
        .flex()
        .justify_end()
        .child(ghost_button(
            "providers-explore-close",
            None,
            "Close",
            click(&view, |this, _, cx| this.close_explore(cx)),
        ))
        .into_any_element();
    modal_sized(
        "providers-explore",
        theme::accent(),
        900.,
        Some(560.),
        &format!("Explore {}", binding.title()),
        None,
        body,
        footer,
        dismiss(&view, Layer::ProviderExplore, |this, _, cx| {
            this.close_explore(cx)
        }),
        window,
    )
}

fn explore_row([key, title, detail]: [String; 3]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_1p5()
        .border_b_1()
        .border_color(theme::border())
        .children((!key.is_empty()).then(|| {
            div()
                .flex_none()
                .min_w(px(64.))
                .child(mono(key, theme::text_faint()))
        }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(SharedString::from(title)),
        )
        .child(faint(&detail).flex_none().max_w(px(360.)).truncate())
        .into_any_element()
}
