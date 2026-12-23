//! What a card says about the item it stands for: a mission with its item, or a copy of one.
//!
//! The marks are buttons. *Item changed* opens the two texts beside each other, and a copy that is
//! ahead or behind opens the table that pushes and pulls.

use gpui::{AnyElement, Entity, IntoElement, ParentElement, Rgba, Styled, div};
use gpui_component::IconName;
use kubiq_proto::providers::Way;
use kubiq_proto::tasksrc::{DriftSide, TaskLink};
use kubiq_proto::work::TaskRecord;

use crate::app::AppState;
use crate::theme;
use crate::ui::eid;
use crate::ui::items::parts::{click, key, state, type_word};
use crate::ui::kit::{ghost_button, tag};

pub fn line(app: &AppState, task: &TaskRecord, view: &Entity<AppState>) -> Option<AnyElement> {
    let Some((link, at)) = app.tasksrc.link(task.id).zip(app.item_of_task(task.id)) else {
        // Beside missions and copies, a task that stands for no item says so.
        let local = task.parent.is_none() && !app.trackers().is_empty();
        return local.then(|| type_word("Local task").into_any_element());
    };
    let id = task.id;
    let word = match link.way {
        Way::LocalSteps => "Live with local steps",
        Way::Live => "Live",
        Way::Copy => "Copy",
    };
    let mut root = div().flex().flex_wrap().items_center().gap_x_2().gap_y_1();
    // The key and the state come with the item. Until it is read, the card says only what it is.
    if let Some(one) = app.items.known.get(&at) {
        root = root.child(key(app, one)).child(type_word(word));
        if link.way != Way::Copy {
            root = root.child(state(one));
        }
    } else {
        root = root.child(type_word(word));
    }
    let mark = |label: &'static str, tip: &'static str, colour: Rgba| {
        tag(
            eid("board-item-mark", id),
            label,
            tip,
            theme::fade(colour, 0.16),
            theme::fade(colour, 0.16),
            colour,
            false,
            click(view, move |this, _, cx| {
                if this
                    .tasksrc
                    .link(id)
                    .is_some_and(|link| link.way == Way::Copy)
                {
                    this.open_copy_dialog(id, cx);
                } else {
                    this.open_item_changed(id, cx);
                }
            }),
        )
    };
    if link.way == Way::Copy {
        let (label, colour) = ahead(link);
        root = root.child(mark(
            label,
            "See the fields, then push or pull each one",
            colour,
        ));
    } else if link.changed {
        root = root.child(mark(
            "Item changed",
            "The item changed after the mission started. See what is new.",
            theme::warning(),
        ));
    }
    Some(
        root.child(ghost_button(
            eid("board-item-show", id),
            Some(IconName::ArrowRight),
            "Item",
            click(view, move |this, _, cx| this.show_task_item(id, cx)),
        ))
        .into_any_element(),
    )
}

/// Which side of a copy has something new.
fn ahead(link: &TaskLink) -> (&'static str, Rgba) {
    let any = |side: DriftSide| link.drift.iter().any(|one| one.settles == Some(side));
    match (any(DriftSide::Push), any(DriftSide::Pull)) {
        (true, true) => ("Both sides changed", theme::danger()),
        (false, true) => ("Project provider ahead", theme::info()),
        (true, false) => ("Kubiq ahead", theme::warning()),
        _ if link.changed => ("Project provider ahead", theme::info()),
        // A difference that the provider cannot take is still one to look at.
        _ if !link.drift.is_empty() => ("Kubiq ahead", theme::warning()),
        // Nothing compares a copy that is not kept in step until the user asks.
        _ => ("Pull or push\u{2026}", theme::text_muted()),
    }
}
