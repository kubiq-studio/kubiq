//! The Overview page's right column — open projects and the activity feed — and the Stop
//! confirm its rows raise.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba,
    StatefulInteractiveElement, Styled, StyledText, TextRun, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::git::GitHead;
use kubiq_proto::ids::ProjectId;

use super::overview::{dot, face};
use super::plural;
use crate::app::AppState;
use crate::app::stats::{ControlAgent, agent_name};
use crate::state::RailMode;
use crate::state::stats::{FEED_SHOWN, FeedItem, FeedKind, now_ms, relative_time};
use crate::theme::{self, Family, Role};
use crate::ui::handler;
use crate::ui::kit::{KubiqIcon, ghost_button, modal, modal_note, mono, section_label};

// ── open projects ───────────────────────────────────────────────────────

pub(super) fn projects_section(
    app: &AppState,
    rows: &[ControlAgent],
    projects: &[ProjectId],
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut list = div().flex().flex_col();
    for (index, project) in projects.iter().enumerate() {
        list = list.child(project_block(app, rows, *project, index, cx));
    }
    if projects.is_empty() {
        list = list.child(
            div()
                .p_3()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child("No project is open in this window."),
        );
    }
    side_panel("Open projects", list.into_any_element())
}

/// One ring per login of [`AppState::control_logins`] that has a reading, from the shared quota
/// store, with what each of its bands says. `None` when no login has one.
pub(super) fn limits_section(app: &AppState, rows: &[ControlAgent]) -> Option<AnyElement> {
    let now = now_ms();
    let lines: Vec<AnyElement> = app
        .control_logins(rows)
        .into_iter()
        .enumerate()
        .filter_map(|(index, (harness, account))| {
            let snapshot = app.workbench.settings.quota(&harness, &account)?;
            let ring = crate::ui::kit::quota_ring(("limits-ring", index), snapshot, 24., now)?;
            // The two windows the ring draws, in its order: the outer band first.
            let readings = snapshot.windows().into_iter().take(2).enumerate();
            let readings = readings.map(|(band, gauge)| {
                let tone = gauge
                    .reading
                    .used_pct()
                    .map_or(theme::text_muted(), theme::usage_tone);
                div()
                    .flex()
                    .gap_1()
                    .when(band > 0, |it| {
                        it.child(div().text_color(theme::text_faint()).child("\u{b7}"))
                    })
                    .child(div().text_color(tone).child(gauge.reading.say()))
            });
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1p5()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .child(ring)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(app.workbench.harness_title(&harness, &account)),
                    )
                    .child(div().flex().flex_none().gap_1().children(readings))
                    .into_any_element(),
            )
        })
        .collect();
    (!lines.is_empty()).then(|| {
        let list = div().flex().flex_col().children(lines);
        side_panel("Limits", list.into_any_element())
    })
}

fn project_block(
    app: &AppState,
    rows: &[ControlAgent],
    project: ProjectId,
    index: usize,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let (tint, name) = face(project, cx);
    let live = rows.iter().filter(|row| row.project == project).count();
    let needs = rows
        .iter()
        .filter(|row| row.project == project && row.state.needs())
        .count();

    let state = match needs {
        0 => div()
            .text_color(theme::text_muted())
            .child(format!("{live} {}", plural(live, "agent", "agents"))),
        n => div()
            .text_color(theme::warning())
            .child(format!("{n} {} you", plural(n, "needs", "need"))),
    };

    let git = app.held_project(project).and_then(|open| open.git.as_ref());
    let mut meta = Vec::new();
    if let Some(git) = git {
        let branch = match &git.head {
            GitHead::Branch(name) | GitHead::Unborn(name) => name.clone(),
            GitHead::Detached { short_id } => short_id.clone(),
        };
        meta.push(format!("\u{2387} {branch}"));
        if let Some(counts) = git.counts {
            let changed = counts.staged + counts.modified + counts.untracked + counts.conflicted;
            meta.push(match changed {
                0 => "clean".to_string(),
                n => format!("{n} changed"),
            });
        }
    }
    meta.push(format!("{live} live"));

    let quick = |label: &'static str, mode: RailMode, slot: usize| {
        let view = view.clone();
        div()
            .id(("control-project-link", index * 3 + slot))
            .px_2()
            .py_0p5()
            .border_1()
            .border_color(theme::border())
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .text_color(theme::text_muted())
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()).text_color(theme::text()))
            .child(label)
            .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.open_control_project(project, mode, cx));
            })
    };

    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .when(index > 0, |this| {
            this.border_t_1().border_color(theme::border())
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .child(dot(tint))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(name),
                )
                .child(state.text_size(theme::font(Family::Chrome, Role::Meta))),
        )
        .child(
            mono(meta.join(" \u{b7} "), theme::text_muted())
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .truncate(),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .mt_1()
                .child(quick("IDE", RailMode::IDE, 0))
                .child(quick("Git", RailMode::GIT, 1))
                .child(quick("Agents", RailMode::AGENTS, 2)),
        )
        .into_any_element()
}

