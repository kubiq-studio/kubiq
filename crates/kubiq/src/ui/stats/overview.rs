//! The Overview page: indicator tiles, the running agents, open projects and the activity feed.
//!
//! Every count on the page comes from one read, [`AppState::control_agents`], so the header's
//! pulse line, the tiles, the list and the project blocks cannot disagree.

use gpui::{
    AnyElement, App, Context, Focusable, FontWeight, InteractiveElement, IntoElement,
    ParentElement, PathBuilder, Rgba, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, div, point, px,
};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::ids::ProjectId;

use super::{UNKNOWN, count, humanise, plural, uptime};
use crate::app::AppState;
use crate::app::stats::ControlAgent;
use crate::state::stats::{AgentFilter, AgentState, elapsed, matches_query, now_ms, short_tokens};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    KubiqIcon, choice_group, field, harness_icon, icon_button, mono, primary_button,
    secondary_button, section_label,
};
use crate::ui::project_face::project_face;

/// The width of the right column: open projects above the activity feed.
const SIDE_WIDTH: f32 = 340.0;
/// The narrowest the agents list gets before the right column wraps under it.
const LIST_MIN: f32 = 480.0;

/// The counts the header's pulse line and the tiles agree on.
pub(crate) struct Census {
    pub working: usize,
    pub live: usize,
    pub projects: usize,
    /// Agents that wait for a permission answer, plus agents that failed.
    pub needs: usize,
}

impl Census {
    fn of(rows: &[ControlAgent], projects: usize) -> Census {
        Census {
            working: rows.iter().filter(|row| row.state.working()).count(),
            live: rows.len(),
            projects,
            needs: rows.iter().filter(|row| row.state.needs()).count(),
        }
    }
}

pub(crate) fn census(app: &AppState, cx: &Context<AppState>) -> Census {
    Census::of(&app.control_agents(cx), app.window_projects(cx).len())
}

pub(crate) fn render(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rows = app.control_agents(cx);
    let projects = app.window_projects(cx);
    let census = Census::of(&rows, projects.len());

    div()
        .flex()
        .flex_col()
        .gap_6()
        .child(tiles(app, &rows, &projects, &census, cx))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_start()
                .gap_6()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(LIST_MIN))
                        .child(agents_section(app, &rows, &projects, window, cx)),
                )
                .child(
                    div()
                        .w(px(SIDE_WIDTH))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap_6()
                        .children(super::overview_side::limits_section(app, &rows))
                        .child(super::overview_side::projects_section(
                            app, &rows, &projects, cx,
                        ))
                        .child(super::overview_side::feed_section(app, window)),
                ),
        )
        .into_any_element()
}

// ── tiles ───────────────────────────────────────────────────────────────

fn tiles(
    app: &AppState,
    rows: &[ControlAgent],
    projects: &[ProjectId],
    census: &Census,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let host = app.stats.host.as_ref();
    let idle = rows
        .iter()
        .filter(|row| row.state == AgentState::Idle)
        .count();
    let waiting = rows
        .iter()
        .filter(|row| row.state == AgentState::Waiting)
        .count();
    let failed = rows
        .iter()
        .filter(|row| row.state == AgentState::Error)
        .count();

    let live = tile("Agents live")
        .child(numeral(
            census.live.to_string(),
            host.map(|host| format!("of {} this run", host.agents_this_run)),
            theme::text_strong(),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(state_line(
                    AgentState::Running,
                    format!("{} working", census.working),
                ))
                .child(state_line(AgentState::Idle, format!("{idle} idle"))),
        )
        .child(sparkline(
            app.stats.working.iter().copied().collect(),
            census.working,
        ));

    let alert = census.needs > 0;
    let mut needs = tile("Needs attention").relative().child(numeral(
        census.needs.to_string(),
        None,
        if alert {
            theme::warning()
        } else {
            theme::text_strong()
        },
    ));
    needs = match alert {
        true => needs
            .child(top_edge(theme::warning()))
            .child(meta_line(format!(
                "{waiting} {} \u{b7} {failed} failed",
                plural(waiting, "permission", "permissions")
            )))
            .child(link("control-show-needs", "Show them", move |_, _, cx| {
                view.update(cx, |this, cx| {
                    this.set_control_filter(AgentFilter::NeedsYou, cx)
                });
            })),
        false => needs.child(meta_line("All clear".to_string())),
    };

    let names: Vec<(Rgba, SharedString)> = projects.iter().map(|id| face(*id, cx)).collect();
    let open = tile("Open projects")
        .child(numeral(
            projects.len().to_string(),
            Some("in window".to_string()),
            theme::text_strong(),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w(px(0.))
                .children(names.iter().map(|(tint, _)| dot(*tint)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_muted())
                        .child(
                            names
                                .iter()
                                .map(|(_, name)| name.to_string())
                                .collect::<Vec<_>>()
                                .join(", "),
                        ),
                ),
        );

    let host_tile = tile("Host")
        .child(host_row(
            "Memory",
            host.and_then(|host| host.rss_bytes)
                .map(humanise)
                .unwrap_or_else(|| UNKNOWN.to_string()),
        ))
        .child(host_row(
            "Uptime",
            host.map(|host| uptime(host.uptime_secs))
                .unwrap_or_else(|| UNKNOWN.to_string()),
        ))
        .child(host_row(
            "Spawned",
            count(host.map(|host| host.agents_this_run)),
        ));

    div()
        .flex()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(live)
        .child(hairline())
        .child(needs)
        .child(hairline())
        .child(open)
        .child(hairline())
        .child(host_tile)
        .into_any_element()
}

fn tile(label: &str) -> gpui::Div {
    div()
        .flex_1()
        .min_w(px(0.))
        .p_4()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_label(label))
}

fn hairline() -> impl IntoElement {
    div().w(px(1.)).flex_none().bg(theme::border())
}

/// A coloured edge laid over the top of a tile.
fn top_edge(colour: Rgba) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(theme::accent_edge()))
        .bg(colour)
}

