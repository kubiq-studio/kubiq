//! The project provider tabs of the Tasks mode: the work items here, and the pull requests in
//! [`crate::ui::pulls`].
//!
//! | File | What it draws |
//! |---|---|
//! | this one | which tab, and what the right region shows for it |
//! | `toolbar` | the two rows over the work items |
//! | `list` | *My work* and *List* |
//! | `board` | the columns, their cards and the drag |
//! | `preview` | the item on the right, and the edits of its title and its text |
//! | `properties` | its properties, each one a control |
//! | `dialogs` | every dialog, on one rung |
//! | `compare` | the dialogs that show an item beside its copy |
//! | `browser` | the dialog that finds an item for its caller |
//! | `body` | a text that other people wrote |
//! | `parts` | what the others share |
//!
//! No code here names a provider. A control comes from the item's rights, and a word from the
//! provider's own.

mod board;
pub mod body;
mod browser;
mod compare;
pub mod dialogs;
mod list;
pub mod parts;
mod preview;
mod properties;
mod toolbar;

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::IconName;

use crate::app::AppState;
use crate::state::items::{ItemsLayout, WorkTab};
use crate::theme;
use crate::ui::dock::TabInfo;
use crate::ui::empty::empty_page;
use crate::ui::kit::{KubiqIcon, loading, primary_button, secondary_button};
use crate::ui::pulls;

use parts::{click, trouble_line};

/// The tab of one panel of this family.
pub fn tab(app: &AppState, key: &str) -> TabInfo {
    let label = match WorkTab::parse(key) {
        Some(WorkTab::Pulls) => match app.pulls.needs_me() {
            0 => "Pull requests".to_string(),
            n => format!("Pull requests \u{b7} {n}"),
        },
        Some(WorkTab::Pull(at)) => {
            let name = app
                .binding(at.provider)
                .map_or("", |binding| binding.title());
            let key = app
                .pulls
                .row(&at)
                .map_or_else(|| format!("#{}", at.number), |row| row.key.clone());
            format!("{name} {key}")
        }
        _ => "Work items".to_string(),
    };
    TabInfo {
        label: label.into(),
        ..TabInfo::default()
    }
}

pub fn render(
    app: &AppState,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    match WorkTab::parse(key) {
        Some(WorkTab::Pulls) => pulls::list::render(app, window, cx),
        Some(WorkTab::Pull(at)) => pulls::tab(app, &at, cx),
        _ => items(app, window, cx),
    }
}

/// What the right region is called, while a project provider tab is on display. `None` is the
/// board's own.
pub fn side_label(app: &AppState, cx: &App) -> Option<&'static str> {
    match app.work_tab(cx) {
        WorkTab::Tasks => None,
        WorkTab::Items => Some("Preview"),
        WorkTab::Pulls => Some("Overview"),
        WorkTab::Pull(_) => Some("Review draft"),
    }
}

/// What the right region shows for the tab in the centre. `None` is the board's own panel.
pub fn side(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> Option<AnyElement> {
    match app.work_tab(cx) {
        WorkTab::Tasks => None,
        WorkTab::Items => Some(preview::render(app, window, cx)),
        WorkTab::Pulls => Some(pulls::overview::side(app, cx)),
        WorkTab::Pull(at) => Some(pulls::draft::render(app, &at, window, cx)),
    }
}

fn items(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let offered = app.trackers();
    if offered.is_empty() {
        return no_provider(cx);
    }
    let choice = app.items_choice(cx);
    let list = &app.items.list;
    let none = app.items.order(list).is_empty();
    let troubles: Vec<AnyElement> = list
        .parts
        .iter()
        .filter_map(|(id, part)| {
            let why = part.trouble.as_ref()?;
            let stale = part.read_at.is_some();
            Some(trouble_line(app, "items", *id, why, stale, &view))
        })
        .collect();
    let waiting = !list.waiting.is_empty() || list.asked.is_none();
    let body = if none && waiting {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(loading(
                "items-loading",
                Some("Reading the work items\u{2026}"),
            ))
            .into_any_element()
    } else if none && choice.layout != ItemsLayout::Board {
        empty_page(
            "No item matches",
            "The filters hide every item. Widen the assignee filter, or set the cycle to Any.",
            IconName::Inbox,
            Some(
                secondary_button(
                    "items-reset",
                    None,
                    "Reset the filters",
                    click(&view, |this, window, cx| {
                        this.reset_items_filters(window, cx)
                    }),
                )
                .into_any_element(),
            ),
        )
        .into_any_element()
    } else {
        match choice.layout {
            ItemsLayout::My => list::my(app, cx),
            ItemsLayout::Board => board::render(app, cx),
            ItemsLayout::List => list::all(app, cx),
        }
    };
    div()
        .id("work-items")
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(toolbar::render(app, window, cx))
        .children(troubles)
        .child(body)
        .into_any_element()
}

/// The page of a project with no project provider: what one is for, and the way to add it.
fn no_provider(cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    empty_page(
        "No project provider yet",
        "A project provider brings the work items and the pull requests of this project here. Add \
         one in the project settings.",
        KubiqIcon::ModeTasks,
        Some(
            primary_button(
                "items-add-provider",
                None,
                "Project providers\u{2026}",
                click(&view, |this, _, cx| this.open_providers_settings(cx)),
            )
            .into_any_element(),
        ),
    )
    .into_any_element()
}

/// A scrolling column that takes the room that is left.
pub(crate) fn scroll(id: &'static str) -> crate::ui::kit::ScrollArea<gpui::Stateful<gpui::Div>> {
    crate::ui::kit::scroll_area(
        div()
            .id(SharedString::from(id))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .overflow_y_scroll(),
    )
}
