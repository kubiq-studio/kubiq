//! The list down the side of the agents screen: every mission, every session, every agent in it,
//! and what each one is doing.
//!
//! It lists **every conversation this window holds**, not what is on screen. That is the point of
//! it: a column is one conversation and there are only ever a few of them, so the list is the one
//! place the whole project is visible at once — and an agent the user has benched is still here,
//! marked, rather than gone. What it does not list is an agent this window cannot talk to, which
//! is what `AgentsView::live_agents` answers for every reader on this screen.
//!
//! **The Missions section sits above the sessions (M14)**, one row per mission not `Done` or
//! `Abandoned`, and folds to a roster rather than to nothing — a mission is what the user came for,
//! a session is what carries it. **The session groups below stay exactly as they are.** An agent
//! inside a mission carries a small chip there rather than being lifted out: one conversation is
//! never listed as two different things, and that rule is the whole point of the section above it.
//!
//! **The Kubiq agent is on top**, in every project, because it works over all of them (`D342`). In the
//! modes over the whole window the list has every open project, each under its own name, and no
//! Missions section.
//!
//! One click reveals: an agent already in a column comes to the front of it, and a benched one
//! opens a column of its own. In **All Teams** it selects the card. A session's row folds it away; a mission's own chevron folds it to
//! its roster, and clicking the rest of its row opens the mission panel instead.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Rgba, StatefulInteractiveElement, Styled, div, px, relative,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, IconName, Sizable as _, Size};

use kubiq_proto::ids::ProjectId;
use kubiq_proto::messages::KUBIQ_DEFINITION;
use kubiq_proto::mission::{MissionSnapshot, Phase};
use kubiq_proto::work::{AgentId, WorkAgent, WorkSession};
use kubiq_proto::workspace::WorkspaceBinding;

use crate::app::{AppState, KubiqStatus};
use crate::state::WindowRegistry;
use crate::state::agents::{AgentsView, WorkspaceGroup, workspace_groups};
use crate::state::work::WorkProjection;
use crate::theme;
use crate::ui::conversation::ConversationView;
use crate::ui::eid;
use crate::ui::kit::{
    badge, elided, elided_with, icon_button, mono, panel, panel_header, section_label, state_chip,
    status_dot,
};
use crate::ui::mission::panel::{mission_hex, phase_colour};
use crate::ui::project_face::project_face;

pub fn render(app: &AppState, cx: &mut Context<AppState>) -> impl IntoElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    if let Some(agents) = app.explorer_agents(cx) {
        // The agent over every open project is above what belongs to one of them (`D342`).
        rows.push(kubiq_row(app, agents, cx));
        if app.workbench.rail_mode.spans_window() {
            for project in app.teams_projects(cx) {
                rows.extend(project_section(app, project, agents, cx));
            }
        } else if let (Some(work), Some(project)) = (app.work(cx), app.project(cx)) {
            rows.extend(missions_section(app, work, agents, cx));
            rows.extend(session_rows(app, project, work, agents, "", cx));
        }
    }

    panel()
        .child(panel_header("Agents", collapse_all(app, cx)))
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .border_t_1()
                .border_color(theme::border())
                .child(
                    div()
                        .id("agents-sidebar")
                        .size_full()
                        .flex()
                        .flex_col()
                        .overflow_y_scroll()
                        .track_scroll(&app.agents_scroll)
                        .children(if rows.is_empty() {
                            vec![
                                div()
                                    .p_3()
                                    .child(mono("nothing running", theme::text_faint()))
                                    .into_any_element(),
                            ]
                        } else {
                            rows
                        }),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(Scrollbar::vertical(&app.agents_scroll)),
                ),
        )
}