/// A coloured edge laid over the left of a row.
fn left_edge(colour: Rgba) -> impl IntoElement {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(px(theme::accent_edge()))
        .bg(colour)
}

fn numeral(value: String, small: Option<String>, colour: Rgba) -> impl IntoElement {
    div()
        .flex()
        .items_baseline()
        .gap_1()
        .whitespace_nowrap()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Title) * 1.75)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colour)
                .child(value),
        )
        .children(small.map(|small| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(small)
        }))
}

fn meta_line(text: String) -> impl IntoElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(text)
}

fn host_row(label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(label)
        .child(mono(value, theme::text()))
}

/// A text link: an action that reads as part of the tile rather than as a button.
fn link(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::accent())
        .cursor_pointer()
        .hover(|this| this.underline())
        .child(label)
        .on_click(on_click)
}

/// The working count over the last samples: a line over a soft fill, no axes.
fn sparkline(samples: Vec<usize>, now: usize) -> impl IntoElement {
    div()
        .id("control-sparkline")
        .h(px(28.))
        .w_full()
        .mt_1()
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(format!("Working agents over time, now {now}"))
                .build(window, cx)
        })
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if samples.len() < 2 {
                        return;
                    }
                    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let top = samples.iter().copied().max().unwrap_or(0).max(1) as f32;
                    let step = w / (samples.len() - 1) as f32;
                    let at = |index: usize, value: usize| {
                        bounds.origin
                            + point(
                                px(index as f32 * step),
                                px(h - 1.0 - value as f32 / top * (h - 2.0)),
                            )
                    };

                    let mut fill = PathBuilder::fill();
                    fill.move_to(bounds.origin + point(px(0.), px(h)));
                    for (index, value) in samples.iter().enumerate() {
                        fill.line_to(at(index, *value));
                    }
                    fill.line_to(bounds.origin + point(px(w), px(h)));
                    fill.close();
                    if let Ok(path) = fill.build() {
                        window.paint_path(path, theme::success_soft());
                    }

                    let mut line = PathBuilder::stroke(px(1.5));
                    for (index, value) in samples.iter().enumerate() {
                        match index {
                            0 => line.move_to(at(index, *value)),
                            _ => line.line_to(at(index, *value)),
                        }
                    }
                    if let Ok(path) = line.build() {
                        window.paint_path(path, theme::success());
                    }
                },
            )
            .size_full(),
        )
}

// ── state marks ─────────────────────────────────────────────────────────

/// The colour a state is reported in.
fn state_colour(state: AgentState) -> Rgba {
    match state {
        AgentState::Waiting => theme::warning(),
        AgentState::Error => theme::danger(),
        AgentState::Running => theme::success(),
        AgentState::Starting | AgentState::Idle => theme::text_faint(),
    }
}