// ── activity feed ───────────────────────────────────────────────────────

pub(super) fn feed_section(app: &AppState, window: &Window) -> AnyElement {
    let now = now_ms();
    let mut list = div().flex().flex_col().py_1();
    let items: Vec<&FeedItem> = app.stats.feed.iter().take(FEED_SHOWN).collect();
    if items.is_empty() {
        list = list.child(
            div()
                .px_3()
                .py_2()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child("Nothing has happened yet."),
        );
    }
    for item in items {
        let (icon, tone) = feed_icon(item.kind);
        list = list.child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .px_3()
                .py_2()
                .child(icon.with_size(Size::Small).text_color(tone).mt(px(2.)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(theme::font(Family::Chrome, Role::Dense))
                        .text_color(theme::text())
                        .child(feed_text(&item.text, window)),
                )
                .child(
                    mono(relative_time(now, item.at), theme::text_muted())
                        .text_size(theme::font(Family::Chrome, Role::Micro))
                        .whitespace_nowrap()
                        .mt(px(2.)),
                ),
        );
    }
    side_panel("Activity", list.into_any_element())
}

/// The icon and the tone of one feed entry.
fn feed_icon(kind: FeedKind) -> (Icon, Rgba) {
    match kind {
        FeedKind::Started => (Icon::new(IconName::Plus), theme::info()),
        FeedKind::Ready => (Icon::new(KubiqIcon::PaneWriting), theme::success()),
        FeedKind::Permission => (Icon::new(KubiqIcon::PaneAwaiting), theme::warning()),
        FeedKind::Finished | FeedKind::Allowed => {
            (Icon::new(KubiqIcon::GitAdded), theme::success())
        }
        FeedKind::Failed | FeedKind::Stopped => (Icon::new(KubiqIcon::ActionStop), theme::danger()),
        FeedKind::Denied => (Icon::new(IconName::Close), theme::warning()),
        FeedKind::Retry => (Icon::new(KubiqIcon::RunnerKubiq), theme::info()),
        FeedKind::MissionCreated => (Icon::new(KubiqIcon::ModeTasks), theme::info()),
    }
}

/// A feed sentence, with each span between backticks drawn in the mono face. The backticks
/// themselves are not drawn.
fn feed_text(text: &str, window: &Window) -> StyledText {
    let base = window.text_style().font();
    let code = gpui::Font {
        family: theme::MONO_FONT.into(),
        ..base.clone()
    };
    let mut plain = String::new();
    let mut runs = Vec::new();
    for (index, span) in text.split('`').enumerate() {
        if span.is_empty() {
            continue;
        }
        plain.push_str(span);
        runs.push(TextRun {
            len: span.len(),
            font: if index % 2 == 1 {
                code.clone()
            } else {
                base.clone()
            },
            color: theme::text().into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    StyledText::new(plain).with_runs(runs)
}

/// A bordered block of the right column, with its heading.
fn side_panel(title: &'static str, body: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(
            div()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme::border())
                .child(section_label(title)),
        )
        .child(body)
        .into_any_element()
}

// ── the Stop confirm ────────────────────────────────────────────────────

/// The question Stop asks before it kills a harness. Painted at the window root by `ui::shell`.
pub(crate) fn stop_confirm(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let name = app
        .stats
        .confirm_stop
        .and_then(|(project, agent)| {
            app.held_project(project)
                .map(|open| agent_name(open, agent))
        })
        .unwrap_or_else(|| "this agent".to_string());

    let body = div()
        .pt_3()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .gap_1()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child("Stop")
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{name}?")),
                ),
        )
        .child(modal_note(
            "Its current tool run is cancelled. The conversation is kept, so you can resume it \
             later from the Agents mode.",
        ))
        .into_any_element();

    let cancel = entity.clone();
    let confirm = entity.clone();
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "control-stop-cancel",
            None,
            "Cancel",
            move |_, _, cx| cancel.update(cx, |this, cx| this.dismiss_stop_agent(cx)),
        ))
        .child(
            div()
                .id("control-stop-confirm")
                .h(px(26.))
                .px_2p5()
                .flex()
                .flex_none()
                .items_center()
                .bg(theme::danger())
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::on_accent())
                .cursor_pointer()
                .hover(|this| this.bg(theme::fade(theme::danger(), 0.85)))
                .child("Stop agent")
                .on_click(move |_, _, cx| {
                    confirm.update(cx, |this, cx| this.confirm_stop_agent(cx))
                }),
        )
        .into_any_element();

    modal(
        "control-stop-dialog",
        theme::danger(),
        "Stop agent",
        body,
        footer,
        handler(&entity, |this, _, cx| this.dismiss_stop_agent(cx)),
        window,
    )
}
