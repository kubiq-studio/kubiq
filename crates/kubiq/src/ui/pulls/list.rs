//! The *Pull requests* tab: which providers, which ones, and a row for each.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_proto::providers::{PullFilter, PullRef, PullRow};

use super::state_word;
use crate::app::AppState;
use crate::state::items::age;
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_page;
use crate::ui::items::parts::{
    checks, click, muted, named_key, person, provider_selector, segments, trouble_line,
};
use crate::ui::items::scroll;
use crate::ui::kit::{elided, icon_button, loading};
use crate::ui::{eid2, indexed};

pub fn render(app: &AppState, _: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let choice = app.pulls_choice(cx);
    let offered = app.forges();
    let shown = app.pulls_shown(cx);
    let picked: Vec<_> = choice
        .providers
        .iter()
        .copied()
        .filter(|id| offered.contains(id))
        .collect();
    let labels: Vec<String> = PullFilter::ALL
        .iter()
        .map(|one| {
            let count = app.pulls.listed(&shown, *one).len();
            format!("{} \u{b7} {count}", one.label())
        })
        .collect();
    let at = PullFilter::ALL
        .iter()
        .position(|one| *one == choice.filter)
        .unwrap_or(0);
    let row = || {
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
    };
    let toolbar = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1p5()
        .py_1p5()
        .bg(theme::pane_bg())
        .border_b_1()
        .border_color(theme::border())
        .child(
            row()
                .child(provider_selector(
                    app,
                    "pulls-provider",
                    &offered,
                    &picked,
                    |id| app.pulls.trouble.get(&id).cloned(),
                    Rc::new(|this, id, cx| this.toggle_pulls_provider(id, cx)),
                    &view,
                ))
                .child(div().flex_1())
                .child(icon_button(
                    "pulls-refresh",
                    IconName::RefreshCw,
                    "Refresh now",
                    false,
                    click(&view, |this, _, cx| this.refresh_work(cx)),
                )),
        )
        .child(row().child(segments(
            "pulls-filter",
            &labels,
            at,
            indexed(&view, |this, at, _, cx| {
                this.set_pulls_filter(PullFilter::ALL[at], cx)
            }),
        )));

    let rows = app.pulls.listed(&shown, choice.filter);
    let waiting = !app.pulls.waiting.is_empty();
    let body = if rows.is_empty() && waiting {
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .child(loading(
                "pulls-loading",
                Some("Reading the pull requests\u{2026}"),
            ))
            .into_any_element()
    } else if rows.is_empty() {
        let (title, note) = match choice.filter {
            PullFilter::NeedsMe => (
                "Nothing waits for your review",
                "A review request shows here as soon as the next refresh sees it.",
            ),
            _ => ("No pull request", "None is open here."),
        };
        empty_page(title, note, IconName::Inbox, None).into_any_element()
    } else {
        scroll("pulls-list")
            .children(rows.into_iter().map(|(at, row)| draw(app, at, row, &view)))
            .into_any_element()
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(toolbar)
        .children(
            app.pulls
                .trouble
                .iter()
                .filter(|(id, _)| shown.contains(id))
                .map(|(id, why)| {
                    let stale = app.pulls.rows.contains_key(id);
                    trouble_line(app, "pulls", *id, why, stale, &view)
                }),
        )
        .child(body)
        .into_any_element()
}

fn draw(app: &AppState, at: PullRef, row: &PullRow, view: &Entity<AppState>) -> AnyElement {
    let selected = app.pulls.picked.as_ref() == Some(&at);
    let id = format!("{}-{}", at.repo, at.number);
    let binding = app.binding(at.provider);
    let threads = row
        .open_threads
        .map(|open| format!("{open} open thread{}", if open == 1 { "" } else { "s" }));
    let picker = view.clone();
    div()
        .id(eid2("pull-row", at.provider, &id))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_color(theme::fade(theme::border(), 0.6))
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
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap_0p5()
                .child(
                    elided(
                        eid2("pull-row-title", at.provider, &id),
                        row.title.clone(),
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
                        .child(named_key(
                            binding,
                            binding.map(|held| held.title().to_string()),
                            row.key.clone(),
                        ))
                        .child(person(&row.author, false))
                        .children(row.checks.map(checks))
                        .children(threads.map(muted))
                        .children(row.draft.then(|| state_word(row))),
                ),
        )
        .child(muted(age(row.updated_at, chrono::Utc::now())))
        // One click shows it beside the list, and two open its tab.
        .on_click(move |event: &ClickEvent, _, cx| {
            let at = at.clone();
            let twice = event.click_count() > 1;
            picker.update(cx, |this, cx| {
                if twice {
                    this.open_pull_tab(at, cx);
                } else {
                    this.pick_pull(at, cx);
                }
            });
        })
        .into_any_element()
}
