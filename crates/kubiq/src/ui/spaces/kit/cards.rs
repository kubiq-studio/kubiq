//! `AgentCard` and `TaskCard`: the card of the Teams canvas and the one of the task board.

use crate::state::a2ui::{chart, data};
use crate::state::status::Doing;
use crate::theme::{self, Role};
use crate::ui::a2ui::registry::ExtCtx;
use crate::ui::kit::{
    KubiqIcon, elided, harness_icon, hex_mark, meter, pill, progress_ring_in, status_dot,
};
use crate::ui::work::{doing_colour, doing_icon};
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, IntoElement, ParentElement, Rgba, SharedString, Styled, div, px};
use gpui_component::{Icon, Sizable as _};
use serde_json::Value;

use super::parts::{fixed, font, frame, icon, line, prop, row, small, wrapped};

/// The most labels a task shows.
const LABELS: usize = 4;

/// What an agent does, as the window reads it. `ended` is grey, as a card of Teams has it.
fn doing(activity: &str) -> (Doing, Rgba) {
    let doing = match activity {
        "thinking" => Doing::Thinking,
        "writing" => Doing::Writing,
        "tools" => Doing::Tools,
        "needs-you" => Doing::NeedsYou,
        "ended" | "done" => Doing::Done,
        "failed" => Doing::Failed,
        _ => Doing::Unknown,
    };
    let ink = match doing {
        Doing::Done => theme::text_faint(),
        doing => doing_colour(doing),
    };
    (doing, ink)
}

pub fn agent(ext: &ExtCtx) -> AnyElement {
    let activity = prop(ext, "activity");
    let (doing, ink) = doing(&activity);
    let working = matches!(doing, Doing::Thinking | Doing::Writing | Doing::Tools);
    let core = (doing != Doing::Unknown).then_some(ink);
    let harness = prop(ext, "harness");
    let model = prop(ext, "model");
    let identity: Vec<&str> = [harness.as_str(), model.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let identity = identity.join(" \u{b7} ");
    let (title, branch, note) = (prop(ext, "title"), prop(ext, "branch"), prop(ext, "note"));
    // A place that no reader could fill in stays away: a ring of a full context needs a number.
    let context = ext
        .number("contextPercent")
        .map(|percent| percent.clamp(0.0, 100.0).round() as u8);
    let footed = !branch.is_empty() || context.is_some() || !note.is_empty();

    frame(ext, ink, ext.flag("selected"), ext.event("onClick"))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .min_h(row())
                .child(hex_mark(
                    ext.eid("mark"),
                    ink,
                    core,
                    theme::scaled(16.),
                    working,
                ))
                .child(elided(
                    ext.eid("name"),
                    prop(ext, "name"),
                    theme::text(),
                    font(Role::Body),
                ))
                .children((!activity.is_empty()).then(|| {
                    pill(ink)
                        .h(row())
                        .max_w(px(theme::scaled(120.)))
                        .px_1p5()
                        .gap_1()
                        .children(doing_icon(doing).map(|icon| {
                            icon.with_size(theme::icon_sm()).flex_none().text_color(ink)
                        }))
                        .child(fixed(
                            activity.replace('-', " "),
                            theme::text(),
                            Role::Micro,
                        ))
                })),
        )
        .children((!identity.is_empty()).then(|| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .children((!harness.is_empty()).then(|| {
                    Icon::new(harness_icon(&harness))
                        .with_size(theme::icon_sm())
                        .flex_none()
                        .text_color(theme::text_muted())
                }))
                .child(fixed(identity, theme::text_muted(), Role::Micro).flex_1())
        }))
        .children((!title.is_empty()).then(|| {
            div().flex().flex_none().child(elided(
                ext.eid("title"),
                title,
                theme::text_muted(),
                font(Role::Label),
            ))
        }))
        .when(footed, |this| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .children((!branch.is_empty()).then(|| {
                        div()
                            .flex()
                            .min_w(px(theme::scaled(44.)))
                            .items_center()
                            .gap_1()
                            .child(
                                Icon::new(KubiqIcon::Workspace)
                                    .with_size(theme::icon_sm())
                                    .flex_none()
                                    .text_color(theme::accent()),
                            )
                            .child(fixed(branch, theme::text_muted(), Role::Micro))
                    }))
                    .children(context.map(|percent| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_1()
                            .child(progress_ring_in(
                                percent,
                                theme::scaled(12.),
                                theme::usage_tone(percent),
                            ))
                            .child(
                                fixed(format!("{percent}% ctx"), theme::text_faint(), Role::Micro)
                                    .flex_none(),
                            )
                    }))
                    .child(div().flex_1())
                    .children((!note.is_empty()).then(|| {
                        // A price is short and stays whole. A longer note gives way with the branch.
                        let short = note.chars().count() <= 10;
                        fixed(note, theme::text_muted(), Role::Micro)
                            .when(short, |this| this.flex_none())
                            .max_w(px(theme::scaled(110.)))
                    })),
            )
        })
        .into_any_element()
}