/// The Kubiq agent: the row of any agent with its own badge while it runs, else a row that says where
/// it is. A click shows it, brings it back or starts it.
fn kubiq_row(app: &AppState, agents: &AgentsView, cx: &mut Context<AppState>) -> AnyElement {
    let status = app.kubiq_status(cx);
    if let KubiqStatus::Here(id) = status
        && let Some(agent) = app.teams_agent(id, cx)
    {
        let benched = is_benched(app, agents, id);
        // The badge takes the place of the identity, which would squeeze the title out. A title that
        // is still the name of the agent needs no badge.
        let mut label = app.agent_label(agent);
        label.identity = Default::default();
        let badge = (label.title != KUBIQ_DEFINITION)
            .then(|| (KUBIQ_DEFINITION.to_string(), theme::accent()));
        return agent_row(app, label, agent, benched, badge, cx);
    }
    let error = app.stats.kubiq.error.clone();
    let (state, tip) = match status {
        KubiqStatus::Elsewhere => ("in another window", "Go to the window that has it"),
        KubiqStatus::Starting => ("starting", "The Kubiq agent starts"),
        KubiqStatus::Stopped => ("stopped", "Restore the Kubiq agent"),
        _ if error.is_some() => ("failed", ""),
        _ => ("start", "Start the agent over every open project"),
    };
    let tone = match error {
        Some(_) => theme::danger(),
        None => theme::text_faint(),
    };
    let tip = error.unwrap_or_else(|| tip.to_string());
    div()
        .id("agents-kubiq")
        .h(px(28.))
        .pl_3()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::Bot)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Body))
                .text_color(theme::text_muted())
                .child("Kubiq agent"),
        )
        .child(
            mono(state, tone)
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(cx.listener(|this, _, _, cx| this.wake_kubiq_agent(cx)))
        .into_any_element()
}

/// Whether the list draws an agent as one that is not on screen. The canvas has every agent, so
/// there is no bench beside it.
fn is_benched(app: &AppState, agents: &AgentsView, id: AgentId) -> bool {
    app.workbench.rail_mode.is_columns() && !agents.on_screen(id)
}

/// One project in the list of the window: its name, and its sessions under it. Nothing for a project
/// with no agents.
fn project_section(
    app: &AppState,
    project: ProjectId,
    agents: &AgentsView,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let Some(open) = app.held_project(project) else {
        return Vec::new();
    };
    let count = listed(app, &open.work, agents, cx).len();
    if count == 0 {
        return Vec::new();
    }
    let key = project.to_string();
    let shut = agents.is_workspace_collapsed(&key);
    let mut rows = vec![project_heading(project, &key, count, shut, cx)];
    if !shut {
        rows.extend(session_rows(app, project, &open.work, agents, &key, cx));
    }
    rows
}

/// The heading of a project: a fold chevron, its colour, its name, and how many agents run there.
fn project_heading(
    project: ProjectId,
    key: &str,
    count: usize,
    shut: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let face = project_face(project, cx);
    let tint = face.as_ref().map_or(theme::text_faint(), |face| face.tint);
    let name = face.map_or_else(|| "Unnamed project".into(), |face| face.name);
    let key = key.to_string();
    div()
        .id(eid("agents-project", project))
        .h(px(28.))
        .pl_1()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(if shut {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme::text_muted()),
                ),
        )
        .child(status_dot(tint, theme::pane_bg()))
        .child(elided(
            eid("agents-project-name", project),
            name,
            theme::text_strong(),
            theme::font(theme::Family::Conversation, theme::Role::Body),
        ))
        .child(
            mono(format!("{count}"), theme::text_faint())
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_agents_workspace(&key, cx)))
        .into_any_element()
}

/// The agents of one project that the list draws under a session. The Kubiq agent has a row of its
/// own.
fn listed<'a>(
    app: &AppState,
    work: &'a WorkProjection,
    agents: &AgentsView,
    cx: &App,
) -> Vec<&'a WorkAgent> {
    let kubiq = app.kubiq_agent(cx);
    let mut live = agents.live_agents(work);
    live.retain(|agent| Some(agent.id) != kubiq);
    live
}

