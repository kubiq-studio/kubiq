//! The overview of a pull request, beside the list and on its own tab: the text, the linked items,
//! the checks, the threads, the reviewers and the merge.

use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::providers::{
    Action, BodyFormat, CheckState, PullDetail, PullRef, PullState, PullWrite, Right, Verdict,
};

use super::{header, opened, threads, troubles};
use crate::app::AppState;
use crate::state::items::WorkMenu;
use crate::state::pulls::{PullView, open_threads};
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_page;
use crate::ui::items::body::body as written;
use crate::ui::items::parts::{
    chip, click, faint, framed, globe, muted, named_key, person, strong, text,
};
use crate::ui::items::scroll;
use crate::ui::kit::{
    KubiqIcon, Picker, PickerStyle, check_label, ghost_button_if, primary_button_if, section_label,
};
use crate::ui::providers::category_cue;
use crate::ui::{eid, eid2, handler, indexed};

/// The pull request that is picked in the list.
pub fn side(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let Some(at) = app.pulls.picked.clone() else {
        return empty_page(
            "Pick a pull request",
            "It opens as a tab, with its files, threads and checks.",
            IconName::Inbox,
            None,
        )
        .into_any_element();
    };
    let (held, detail) = match opened(app, &at) {
        Ok(opened) => opened,
        Err(page) => return page,
    };
    let view = cx.entity();
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(
            scroll("pull-side")
                .p_3()
                .gap_3()
                .child(header(app, &at, held, detail, true, &view))
                .children(troubles(&at, held, detail, &view))
                .child(body(app, &at, held, detail, true, cx)),
        )
        .into_any_element()
}

fn section(title: &str) -> gpui::Div {
    div().flex_none().pt_1().child(section_label(title))
}

pub fn body(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    aside: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let mut root = div().flex().flex_col().flex_none().gap_3().min_w(px(0.));
    root = if detail.body.trim().is_empty() {
        root.child(faint("No description."))
    } else {
        root.child(written(
            eid2("pull-body", at.provider, at.number),
            &detail.body,
            BodyFormat::Markdown,
            &view,
        ))
    };
    if !detail.items.is_empty() {
        root = root
            .child(section("Linked items"))
            .children(detail.items.iter().enumerate().map(|(ix, one)| {
                let to = kubiq_proto::providers::ItemRef {
                    provider: at.provider,
                    item: one.id.clone(),
                };
                let tracks = app.binding(at.provider).is_some_and(|held| held.tracks());
                framed()
                    .child(
                        Icon::new(KubiqIcon::ModeTasks)
                            .with_size(Size::Small)
                            .text_color(theme::text_muted()),
                    )
                    .child(named_key(
                        app.binding(at.provider),
                        app.binding(at.provider)
                            .map(|held| held.title().to_string()),
                        one.key.clone().unwrap_or_default(),
                    ))
                    .child(
                        text(
                            one.title.clone(),
                            theme::text(),
                            theme::font(Family::Chrome, Role::Label),
                        )
                        .flex_1()
                        .min_w(px(0.))
                        .truncate(),
                    )
                    .child(category_cue(one.category, &one.state).flex_none())
                    .children(tracks.then(|| {
                        ghost_button_if(
                            eid("pull-item", ix),
                            None,
                            "Show",
                            true,
                            "",
                            click(&view, move |this, _, cx| {
                                this.show_work_tab(crate::state::items::WorkTab::Items, cx);
                                this.pick_item(to.clone(), cx);
                            }),
                        )
                    }))
                    .children(globe(
                        app,
                        "pull-item",
                        one.key.as_deref().unwrap_or("the item"),
                        &one.url,
                        at.provider,
                    ))
            }));
    }
    let sum = detail
        .row
        .checks
        .or(detail.checks.iter().map(|one| one.state).min())
        .map(|state| format!(" \u{b7} {}", state.label()))
        .unwrap_or_default();
    root = root
        .child(section(&format!("Checks{sum}")))
        .child(checks(app, at, held, detail, &view));
    let open = open_threads(detail);
    let resolved = detail.threads.len() - open;
    root = root
        .child(section(&format!(
            "Threads \u{b7} {open} open, {resolved} resolved"
        )))
        .child(threads::all(app, at, held, detail, &view))
        .child(section("Reviewers"))
        .child(reviewers(detail));
    // The side is for reading. The merge is on the tab, beside everything that decides it.
    if detail.row.state == PullState::Open && !aside {
        root = root
            .child(section("Merge"))
            .child(merge(app, at, held, detail, &view));
    }
    root.into_any_element()
}