/// What a column of the board reads in (`ui::board::status_colour`).
fn status_ink(status: &str) -> Rgba {
    match status {
        "ready" => theme::info(),
        "blocked" | "failed" => theme::danger(),
        "in-progress" | "active" => theme::success(),
        "in-review" => theme::warning(),
        "done" => theme::accent_muted(),
        "abandoned" | "skipped" => theme::text_muted(),
        _ => theme::text_faint(),
    }
}

/// The swatch of a label. The same word has the same one on every card.
fn label_ink(label: &str) -> Rgba {
    let sum = label.bytes().fold(5381usize, |sum, byte| {
        sum.wrapping_mul(33) ^ usize::from(byte)
    });
    theme::project_colour(sum)
}

fn chip(label: impl Into<SharedString>, ink: Rgba) -> AnyElement {
    pill(ink)
        .h(px(theme::scaled(18.)))
        .max_w(px(theme::scaled(130.)))
        .px_1p5()
        .child(fixed(label, ink, Role::Micro))
        .into_any_element()
}

pub fn task(ext: &ExtCtx) -> AnyElement {
    let status = prop(ext, "status");
    let ink = status_ink(&status);
    let code = prop(ext, "code");
    let labels = ext.value("labels");
    let labels: Vec<String> = match &*labels {
        Value::Array(labels) => labels.iter().take(500).map(data::text).collect(),
        _ => Vec::new(),
    };
    let labels: Vec<String> = labels
        .iter()
        .map(|label| line(label))
        .filter(|label| !label.is_empty())
        .collect();
    let more = labels.len().saturating_sub(LABELS);
    let priority = match ext.text("priority").as_str() {
        "high" => Some(("high", theme::danger())),
        "low" => Some(("low", theme::text_faint())),
        _ => None,
    };
    let (assignee, progress) = (prop(ext, "assignee"), ext.number("progress"));
    let headed = !code.is_empty() || !labels.is_empty() || priority.is_some();
    let footed = !status.is_empty() || !assignee.is_empty() || progress.is_some();

    frame(ext, ink, ext.flag("selected"), ext.event("onClick"))
        .when(headed, |this| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap_1p5()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_wrap()
                            .min_w(px(0.))
                            .items_center()
                            .gap_1p5()
                            .children((!code.is_empty()).then(|| {
                                fixed(code, theme::text_faint(), Role::Micro)
                                    .flex_none()
                                    .max_w(px(theme::scaled(110.)))
                            }))
                            .children(
                                labels
                                    .iter()
                                    .take(LABELS)
                                    .map(|label| chip(label.clone(), label_ink(label))),
                            )
                            .children((more > 0).then(|| {
                                fixed(format!("+{more}"), theme::text_faint(), Role::Micro)
                            })),
                    )
                    .children(priority.map(|(word, ink)| fixed(word, ink, Role::Meta).flex_none())),
            )
        })
        .child(wrapped(prop(ext, "title"), theme::text(), Role::Body, 3).flex_none())
        .children(progress.map(|part| {
            div()
                .flex_none()
                .py_0p5()
                .child(meter(part.clamp(0.0, 1.0) as f32, ink))
        }))
        .when(footed, |this| {
            this.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .children((!status.is_empty()).then(|| {
                        div()
                            .flex()
                            .flex_none()
                            .max_w(px(theme::scaled(130.)))
                            .items_center()
                            .gap_1p5()
                            .child(status_dot(ink, theme::fade(ink, 0.2)))
                            .child(small(
                                status.replace('-', " "),
                                theme::text_muted(),
                                Role::Meta,
                            ))
                    }))
                    .children(progress.map(|part| {
                        let part = chart::format(part.clamp(0.0, 1.0), "ratio", 0.01);
                        fixed(part, theme::text_faint(), Role::Micro).flex_none()
                    }))
                    .child(div().flex_1())
                    .children((!assignee.is_empty()).then(|| {
                        div()
                            .flex()
                            .min_w(px(0.))
                            .items_center()
                            .gap_1()
                            .children(
                                icon("user", theme::text_faint())
                                    .map(|icon| icon.with_size(theme::icon_sm()).flex_none()),
                            )
                            .child(small(assignee, theme::text_muted(), Role::Meta))
                    })),
            )
        })
        .into_any_element()
}