/// The sessions of one project, under a heading for each workspace where it has several. `prefix`
/// goes in front of the fold keys, because two projects can each have a workspace of one name.
fn session_rows(
    app: &AppState,
    project: ProjectId,
    work: &WorkProjection,
    agents: &AgentsView,
    prefix: &str,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    // Which mission each agent belongs to, by its own active roster — built once here rather
    // than searched per row, since every agent row asks. A chip rather than a second listing:
    // the agent stays right where its session already puts it.
    let chips = mission_chips(app, project, work);

    // A session nobody is working in is not drawn: the list is about agents, and a header
    // with nothing under it says only that the session exists.
    let live = listed(app, work, agents, cx);
    let drawn: Vec<(&WorkSession, Vec<&WorkAgent>)> = work
        .sessions
        .iter()
        .filter_map(|session| {
            let members: Vec<&WorkAgent> = live
                .iter()
                .copied()
                .filter(|agent| agent.session == session.id)
                .collect();
            (!members.is_empty()).then_some((session, members))
        })
        .collect();
    let sessions: Vec<&WorkSession> = drawn.iter().map(|(session, _)| *session).collect();
    let (owner, main_branch) = workspace_context(app, project, cx);

    // **A workspace heading over its sessions** once a linked workspace has agents (D254).
    // The groups under it keep their own bar and take no further indent.
    let Some(groups) = workspace_groups(&sessions, owner.as_ref(), main_branch.as_deref()) else {
        for (session, members) in &drawn {
            rows.push(session_group(
                app, work, agents, session, members, &chips, cx,
            ));
        }
        return rows;
    };
    for mut group in groups {
        let members_of = |session: &WorkSession| {
            drawn
                .iter()
                .find(|(held, _)| held.id == session.id)
                .map(|(_, members)| members)
        };
        let count: usize = group
            .sessions
            .iter()
            .filter_map(|session| members_of(session))
            .map(Vec::len)
            .sum();
        let title = group.binding.and_then(|binding| {
            let (WorkspaceBinding::Mission(task) | WorkspaceBinding::Task(task)) = binding;
            work.task(task).map(|task| task.title.clone())
        });
        if !prefix.is_empty() {
            group.key = format!("{prefix}/{}", group.key);
        }
        let shut = agents.is_workspace_collapsed(&group.key);
        rows.push(workspace_heading(&group, title, count, shut, cx));
        if shut {
            continue;
        }
        for session in &group.sessions {
            if let Some(members) = members_of(session) {
                rows.push(session_group(
                    app, work, agents, session, members, &chips, cx,
                ));
            }
        }
    }
    rows
}

/// The one control in the header: fold every session, or open every one. The Missions section
/// folds separately, row by row — it is a short list read at a glance, not a wall of sessions this
/// switch exists to tame.
fn collapse_all(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let sessions: Vec<_> = app
        .teams_projects(cx)
        .into_iter()
        .filter_map(|project| app.held_project(project))
        .flat_map(|open| open.work.sessions.iter().map(|session| session.id))
        .collect();
    let all_shut = app.explorer_agents(cx).is_some_and(|agents| {
        !sessions.is_empty() && sessions.iter().all(|id| agents.is_collapsed(*id))
    });

    div()
        .id("agents-fold-all")
        .size(px(22.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::ChevronsUpDown)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            for id in &sessions {
                let shut = this
                    .explorer_agents(cx)
                    .is_some_and(|agents| agents.is_collapsed(*id));
                if shut == all_shut {
                    this.toggle_agents_session(*id, cx);
                }
            }
        }))
        .into_any_element()
}

// ── the Missions section (M14) ────────────────────────────────────────

