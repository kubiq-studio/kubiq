//! The work items as columns: a category each with several providers, a state each with one.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, DragMoveEvent, Entity, InteractiveElement as _,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement as _, Styled,
    Window, div, px,
};
use kubiq_proto::providers::{Action, ItemRef, ItemView};

use super::list::more;
use super::parts::{self, click, faint, item_id, muted};
use crate::app::AppState;
use crate::state::items::{Carry, Lane, lanes};
use crate::state::items_rows::ItemsRow;
use crate::theme::{self, Family, Role};
use crate::ui::eid;
use crate::ui::kit::{card, slab};
use crate::ui::providers::category_cue;

/// The payload of the drag. The board's own cards have another type, so neither takes the other.
struct Dragged(ItemRef);

/// What the pointer carries.
struct Ghost(SharedString);

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        slab(theme::accent()).px_2().py_1().max_w(px(260.)).child(
            parts::text(
                self.0.clone(),
                theme::text(),
                theme::font(Family::Chrome, Role::Body),
            )
            .truncate(),
        )
    }
}

/// A column with more cards than this draws only the ones on screen, and it is as tall as the board.
const LONG: usize = 40;

pub fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let choice = app.items_choice(cx);
    let one = app
        .only(&choice)
        .and_then(|binding| Some((binding, app.items.described.get(&binding.id)?)));
    let lanes = lanes(one);
    let view = cx.entity();
    // A drag that ended outside every column leaves its highlight behind.
    let carry = app.items.carry.clone().filter(|_| cx.has_active_drag());
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .id("items-board")
                .flex()
                .flex_1()
                .min_h(px(0.))
                .items_start()
                .gap_3()
                .p_3()
                .overflow_x_scroll()
                .children(
                    lanes
                        .iter()
                        .map(|lane| column(app, lane, carry.as_ref(), &view, cx)),
                ),
        )
        .child(more(app, false, &view))
        .into_any_element()
}

