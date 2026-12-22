//! *My work* and *List*: items as rows.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, div, px,
};
use gpui_component::IconName;
use kubiq_proto::providers::ItemView;

use super::parts::{self, click, faint, item_id, muted};
use super::scroll;
use crate::app::AppState;
use crate::state::items::my_work;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{elided, ghost_button_if, section_label};

pub fn my(app: &AppState, rows: &[&ItemView], cx: &mut Context<AppState>) -> AnyElement {
    let groups = my_work(rows);
    let view = cx.entity();
    let group = |title: &str, none: &'static str, rows: &[&ItemView], cx: &App| {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .child(section_label(title))
                    .child(div().flex_1())
                    .child(faint(rows.len().to_string())),
            )
            .children(rows.is_empty().then(|| muted(none).px_3().py_3()))
            .children(rows.iter().map(|one| row(app, one, &view, cx)))
    };
    scroll("items-my")
        .child(group(
            "Active and mine",
            "Nothing active is yours.",
            &groups.active,
            cx,
        ))
        .child(group(
            "With a workspace on this machine",
            "No other item has a workspace here.",
            &groups.here,
            cx,
        ))
        .child(group(
            "Next",
            "Nothing proposed is yours or unassigned.",
            &groups.next,
            cx,
        ))
        .child(more(app, false, &view))
        .child(
            faint("Done and dropped items are on the board.")
                .p_3()
                .text_center(),
        )
        .into_any_element()
}

pub fn all(app: &AppState, rows: &[&ItemView], cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let count = match app.items.list.total() {
        Some(total) => format!("{} of {total} items \u{b7} newest first", rows.len()),
        None => format!("{} items \u{b7} newest first", rows.len()),
    };
    scroll("items-all")
        .child(faint(count).px_3().pt_2().pb_1())
        .children(rows.iter().map(|one| row(app, one, &view, cx)))
        .child(more(app, false, &view))
        .into_any_element()
}

/// *Load more*, while a provider has a next page.
pub fn more(app: &AppState, browse: bool, view: &Entity<AppState>) -> AnyElement {
    use crate::state::items_dialogs::ItemsDialog;
    let list = match (&app.items.dialog, browse) {
        (Some(ItemsDialog::Browse(held)), true) => &held.list,
        _ => &app.items.list,
    };
    if list.marks().is_empty() {
        return div().into_any_element();
    }
    let loading = list.more.is_some();
    div()
        .flex()
        .flex_none()
        .p_2()
        .child(ghost_button_if(
            if browse { "browse-more" } else { "items-more" },
            Some(IconName::ChevronDown),
            if loading {
                "Loading\u{2026}"
            } else {
                "Load more"
            },
            !loading,
            "The next items are on their way",
            click(view, move |this, _, cx| this.more_items(browse, cx)),
        ))
        .into_any_element()
}

fn row(app: &AppState, view: &ItemView, entity: &Entity<AppState>, _: &App) -> AnyElement {
    let at = view.re();
    let selected = app.items.picked.as_ref() == Some(&at);
    let mut side = parts::marks(app, view);
    side.extend(parts::activity(app, view));
    line(app, "item-row", view, selected, true, None, side)
        .on_click(click(entity, move |this, _, cx| {
            this.pick_item(at.clone(), cx)
        }))
        .into_any_element()
}

/// One item as a row: its key over its type, its title over its state, and `side` on the right.
/// The list and the browser draw it.
pub fn line(
    app: &AppState,
    prefix: &str,
    view: &ItemView,
    selected: bool,
    aged: bool,
    before: Option<AnyElement>,
    side: Vec<AnyElement>,
) -> gpui::Stateful<gpui::Div> {
    let at = view.re();
    let facts = &view.item.facts;
    div()
        .id(item_id(prefix, &at))
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_color(theme::fade(theme::border(), 0.6))
        .relative()
        .when(selected, |this| {
            this.bg(theme::selected()).child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(theme::accent_edge()))
                    .bg(theme::accent()),
            )
        })
        .hover(|this| this.bg(theme::hover()))
        .cursor_pointer()
        .children(before)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(116.))
                .gap_0p5()
                .overflow_hidden()
                .child(parts::key(app, view))
                .children(parts::kind(view)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(160.))
                .gap_0p5()
                .child(
                    elided(
                        item_id(&format!("{prefix}-title"), &at),
                        view.item.title.clone(),
                        theme::text(),
                        theme::font(Family::Chrome, Role::Label),
                    )
                    .flex_none()
                    .w_full()
                    .font_weight(gpui::FontWeight::SEMIBOLD),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x_2()
                        .child(parts::state(view))
                        .child(parts::people(&facts.people))
                        .children(facts.cycle.as_ref().map(|one| muted(one.name.clone())))
                        .children(aged.then(|| muted(parts::updated(view)))),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .max_w(gpui::relative(0.5))
                .justify_end()
                .items_center()
                .gap_x_2()
                .children(side),
        )
}