/// Every mission not `Done` or `Abandoned`, most recently active first — closed ones sorted
/// last and drawn only once [`AgentsView::show_closed_missions`] is on, the same "most recently
/// active work" judgement [`AppState::open_missions`] and the board's own mission filter already
/// make.
fn missions_section(
    app: &AppState,
    work: &WorkProjection,
    agents: &AgentsView,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let Some(open) = app.open_project(cx) else {
        return Vec::new();
    };
    let has_closed = open
        .missions
        .values()
        .any(|record| matches!(record.phase, Phase::Done | Phase::Abandoned));
    let show_closed = agents.show_closed_missions;
    let mut missions: Vec<(&kubiq_proto::work::TaskRecord, &MissionSnapshot)> = open
        .missions
        .values()
        .filter(|record| show_closed || !matches!(record.phase, Phase::Done | Phase::Abandoned))
        .filter_map(|record| work.task(record.task_id).map(|task| (task, record)))
        .collect();
    // The header — and `New mission` on it — is drawn whenever a project is open, whether or not
    // it has a mission yet: that button is how the first one gets made.
    missions.sort_by(|(a_task, a_rec), (b_task, b_rec)| {
        let rank = |phase: Phase| matches!(phase, Phase::Done | Phase::Abandoned) as u8;
        rank(a_rec.phase)
            .cmp(&rank(b_rec.phase))
            .then_with(|| b_task.updated_at.cmp(&a_task.updated_at))
    });

    let mut rows: Vec<AnyElement> = vec![missions_header(has_closed, show_closed, cx)];
    for (task, record) in missions {
        rows.push(mission_row(app, work, agents, task, record, cx));
        if agents.is_mission_expanded(task.id) {
            rows.extend(mission_roster(app, work, agents, record, cx));
        }
    }
    rows
}

/// The section's own header: the label, `New agent` beside `New mission` (M14's own last line),
/// and the *show closed* toggle — drawn only when there is something behind it to show.
fn missions_header(has_closed: bool, show_closed: bool, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .h(px(26.))
        .pl_3()
        .pr_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .child(section_label("Missions"))
        .child(div().flex_1().min_w(px(0.)))
        .children(has_closed.then(|| {
            div()
                .id("agents-missions-show-closed")
                .h(px(20.))
                .px_1p5()
                .flex()
                .flex_none()
                .items_center()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(
                        if show_closed {
                            "hide closed"
                        } else {
                            "show closed"
                        },
                        theme::text_faint(),
                    )
                    .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_show_closed_missions(cx)))
                .into_any_element()
        }))
        .child(
            icon_button(
                "agents-missions-new-agent",
                IconName::Bot,
                "New agent",
                false,
                cx.listener(|this, _, window, cx| this.open_new_agent_direct(window, cx)),
            )
            .size(px(22.)),
        )
        .child(
            icon_button(
                "agents-missions-new",
                IconName::Plus,
                "New mission",
                false,
                cx.listener(|this, _, window, cx| this.open_new_mission(window, cx)),
            )
            .size(px(22.)),
        )
        .into_any_element()
}

/// One mission's row: the hexagon [`mission_hex`] draws everywhere else, a phase chip, the key and
/// title, the roster's size and a *needs you* dot from the snapshot's `needs_you`. The chevron alone expands
/// to the roster; the rest of the row opens the mission panel, exactly as a session's members open
/// a column.
fn mission_row(
    app: &AppState,
    work: &WorkProjection,
    agents: &AgentsView,
    task: &kubiq_proto::work::TaskRecord,
    mission: &MissionSnapshot,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let task_id = task.id;
    let expanded = agents.is_mission_expanded(task_id);
    let roster_size = roster_of(work, agents, mission).len();
    let needs_you = !mission.needs_you.is_empty();
    let term = app.mission_term(cx);

    div()
        .id(eid("agents-mission-row", task_id))
        .h(px(28.))
        .pl_1()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .hover(|this| this.bg(theme::hover()))
        .child(
            div()
                .id(eid("agents-mission-fold", task_id))
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    Icon::new(if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme::text_muted()),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_mission_row(task_id, cx))),
        )
        .child(mission_hex(
            work,
            mission,
            eid("agents-mission-hex", task_id),
            13.,
            cx,
        ))
        .child(state_chip(
            mission.phase.label(),
            phase_colour(mission.phase),
            0.85,
        ))
        .child(
            div()
                .id(eid("agents-mission-open", task_id))
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .gap_1p5()
                .cursor_pointer()
                .children(task.key.clone().map(|key| mono(key, theme::text_muted())))
                .child(elided(
                    eid("agents-mission-title", task_id),
                    task.title.clone(),
                    theme::text(),
                    theme::font(theme::Family::Conversation, theme::Role::Body),
                ))
                .on_click(cx.listener(move |this, _, _, cx| this.open_mission_panel(task_id, cx))),
        )
        .children(needs_you.then(|| {
            status_dot(
                crate::ui::work::doing_colour(crate::state::status::Doing::NeedsYou),
                theme::pane_bg(),
            )
        }))
        .child(
            mono(format!("{roster_size}"), theme::text_faint())
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(term.clone()).build(window, cx)
        })
        .into_any_element()
}

