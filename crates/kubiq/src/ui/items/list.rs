//! *My work* and *List*: items as rows.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, div, px,
};
use gpui_component::IconName;
use kubiq_proto::providers::ItemView;

use super::parts::{self, click, faint, item_id, muted};
use crate::app::AppState;
use crate::state::items::my_work;
use crate::state::items_rows::{ItemsRow, my_rows};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{elided, ghost_button_if, section_label};

/// A list that draws only the rows on screen. `make` gives the rows when `key` is a new one.
pub fn rows(
    app: &AppState,
    name: &'static str,
    key: (u64, u64),
    make: impl FnOnce() -> Vec<ItemsRow>,
    draw: impl Fn(&AppState, &ItemsRow, &Entity<AppState>, &App) -> AnyElement + 'static,
    view: &Entity<AppState>,
    cx: &App,
) -> AnyElement {
    let (rows, state) = app.items.scrolls.borrow_mut().follow(name, key, make);
    let view = view.clone();
    div()
        .id(name)
        .relative()
        .pr(crate::ui::kit::list_gutter(&state, cx))
        .flex()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(
            gpui::list(state.clone(), move |ix, _, cx| match rows.get(ix) {
                Some(row) => div()
                    .w_full()
                    .child(draw(view.read(cx), row, &view, cx))
                    .into_any_element(),
                None => div().into_any_element(),
            })
            .size_full(),
        )
        .child(crate::ui::kit::list_scrollbar((name, 0usize), &state))
        .into_any_element()
}

pub fn my(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let list = &app.items.list;
    let make = || {
        let order = app.items.order(list);
        let held: Vec<&ItemView> = order
            .iter()
            .filter_map(|at| app.items.known.get(at))
            .collect();
        my_rows(&my_work(&held))
    };
    rows(
        app,
        "items-my",
        app.items.rows_key(list),
        make,
        draw,
        &cx.entity(),
        cx,
    )
}

pub fn all(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let list = &app.items.list;
    let make = || {
        let order = app.items.order(list);
        let count = match list.total() {
            Some(total) => format!("{} of {total} items \u{b7} newest first", order.len()),
            None => format!("{} items \u{b7} newest first", order.len()),
        };
        std::iter::once(ItemsRow::Count(count))
            .chain(order.iter().cloned().map(ItemsRow::Item))
            .chain([ItemsRow::More])
            .collect()
    };
    rows(
        app,
        "items-all",
        app.items.rows_key(list),
        make,
        draw,
        &cx.entity(),
        cx,
    )
}

fn draw(app: &AppState, one: &ItemsRow, view: &Entity<AppState>, cx: &App) -> AnyElement {
    match one {
        ItemsRow::Head(title, count) => div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .pt_3()
            .pb_1()
            .child(section_label(title))
            .child(div().flex_1())
            .child(faint(count.to_string()))
            .into_any_element(),
        ItemsRow::None(none) => muted(*none).px_3().py_3().into_any_element(),
        ItemsRow::Item(at) => match app.items.known.get(at) {
            Some(one) => row(app, one, view, cx),
            None => div().into_any_element(),
        },
        ItemsRow::More => more(app, false, view),
        ItemsRow::Note(note) => faint(note.clone()).p_3().text_center().into_any_element(),
        ItemsRow::Count(count) => faint(count.clone()).px_3().pt_2().pb_1().into_any_element(),
    }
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

fn row(app: &AppState, view: &ItemView, entity: &Entity<AppState>, cx: &App) -> AnyElement {
    let at = view.re();
    let selected = app.items.picked.as_ref() == Some(&at);
    let mut side = parts::marks(app, view);
    side.extend(parts::activity(app, view, cx));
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
                        .child(parts::people(facts))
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