/// The state's mark. Each state has its own shape, so colour is never the only cue: a filled dot
/// for working, a square for needs you, a hollow dot for idle and starting, a diamond for failed.
fn state_mark(state: AgentState) -> AnyElement {
    let colour = state_colour(state);
    let size = px(9.);
    match state {
        AgentState::Running => div()
            .size(size)
            .flex_none()
            .rounded_full()
            .bg(colour)
            .into_any_element(),
        AgentState::Waiting => div().size(size).flex_none().bg(colour).into_any_element(),
        AgentState::Starting | AgentState::Idle => div()
            .size(size)
            .flex_none()
            .rounded_full()
            .border(px(1.5))
            .border_color(colour)
            .into_any_element(),
        AgentState::Error => div()
            .size(size)
            .flex_none()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                        let mut path = PathBuilder::fill();
                        path.move_to(bounds.origin + point(px(w / 2.), px(0.)));
                        path.line_to(bounds.origin + point(px(w), px(h / 2.)));
                        path.line_to(bounds.origin + point(px(w / 2.), px(h)));
                        path.line_to(bounds.origin + point(px(0.), px(h / 2.)));
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, colour);
                        }
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    }
}

/// A state mark with its text.
fn state_line(state: AgentState, text: String) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(state_mark(state))
        .child(text)
}

pub(super) fn dot(tint: Rgba) -> AnyElement {
    div()
        .size(px(8.))
        .flex_none()
        .rounded_full()
        .bg(tint)
        .into_any_element()
}

/// A project's colour and name, or a neutral dot and a plain name before the registry knows it.
pub(super) fn face(id: ProjectId, cx: &App) -> (Rgba, SharedString) {
    match project_face(id, cx) {
        Some(face) => (face.tint, face.name),
        None => (theme::text_faint(), SharedString::from("Project")),
    }
}

// ── running agents ──────────────────────────────────────────────────────

fn agents_section(
    app: &AppState,
    rows: &[ControlAgent],
    projects: &[ProjectId],
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let filter = app.stats.filter;
    let selected = AgentFilter::all()
        .iter()
        .position(|candidate| *candidate == filter)
        .unwrap_or(0);
    let options: Vec<(&str, Option<&str>)> = AgentFilter::all()
        .iter()
        .map(|filter| (filter.label(), None))
        .collect();

    let shown: Vec<&ControlAgent> = rows
        .iter()
        .filter(|row| {
            row.state.passes(filter)
                && matches_query(&app.stats.query, &row.name, row.task.as_deref())
        })
        .collect();

    let header = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_strong())
                        .child("Running agents"),
                )
                .child(mono(rows.len().to_string(), theme::text_muted())),
        )
        .child(div().flex_1())
        .child(choice_group(
            "control-filter",
            &options,
            selected,
            true,
            move |index, _, cx| {
                let filter = AgentFilter::all().get(index).copied().unwrap_or_default();
                view.update(cx, |this, cx| this.set_control_filter(filter, cx));
            },
        ))
        .child({
            // The page background, not the section surface, so the field reads as a field.
            let focused = app
                .control_query_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            field(theme::border(), focused)
                .w(px(200.))
                .h(px(28.))
                .px_2()
                .flex_none()
                .gap_2()
                .bg(theme::app_bg())
                .child(
                    Icon::new(IconName::Search)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .child(Input::new(&app.control_query_input).appearance(false)),
                )
        });

    let body = if rows.is_empty() {
        let view = cx.entity();
        empty(
            "No agents running",
            primary_button(
                "control-empty-new-agent",
                Some(IconName::Plus),
                "New Agent",
                move |_, window, cx| {
                    view.update(cx, |this, cx| this.open_new_agent_direct(window, cx));
                },
            )
            .into_any_element(),
        )
    } else if shown.is_empty() {
        let view = cx.entity();
        empty(
            "No matching agents",
            secondary_button(
                "control-show-all",
                None,
                "Show all",
                move |_, window, cx| {
                    view.update(cx, |this, cx| this.show_all_control_agents(window, cx));
                },
            )
            .into_any_element(),
        )
    } else {
        let mut list = div().flex().flex_col();
        let mut index = 0;
        for project in projects {
            let group: Vec<&ControlAgent> = shown
                .iter()
                .copied()
                .filter(|row| row.project == *project)
                .collect();
            if group.is_empty() {
                continue;
            }
            let (tint, name) = face(*project, cx);
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .pt_2()
                    .pb_1()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_muted())
                    .child(dot(tint))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(name))
                    .child(mono(group.len().to_string(), theme::text_faint())),
            );
            for row in group {
                list = list.child(agent_row(app, row, index, cx));
                index += 1;
            }
        }
        list.into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(header)
        .child(body)
        .into_any_element()
}