/// The mission's roster, drawn while its row is expanded — the same click [`agent_row`]'s own
/// session members answer with, opening a column.
fn mission_roster(
    app: &AppState,
    work: &WorkProjection,
    agents: &AgentsView,
    mission: &MissionSnapshot,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let roster = roster_of(work, agents, mission);
    if roster.is_empty() {
        return vec![
            div()
                .pl_5()
                .pr_3()
                .pb_1()
                .flex()
                .flex_none()
                .child(mono("no agents yet", theme::text_faint()))
                .into_any_element(),
        ];
    }
    roster
        .into_iter()
        .map(|agent| {
            agent_row(
                app,
                work.label(agent),
                agent,
                is_benched(app, agents, agent.id),
                None,
                cx,
            )
        })
        .collect()
}

/// A mission's agents — the snapshot's live planner and workers — resolved to the agents this
/// window can actually talk to, the same narrowing every reader on this screen goes through,
/// `AgentsView::live_agents`. A stopped worker leaves its mission group.
fn roster_of<'a>(
    work: &'a WorkProjection,
    agents: &AgentsView,
    mission: &MissionSnapshot,
) -> Vec<&'a WorkAgent> {
    mission
        .agents
        .iter()
        .filter_map(|agent| work.agent(*agent))
        .filter(|agent| agents.is_live(agent.id))
        .collect()
}

/// Which mission each live agent belongs to — its label (key, or title) and the phase colour the
/// rest of this window's mission rows already wear — read once from every mission's active roster
/// rather than searched per agent row.
fn mission_chips(
    app: &AppState,
    project: ProjectId,
    work: &WorkProjection,
) -> HashMap<AgentId, (String, Rgba)> {
    let Some(open) = app.held_project(project) else {
        return HashMap::new();
    };
    open.missions
        .values()
        .flat_map(|record| {
            let colour = phase_colour(record.phase);
            let label = work
                .task(record.task_id)
                .map(|task| task.key.clone().unwrap_or_else(|| task.title.clone()))
                .unwrap_or_default();
            record
                .agents
                .iter()
                .map(move |agent| (*agent, (label.clone(), colour)))
                .collect::<Vec<_>>()
        })
        .collect()
}

// ── sessions (unchanged in shape) ──────────────────────────────────────

/// One session and its agents.
///
/// **The edge belongs to the group, not to its header.** It carries the worst thing happening in
/// the session, and a bar down the whole group is what makes the rows under it read as that
/// session's rather than as a flat list with a heading in it.
fn session_group(
    app: &AppState,
    work: &WorkProjection,
    agents: &AgentsView,
    session: &WorkSession,
    members: &[&WorkAgent],
    chips: &HashMap<AgentId, (String, Rgba)>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let shut = agents.is_collapsed(session.id);
    let mut group = div()
        .flex()
        .flex_none()
        .flex_col()
        .border_l(px(theme::accent_edge()))
        .border_color(worst_of(members))
        .child(session_row(session, members.len(), shut, cx));

    if !shut {
        group = group
            .child(note_row(work, session))
            .children(members.iter().map(|agent| {
                agent_row(
                    app,
                    work.label(agent),
                    agent,
                    is_benched(app, agents, agent.id),
                    chips.get(&agent.id).cloned(),
                    cx,
                )
            }));
    }
    group.into_any_element()
}

// ── workspace headings (D254) ─────────────────