fn column(
    app: &AppState,
    lane: &Lane,
    carry: Option<&Carry>,
    view: &Entity<AppState>,
    cx: &App,
) -> AnyElement {
    let key = lane.key();
    let list = &app.items.list;
    let (rows, scroll) = app.items.scrolls.borrow_mut().follow(
        &format!("board {:?}", lane.target),
        app.items.rows_key(list),
        || {
            let order = app.items.order(list);
            order
                .iter()
                .filter(|at| {
                    let one = app.items.known.get(at);
                    one.is_some_and(|one| lane.holds(one))
                })
                .map(|at| ItemsRow::Item(at.clone()))
                .collect()
        },
    );
    let long = rows.len() > LONG;
    let lit = carry.is_some_and(|carry| carry.over.as_ref() == Some(&key));
    let target = lane.target.clone();
    let over = key.clone();
    let mover = view.clone();
    let dropper = view.clone();
    div()
        .id(eid("items-column", &key))
        .flex()
        .flex_col()
        .flex_none()
        .w(px(272.))
        .max_h_full()
        .when(long, |this| this.h_full())
        .bg(if lit {
            theme::accent_soft()
        } else {
            theme::app_bg()
        })
        .border_1()
        .border_color(if lit {
            theme::accent()
        } else {
            theme::border()
        })
        .on_drag_move(move |event: &DragMoveEvent<Dragged>, _, cx| {
            if event.bounds.contains(&event.event.position) {
                let carry = Carry {
                    item: event.drag(cx).0.clone(),
                    over: Some(over.clone()),
                };
                mover.update(cx, |this, cx| this.carry_item(Some(carry), cx));
            }
        })
        .on_drop(move |dragged: &Dragged, _, cx| {
            let (at, target) = (dragged.0.clone(), target.clone());
            dropper.update(cx, |this, cx| this.move_item(at, target, cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(dot(lane.category))
                        .child(parts::strong(lane.name.clone()))
                        .child(div().flex_1())
                        .child(faint(rows.len().to_string())),
                )
                .children(lane.label.then(|| faint("Label used as a state"))),
        )
        .child(if long {
            let view = view.clone();
            div()
                .relative()
                .pr(crate::ui::kit::list_gutter(&scroll, cx))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .child(
                    gpui::list(scroll.clone(), move |ix, _, cx| {
                        div()
                            .w_full()
                            .px_2()
                            .pt_2()
                            .children(
                                rows.get(ix)
                                    .and_then(|row| card_of(view.read(cx), row, &view, cx)),
                            )
                            .into_any_element()
                    })
                    .flex_1()
                    .min_h(px(0.)),
                )
                .child(crate::ui::kit::list_scrollbar(
                    eid("items-column-bar", &key),
                    &scroll,
                ))
                .into_any_element()
        } else {
            crate::ui::kit::scroll_area(
                div()
                    .id(eid("items-column-body", &key))
                    .flex()
                    .flex_col()
                    .min_h(px(64.))
                    .overflow_y_scroll()
                    .gap_2()
                    .p_2()
                    .children(
                        rows.is_empty()
                            .then(|| faint("Drop an item here").py_4().text_center()),
                    )
                    .children(rows.iter().filter_map(|row| card_of(app, row, view, cx))),
            )
            .into_any_element()
        })
        .into_any_element()
}

fn card_of(
    app: &AppState,
    row: &ItemsRow,
    view: &Entity<AppState>,
    cx: &App,
) -> Option<AnyElement> {
    let ItemsRow::Item(at) = row else {
        return None;
    };
    Some(draw(app, app.items.known.get(at)?, view, cx))
}

/// The shape of a category alone, for a head that has the word already.
fn dot(category: kubiq_proto::providers::Category) -> gpui::Div {
    category_cue(category, "").gap_0()
}

fn draw(app: &AppState, view: &ItemView, entity: &Entity<AppState>, cx: &App) -> AnyElement {
    let at = view.re();
    let selected = app.items.picked.as_ref() == Some(&at);
    let binding = app.binding(view.provider);
    let colour = binding.map_or(theme::border(), |held| {
        theme::project_colour(held.setup.colour)
    });
    let facts = &view.item.facts;
    let steps = (facts.steps_total > 0)
        .then(|| format!("Steps {} of {}", facts.steps_done, facts.steps_total));
    let extra: Vec<String> = binding
        .into_iter()
        .flat_map(|held| held.setup.fields.iter())
        .filter(|(_, field)| field.card)
        .filter_map(|(key, _)| facts.fields.get(key).cloned())
        .filter(|value| !value.is_empty())
        .collect();
    let activity = parts::activity(app, view, cx);
    let saving = app.item_saving(&at);
    let movable = view.rights.of(Action::State).usable() && !saving;
    let title = SharedString::from(view.item.title.clone());
    let picked = at.clone();
    card(item_id("item-card", &at), colour, selected)
        .flex()
        .flex_col()
        .flex_none()
        .gap_1p5()
        .p_2()
        .when(saving, |this| {
            this.border_1().border_dashed().border_color(theme::info())
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(parts::key(app, view))
                .children(parts::kind(view))
                .child(div().flex_1())
                .children(parts::marks(app, view)),
        )
        .child(parts::strong(title.clone()))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(parts::state(view))
                .child(parts::people(facts))
                .children(facts.cycle.as_ref().map(|cycle| muted(cycle.name.clone())))
                .children(steps.map(muted))
                .children(extra.into_iter().map(muted)),
        )
        .children(parts::mission(app, view, cx))
        .children((!activity.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .pt_1p5()
                .border_t_1()
                .border_dashed()
                .border_color(theme::border())
                .children(activity)
        }))
        .on_click(click(entity, move |this, _, cx| {
            this.pick_item(picked.clone(), cx)
        }))
        .when(movable, |this| {
            this.on_drag(Dragged(at), move |_, _, _, cx| {
                let title = title.clone();
                cx.new(|_| Ghost(title))
            })
        })
        .into_any_element()
}