fn empty(title: &'static str, action: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_3()
        .py_8()
        .child(
            Icon::new(KubiqIcon::ModeAgents)
                .with_size(Size::Large)
                .text_color(theme::text_faint()),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(title),
        )
        .child(action)
        .into_any_element()
}

fn agent_row(
    app: &AppState,
    row: &ControlAgent,
    index: usize,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let ring = app
        .workbench
        .settings
        .quota(&row.harness, &row.account)
        .and_then(|snapshot| {
            crate::ui::kit::quota_ring(("control-quota", index), snapshot, 14., now_ms())
        });
    let (project, agent, state) = (row.project, row.agent, row.state);
    let now = now_ms();

    let open_tip: SharedString = format!("Open {}, {}", row.name, state.label()).into();
    let main = {
        let view = view.clone();
        div()
            .id(("control-open", index))
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .gap_0p5()
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w(px(0.))
                    .child(
                        Icon::new(harness_icon(&row.harness))
                            .with_size(Size::Small)
                            .text_color(theme::text_muted()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(260.))
                            .truncate()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(row.name.clone()),
                    )
                    .children(ring)
                    .children(row.model.clone().map(|model| {
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(theme::font(Family::Chrome, Role::Meta))
                            .text_color(theme::text_muted())
                            .child(model)
                    })),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_faint())
                    .child(row.task.clone().unwrap_or_else(|| UNKNOWN.to_string())),
            )
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(open_tip.clone()).build(window, cx)
            })
            .on_click(move |_, _, cx| {
                view.update(cx, |this, cx| this.open_control_agent(project, agent, cx));
            })
    };

    let mark = div()
        .w(px(96.))
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(match state {
            AgentState::Starting | AgentState::Idle => theme::text_muted(),
            _ => theme::text(),
        })
        .child(state_mark(state))
        .child(state.label());

    let stats = mono(
        format!(
            "{} \u{b7} {}",
            row.started_at
                .map(|at| elapsed(now - at))
                .unwrap_or_else(|| UNKNOWN.to_string()),
            row.tokens
                .map(short_tokens)
                .unwrap_or_else(|| UNKNOWN.to_string())
        ),
        theme::text_faint(),
    )
    .text_size(theme::font(Family::Chrome, Role::Meta))
    .w(px(96.))
    .flex_none()
    .text_right();

    let mut actions = div().flex().items_center().gap_1().flex_none();
    match state {
        AgentState::Waiting => {
            let allow = view.clone();
            let deny = view.clone();
            actions = actions
                .child(primary_button(
                    ("control-allow", index),
                    None,
                    "Allow",
                    move |_, _, cx| {
                        allow.update(cx, |this, cx| this.control_answer(project, agent, true, cx));
                    },
                ))
                .child(secondary_button(
                    ("control-deny", index),
                    None,
                    "Deny",
                    move |_, _, cx| {
                        deny.update(cx, |this, cx| {
                            this.control_answer(project, agent, false, cx)
                        });
                    },
                ));
        }
        AgentState::Error => {
            let retry = view.clone();
            actions = actions.child(secondary_button(
                ("control-retry", index),
                None,
                "Retry",
                move |_, _, cx| {
                    retry.update(cx, |this, cx| this.control_retry(project, agent, cx));
                },
            ));
        }
        _ => {}
    }
    let stop = view.clone();
    actions = actions.child(icon_button(
        ("control-stop", index),
        KubiqIcon::ActionStop,
        format!("Stop {}", row.name),
        false,
        move |_, _, cx| {
            stop.update(cx, |this, cx| this.ask_stop_agent(project, agent, cx));
        },
    ));

    let mut root = div()
        .id(("control-row", index))
        .relative()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .border_t_1()
        .border_color(theme::border())
        .hover(|this| this.bg(theme::hover()));
    root = match state {
        AgentState::Waiting => root
            .bg(theme::warning_soft())
            .child(left_edge(theme::warning())),
        AgentState::Error => root.child(left_edge(theme::danger())),
        _ => root,
    };
    root.child(main)
        .child(mark)
        .child(stats)
        .child(actions)
        .into_any_element()
}