/// Every check, the failed ones first.
pub fn checks(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    view: &Entity<AppState>,
) -> AnyElement {
    if detail.checks.is_empty() {
        return faint("No check runs on this pull request.").into_any_element();
    }
    let mut all: Vec<_> = detail.checks.iter().collect();
    all.sort_by_key(|one| (one.state, !one.required));
    let rerun = held.rights.of(Action::Rerun);
    div()
        .flex()
        .flex_col()
        .flex_none()
        .children(all.into_iter().map(|one| {
            let (icon, colour) = match one.state {
                CheckState::Failed => (IconName::Close, theme::danger()),
                CheckState::Running => (IconName::LoaderCircle, theme::warning()),
                CheckState::Passed => (IconName::Check, theme::success()),
                CheckState::Skipped => (IconName::Minus, theme::text_faint()),
            };
            let busy = app.pull_saving(at, &one.id);
            let (to, check) = (at.clone(), one.id.clone());
            let again = one.state == CheckState::Failed && one.rerun && rerun.drawn();
            let off = match rerun {
                Right::Denied(why) => Some(why.clone()),
                _ if busy => Some("It is on its way".to_string()),
                _ => None,
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .min_h(px(36.))
                .px_2()
                .border_b_1()
                .border_color(theme::fade(theme::border(), 0.6))
                .child(glyph(icon, colour))
                .child(strong(one.name.clone()).flex_none())
                .child(
                    muted(if one.note.is_empty() {
                        format!("\u{b7} {}", one.state.label())
                    } else {
                        format!("\u{b7} {} \u{b7} {}", one.state.label(), one.note)
                    })
                    .flex_1()
                    .min_w(px(0.))
                    .truncate(),
                )
                .children(one.required.then(|| chip("Required", theme::text_muted())))
                .children(again.then(|| {
                    ghost_button_if(
                        eid("pull-rerun", &one.id),
                        None,
                        "Run again",
                        off.is_none(),
                        off.clone().unwrap_or_default(),
                        click(view, move |this, _, cx| {
                            let write = PullWrite::Rerun {
                                check: check.clone(),
                            };
                            this.write_pull(to.clone(), write, cx)
                        }),
                    )
                }))
                .children(globe(app, "pull-check", &one.name, &one.url, at.provider))
        }))
        .into_any_element()
}

/// A small glyph in one colour, for a line that starts with a state.
fn glyph(icon: IconName, colour: gpui::Rgba) -> Icon {
    Icon::new(icon).with_size(Size::XSmall).text_color(colour)
}

fn reviewers(detail: &PullDetail) -> AnyElement {
    if detail.row.reviewers.is_empty() {
        return faint("Nobody is asked for a review.").into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .children(detail.row.reviewers.iter().map(|one| {
            let (icon, colour, word) = match one.verdict {
                None => (IconName::Minus, theme::text_faint(), "No vote yet"),
                Some(verdict) => match verdict {
                    Verdict::Approve | Verdict::ApproveWithNotes => {
                        (IconName::CircleCheck, theme::success(), verdict.label())
                    }
                    Verdict::Wait => (IconName::LoaderCircle, theme::warning(), verdict.label()),
                    Verdict::Reject => (IconName::CircleX, theme::danger(), verdict.label()),
                    Verdict::Comment => (IconName::Info, theme::text_muted(), verdict.label()),
                },
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_h(px(24.))
                .child(person(&one.person, false).w(px(112.)))
                .child(glyph(icon, colour))
                .child(text(
                    word,
                    theme::text(),
                    theme::font(Family::Chrome, Role::Label),
                ))
                .children(one.required.then(|| muted("\u{b7} required")))
        }))
        .into_any_element()
}

/// The strategy, the merge and *Merge when ready*. A merge that cannot go says why.
fn merge(
    app: &AppState,
    at: &PullRef,
    held: &PullView,
    detail: &PullDetail,
    view: &Entity<AppState>,
) -> AnyElement {
    let right = held.rights.of(Action::Merge);
    let auto = held.rights.of(Action::AutoMerge);
    let blocked = match (right, &detail.blocked) {
        _ if held.moved => Some("Somebody pushed. Reload first".to_string()),
        (Right::Denied(why), _) => Some(why.clone()),
        (_, Some(why)) => Some(why.clone()),
        _ if detail.row.draft => Some("It is a draft".to_string()),
        _ => None,
    };
    let Some(strategy) = app.pull_strategy(at).filter(|_| right.drawn()) else {
        return faint(blocked.unwrap_or_else(|| "Merge it at the project provider.".into()))
            .into_any_element();
    };
    let busy = app.pull_saving(at, "");
    let offered = detail.strategies.clone();
    let (pick, go, when) = (at.clone(), at.clone(), at.clone());
    let on = detail.auto_merge;
    let off = blocked
        .clone()
        .or(busy.then(|| "It is on its way".to_string()));
    let row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            Picker::new("pull-strategy", strategy.label())
                .items(offered.iter().map(|one| one.label()))
                .selected(offered.iter().position(|one| *one == strategy).unwrap_or(0))
                .style(PickerStyle::Chip)
                .open(app.work_menu_open(WorkMenu::Strategy))
                .on_toggle(handler(view, |this, _, cx| {
                    this.open_work_menu(WorkMenu::Strategy, cx)
                }))
                .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
                .on_pick(indexed(view, move |this, picked, _, cx| {
                    this.close_menu(cx);
                    if let Some(one) = offered.get(picked) {
                        this.pulls.strategy.insert(pick.clone(), *one);
                    }
                    cx.notify();
                })),
        )
        .child(primary_button_if(
            "pull-merge",
            None,
            if busy { "Sending\u{2026}" } else { "Merge" },
            off.is_none(),
            off.unwrap_or_default(),
            click(view, move |this, _, cx| {
                this.open_merge(go.clone(), strategy, cx)
            }),
        ))
        .children(auto.drawn().then(|| {
            check_label(
                "pull-auto-merge",
                "Merge when ready",
                on,
                auto.usable() && !busy && !held.moved,
                click(view, move |this, _, cx| {
                    let write = PullWrite::AutoMerge { on: !on, strategy };
                    this.write_pull(when.clone(), write, cx)
                }),
            )
        }));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1p5()
        .child(row)
        .children(blocked.map(muted))
        .children(match auto {
            Right::Denied(why) => Some(muted(format!("Merge when ready: {why}"))),
            _ => None,
        })
        .into_any_element()
}
