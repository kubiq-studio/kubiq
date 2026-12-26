//! The browser: it finds an item for its caller. The caller says what a pick is for.

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, ParentElement, StatefulInteractiveElement as _,
    Styled, Window, div, px,
};
use gpui_component::IconName;

use super::dialogs::{buttons, open_or_any};
use super::parts::{self, assignee_filter, click, faint, item_id, provider_selector, trouble_line};
use super::{list, preview, toolbar};
use crate::app::AppState;
use crate::state::Layer;
use crate::state::items_dialogs::{Browse, ItemsDialog, Jump};
use crate::state::items_rows::ItemsRow;
use crate::state::settings::Status as Tone;
use crate::theme;
use crate::ui::dismiss;
use crate::ui::empty::empty_page;
use crate::ui::kit::{Width, check_box, loading, modal_sized, status_line, text_field};

/// Under this width the preview goes, and the list has the room.
const NARROW: f32 = 1024.;

pub fn render(
    app: &AppState,
    held: &Browse,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let offered = app.trackers();
    let one = app.only(&held.choice).cloned();
    let shown = held.choice.shown(&offered);
    let picked: Vec<_> = held
        .choice
        .providers
        .iter()
        .copied()
        .filter(|id| offered.contains(id))
        .collect();
    let whose = held.choice.whose(one.as_ref());

    // An item that the text named is alone in the list, outside the filters.
    let jumped = match &held.jump {
        Jump::Found(at, row) => app.items.known.get(at).map(|view| (view, *row)),
        _ => None,
    };
    let (rows, key) = match jumped {
        Some((view, row)) => (Rc::new(vec![view.re()]), (row, app.items.revision)),
        None => (app.items.order(&held.list), app.items.rows_key(&held.list)),
    };

    let filters = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .child(provider_selector(
            app,
            "browse-provider",
            &offered,
            &picked,
            |id| held.list.parts.get(&id)?.trouble.clone(),
            Rc::new(|this, id, cx| this.toggle_items_provider(true, id, cx)),
            &view,
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .children(app.items.inputs.as_ref().map(|inputs| {
                    div().w(px(220.)).child(text_field(
                        "browse-search",
                        &inputs.browse,
                        Width::Fill,
                        window,
                        cx,
                    ))
                }))
                .child(assignee_filter(app, true, &whose, shown, &view, window, cx))
                .child(open_or_any(app, held.choice.closed, &view))
                .child(toolbar::cycle(
                    app,
                    true,
                    held.choice.cycle(one.as_ref()),
                    cx,
                )),
        );

    let note = match &held.jump {
        Jump::Found(..) => Some(status_line(
            Tone::Ok,
            "Went straight to the item, outside the filters.",
        )),
        Jump::Nothing => Some(status_line(Tone::Warning, "No item has this id.")),
        Jump::Refused(why) => Some(status_line(Tone::Error, &why.to_string())),
        Jump::Asked(_) => {
            Some(loading("browse-jump", Some("Looking for the item\u{2026}")).into_any_element())
        }
        Jump::None => None,
    };
    let troubles: Vec<AnyElement> = held
        .list
        .parts
        .iter()
        .filter_map(|(id, part)| {
            let why = part.trouble.as_ref()?;
            Some(trouble_line(
                app,
                "browse",
                *id,
                why,
                part.read_at.is_some(),
                &view,
            ))
        })
        .collect();

    let waiting = !held.list.waiting.is_empty();
    let left = if !rows.is_empty() {
        let items = rows.clone();
        list::rows(
            app,
            "browse-list",
            key,
            move || items.iter().cloned().map(ItemsRow::Item).collect(),
            row,
            &view,
            cx,
        )
    } else if waiting {
        div()
            .flex_1()
            .p_4()
            .child(loading(
                "browse-loading",
                Some("Reading the work items\u{2026}"),
            ))
            .into_any_element()
    } else {
        empty_page(
            "No item matches",
            "Widen the filters, or paste the id or the URL of the item.",
            IconName::Inbox,
            None,
        )
        .into_any_element()
    };

    let narrow = f32::from(window.viewport_size().width) <= NARROW;
    let right = (!narrow).then(|| {
        let shown = held.at.as_ref().and_then(|at| app.items.known.get(at));
        let page = match shown {
            Some(one) => preview::page(app, one, true, window, cx),
            None => empty_page(
                "Pick an item",
                "It shows here before you take it.",
                IconName::Eye,
                None,
            )
            .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .min_h(px(0.))
            .border_l_1()
            .border_color(theme::border())
            .child(page)
    });

    let body = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap_2()
        .child(filters)
        .children(note)
        .children(troubles)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .border_1()
                .border_color(theme::border())
                .child(left)
                .children(right),
        );

    let count = match held.list.total() {
        Some(total) if jumped.is_none() => format!("1\u{2013}{} of {total}", rows.len()),
        _ => format!("{} items", rows.len()),
    };
    let picks = held.picks().len();
    let footer = div()
        .flex()
        .flex_1()
        .items_center()
        .child(faint(count).flex_none())
        .children(jumped.is_none().then(|| list::more(app, true, &view)))
        .child(buttons(
            app,
            &held.purpose.confirm(picks),
            (picks == 0).then_some("Pick an item first"),
            &view,
        ))
        .into_any_element();
    let height = (f32::from(window.viewport_size().height) - 120.).clamp(320., 640.);
    modal_sized(
        "items-dialog",
        theme::accent(),
        if narrow { 640. } else { 980. },
        Some(height),
        held.purpose.title(),
        None,
        body.into_any_element(),
        footer,
        dismiss(&view, Layer::Items, |this, _, cx| {
            this.close_items_dialog(cx)
        }),
        window,
    )
}

fn row(app: &AppState, row: &ItemsRow, entity: &Entity<AppState>, _: &App) -> AnyElement {
    let (Some(ItemsDialog::Browse(held)), ItemsRow::Item(at)) = (&app.items.dialog, row) else {
        return div().into_any_element();
    };
    let Some(view) = app.items.known.get(at) else {
        return div().into_any_element();
    };
    let at = view.re();
    let lit = held.at.as_ref() == Some(&at);
    let (shown, tick) = (at.clone(), at.clone());
    let before = held.purpose.several().then(|| {
        check_box(
            item_id("browse-tick", &at),
            held.picked.contains(&at),
            click(entity, move |this, _, cx| {
                this.browse_pick(tick.clone(), cx)
            }),
        )
        .into_any_element()
    });
    let age = faint(parts::updated(view)).into_any_element();
    list::line(app, "browse-row", view, lit, false, before, vec![age])
        .on_click(click(entity, move |this, _, cx| {
            this.browse_pick(shown.clone(), cx)
        }))
        .into_any_element()
}