/// The owner project's record and the main workspace's branch, for the workspace headings. The
/// branch comes from the host's last workspace list, else from the overview of the main workspace
/// when it is the root on screen.
fn workspace_context(
    app: &AppState,
    root: ProjectId,
    cx: &Context<AppState>,
) -> (Option<kubiq_proto::projects::ProjectRecord>, Option<String>) {
    let owner = app.project_of(root, cx);
    let record = WindowRegistry::read(cx)
        .project(owner)
        .map(|snapshot| snapshot.record.clone());
    let main_branch = app
        .workspace_rows(owner, cx)
        .and_then(|rows| rows.iter().find(|row| row.main))
        .and_then(|row| row.branch.clone())
        .or_else(|| {
            let open = app.held_project(root).filter(|_| root == owner)?;
            match &open.git.as_ref()?.head {
                kubiq_proto::git::GitHead::Branch(name) => Some(name.clone()),
                _ => None,
            }
        });
    (record, main_branch)
}

/// A workspace's heading, in the `MISSIONS` heading's style: a fold chevron, `⎇ <branch>`, the
/// bound task's or mission's title faint after it, and how many agents run there. A click on the
/// label switches the window to that workspace.
fn workspace_heading(
    group: &WorkspaceGroup,
    title: Option<String>,
    count: usize,
    shut: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = group.key.clone();
    let root = group.id;
    let id = |part: &str| ElementId::Name(format!("agents-workspace-{part}-{key}").into());

    div()
        .id(id("row"))
        .h(px(26.))
        .pl_1()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .id(id("fold"))
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(
                    Icon::new(if shut {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme::text_muted()),
                )
                .on_click({
                    let key = key.clone();
                    cx.listener(move |this, _, _, cx| this.toggle_agents_workspace(&key, cx))
                }),
        )
        .child(
            div()
                .id(id("label"))
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .gap_1p5()
                .when(root.is_some(), |this| {
                    this.cursor_pointer().hover(|this| this.bg(theme::hover()))
                })
                .child(
                    div()
                        .flex_none()
                        .text_size(theme::font(theme::Family::Chrome, theme::Role::Micro))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_faint())
                        .child(format!("\u{2387} {}", group.branch)),
                )
                .children(title.map(|title| {
                    elided(
                        id("title"),
                        title,
                        theme::text_faint(),
                        theme::font(theme::Family::Chrome, theme::Role::Micro),
                    )
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(root) = root {
                        this.switch_workspace(root, cx);
                    }
                }))
                .when(root.is_some(), |this| {
                    this.tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new("Switch to this workspace")
                            .build(window, cx)
                    })
                }),
        )
        .child(
            mono(format!("{count}"), theme::text_faint())
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        .into_any_element()
}

