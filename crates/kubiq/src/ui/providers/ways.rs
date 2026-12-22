//! *Ways to work*: how a mission stands for a remote item, and whether copies are kept in step.

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, SharedString, StatefulInteractiveElement as _,
    Styled, div, px,
};
use kubiq_proto::providers::{Steps, StepsPolicy, Way};

use super::{click, faint, mark};
use crate::app::AppState;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    card, check_label, choice_group, form_group, row_verb, section_bar, section_page, setting_row,
    type_tag,
};

pub(super) fn section(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let state = &app.providers;
    let work = state.work;

    let cards = Way::ALL.iter().copied().map(|way| {
        let chosen = work.way == way;
        card(
            gpui::ElementId::Name(format!("providers-way-{}", way.label()).into()),
            theme::border(),
            chosen,
        )
        .flex_1()
        .min_w(px(180.))
        .p_3()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text_strong())
                        .child(SharedString::from(way.label())),
                )
                .children((way == Way::LocalSteps).then(|| type_tag("Recommended"))),
        )
        .child(faint(way.note()))
        .on_click(click(&view, move |this, _, cx| {
            this.set_default_way(way, cx)
        }))
    });
    let default_way = form_group(
        "Default way",
        vec![
            faint("The Work on this dialog starts on this way. You can change it for each item.")
                .into_any_element(),
            div()
                .pt_2()
                .flex()
                .flex_wrap()
                .gap_3()
                .children(cards)
                .into_any_element(),
        ],
    );

    // ── New steps ───────────────────────────────────────────────────
    let without: Vec<String> = state
        .active()
        .filter(|row| row.binding.tracks())
        .filter(|row| {
            state
                .info(&row.binding)
                .is_some_and(|info| info.traits.steps != Steps::Items)
        })
        .map(|row| row.binding.title().to_string())
        .collect();
    let mut steps = vec![setting_row(
        "New steps of a mission",
        "One chosen step can always be published, whatever this says.",
        choice_group(
            "providers-steps",
            &[
                ("Disposable", Some("They stay on the Kubiq board.")),
                (
                    "In the project provider",
                    Some("Each one becomes an item under the mission's item."),
                ),
            ],
            usize::from(work.steps == StepsPolicy::Upstream),
            true,
            {
                let view = view.clone();
                move |at, _, cx| {
                    let policy = if at == 1 {
                        StepsPolicy::Upstream
                    } else {
                        StepsPolicy::Disposable
                    };
                    view.update(cx, |this, cx| this.set_steps_policy(policy, cx));
                }
            },
        )
        .into_any_element(),
    )];
    if !without.is_empty() {
        steps.push(
            faint(&format!(
                "{} cannot hold steps as items. There, new steps stay on the Kubiq board.",
                without.join(", ")
            ))
            .into_any_element(),
        );
    }

    // ── Copies ──────────────────────────────────────────────────────
    let keeps = state.keeps_in_step();
    let trackers: Vec<_> = state.active().filter(|row| row.binding.tracks()).collect();
    let mut copies = vec![
        check_label(
            "providers-keep",
            "Keep copies in step automatically",
            keeps,
            !state.rows.is_empty(),
            click(&view, move |this, _, cx| this.set_keep_in_step(!keeps, cx)),
        )
        .into_any_element(),
        faint(
            "Off: a copy moves only when you push or pull, and its card shows which side is ahead. \
             On: a direction, an authority and a timer, set for each project provider.",
        )
        .into_any_element(),
    ];
    if keeps {
        copies.extend(trackers.into_iter().map(|row| {
            let binding = &row.binding;
            let id = binding.id;
            let way = if binding.writes() {
                "Two-way"
            } else {
                "Pull only"
            };
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_1p5()
                .child(mark(binding))
                .child(faint(&format!("{way} \u{b7} every {}s", binding.poll_seconds())).flex_1())
                .child(row_verb(
                    gpui::ElementId::Name(format!("providers-copies-{id}").into()),
                    "Edit",
                    true,
                    "",
                    click(&view, move |this, _, cx| this.open_copy_settings(id, cx)),
                ))
                .into_any_element()
        }));
    }

    section_page(
        "providers-ways",
        section_bar("providers-ways", "Ways to work", None, None, None, None),
        vec![
            default_way,
            form_group("New steps", steps),
            form_group("Copies", copies),
        ],
    )
}