/// A session's header: whether it is folded, its name, and how many agents are in it. The whole
/// row folds the group. Whether it runs in a linked workspace is the workspace heading's to say.
fn session_row(
    session: &WorkSession,
    members: usize,
    shut: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = session.id;

    div()
        .id(eid("agents-session", id))
        .h(px(28.))
        .pl_1()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        // The whole row folds, so the chevron is a mark rather than a control of its own.
        .child(
            div()
                .size(px(16.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(if shut {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .with_size(Size::XSmall)
                    .text_color(theme::text_muted()),
                ),
        )
        .child(elided(
            eid("agents-session-name", id),
            session.name.clone(),
            theme::text(),
            theme::font(theme::Family::Conversation, theme::Role::Body),
        ))
        .child(
            mono(format!("{members}"), theme::text_faint())
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_agents_session(id, cx)))
        .into_any_element()
}

/// What the session is for, in one line: the title of the task being worked on in it.
///
/// Read off the work rather than carried on the session, because a session has no description on
/// the wire and inventing one would be a field nobody wrote. A session with no task in flight
/// draws no line at all.
fn note_row(work: &WorkProjection, session: &WorkSession) -> AnyElement {
    let Some(task) = work
        .tasks
        .iter()
        .find(|task| task.session == Some(session.id))
    else {
        return div().into_any_element();
    };

    div()
        .pl_5()
        .pr_3()
        .pb_1()
        .flex()
        .flex_none()
        .child(elided(
            eid("agents-session-note", session.id),
            task.title.clone(),
            theme::text_muted(),
            theme::font(theme::Family::Conversation, theme::Role::Label),
        ))
        .into_any_element()
}

/// One agent: what it is doing, whether it is on the bench, and — inside a mission (M14) — a small
/// chip naming it. The chip is the whole answer to "one conversation is never listed as two
/// different things": the agent stays right here, under its session, and the mission is a fact
/// about it rather than a second place it lives.
fn agent_row(
    app: &AppState,
    label: crate::state::work::AgentLabel,
    agent: &WorkAgent,
    benched: bool,
    mission: Option<(String, Rgba)>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = agent.id;
    // The one reading every other agent surface takes (the column's tab, the chat tab, the dock):
    // the live conversation where this window holds one, the host's record where it does not.
    let conversation = app.teams_conversation(id, cx);
    let status = crate::state::status::agent_status(agent, conversation);
    let colour = crate::ui::teams::status::card_colour(status);
    // Who the agent works for goes on a line under the row, because the row has no room for words.
    let marks = crate::ui::conversation::lineage::sidebar_marks(app, agent, cx);

    let row = div()
        .id(eid("agents-row", id))
        .h(px(26.))
        .pl_5()
        .pr_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(crate::ui::teams::status::status_mark(
            status,
            14.0,
            eid("agents-row-mark", id),
            cx,
        ))
        // The title, then the identity faint beside it — capped so a long one never squeezes the
        // title out — and the standard agent tooltip on both.
        .child(elided_with(
            eid("agents-row-name", id),
            label.title.clone(),
            label.tooltip.clone(),
            if benched {
                theme::text_muted()
            } else {
                theme::text()
            },
            theme::font(theme::Family::Conversation, theme::Role::Body),
        ))
        .children((!label.identity.is_empty()).then(|| {
            elided_with(
                eid("agents-row-identity", id),
                label.identity.clone(),
                label.tooltip.clone(),
                theme::text_faint(),
                theme::font(theme::Family::Conversation, theme::Role::Meta),
            )
            .flex_initial()
            .max_w(relative(0.45))
        }))
        .children(mission.map(|(label, colour)| badge(&label, colour).into_any_element()))
        .child(
            mono(status.chip().to_lowercase(), colour)
                .text_size(theme::font(theme::Family::Conversation, theme::Role::Meta)),
        )
        // The same three-dots menu the agents column and the chat panel draw, so the verbs and
        // their enablement are `lifecycle_menu_rows`'s. A record with no live conversation behind
        // it has nothing to act on and draws none. The wrapper keeps a click on the menu from
        // also revealing the agent.
        .children(conversation.map(|conversation| {
            div()
                .id(eid("agents-row-menu", id))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(crate::ui::conversation::lifecycle_menu(
                    app,
                    conversation,
                    &ConversationView {
                        id: gpui::SharedString::from(format!("agents-row-{id}")),
                        slot: 0,
                        footer: false,
                        composer: false,
                        header: false,
                    },
                    cx,
                ))
        }))
        .on_click(cx.listener(move |this, _, _, cx| this.pick_listed_agent(id, cx)));
    match marks {
        None => row.into_any_element(),
        Some(marks) => div()
            .flex()
            .flex_none()
            .flex_col()
            .child(row)
            .child(marks)
            .into_any_element(),
    }
}

/// The worst thing happening in a group: an error over a wait over movement over nothing. A folded
/// session is read at a glance, so its edge says what the user would want to be told first — the
/// same rule `WorkProjection::pulse` follows for a task's card, which is why a failing agent stays
/// visible with its group shut.
fn worst_of(members: &[&WorkAgent]) -> gpui::Rgba {
    crate::ui::work::bucket_colour(crate::ui::work::worst_bucket(
        members.iter().map(|agent| agent.activity.bucket()),
    ))
}
