//! The plan analyzer tab (`PanelKind::DbPlan`): one PostgreSQL plan, read by
//! `kubiq_db::pg::plan`.
//!
//! Top to bottom: the toolbar (Graph, Table, Stats, Raw; Re-explain; the Analyze and Buffers
//! toggles; Ask agent; the totals at the right), the analyze confirm when one waits, the view beside
//! the node detail, and the findings list. The graph is the Teams graph's drawing: node cards on
//! `kit::blocks`, curves from `kit::canvas::links`, on the dotted ground. A card's left edge is the
//! colour of its worst finding, from the status tokens (`info`, `warning`, `danger`). Arrow keys
//! walk the nodes, Enter opens or closes the detail, cmd/ctrl-Enter re-explains: the key context is
//! [`PLAN_CONTEXT`]. The state is `state/db/analyzer.rs`, the handlers `app/db/analyzer.rs`.
//!
//! A plan an agent is bound to (§12) is marked agent-controlled: a left edge in
//! `agent_controlled`, a ◆ on the tab label and an "Agent · <title>" chip. A card counts the
//! agents' notes on its node (`✎ n`), and the detail pane shows those notes and the open
//! proposals, each with Apply and Dismiss.
//!
//! A plan without a connection (pasted, or a `*.pgplan.md` document's) has no Re-explain and no
//! toggles. A text with several plans shows one pill for each. [`body`] draws any plan tab, so the
//! document viewer (`ui::db::plan_doc`) draws its own with it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, ExternalPaths, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, MouseDownEvent, ParentElement as _, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, point, px,
};
use gpui_component::IconName;
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::text::TextView;
use kubiq_db::pg::plan::compare::change;
use kubiq_db::pg::plan::findings::{blocks, count, ms};
use kubiq_db::pg::plan::{Analysis, Direction, Finding, Format, Group, PgNode, Severity};

use crate::app::AppState;
use crate::state::db::analyzer::{
    self as plan, CARD, DbPlanTab, NodeMarks, PlanView, StatRow, Step,
};
use crate::state::overlay::Layer;
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::blocks::{self, Board, Look};
use crate::ui::kit::canvas::Link;
use crate::ui::kit::{
    choice_group, choice_pill, elided, field, ghost_button, loading, meter, modal_note,
    modal_sized, mono, primary_button, primary_button_if, setting_row, state_chip, toggle_pill,
    toggle_pill_if,
};
use crate::ui::viewer::note;

use super::keys::{
    DbPlanDetail, DbPlanDown, DbPlanLeft, DbPlanReexplain, DbPlanRight, DbPlanUp, PLAN_CONTEXT,
};
use super::table::{bar, click, strip};

/// The width of the node detail pane.
const DETAIL_WIDTH: f32 = 320.0;
/// The height of the findings list.
const FINDINGS_HEIGHT: f32 = 170.0;
/// Room past the outermost card.
const MARGIN: f32 = 24.0;

/// A severity's colour, from the status tokens.
pub fn severity_colour(s: Severity) -> Rgba {
    match s {
        Severity::High => theme::danger(),
        Severity::Medium => theme::warning(),
        Severity::Low => theme::info(),
        Severity::Info => theme::text_muted(),
    }
}

fn severity_mark(s: Severity) -> &'static str {
    match s {
        Severity::Info => "●",
        _ => "▲",
    }
}

fn meta() -> gpui::Pixels {
    theme::font(Family::Chrome, Role::Meta)
}

pub fn tab(app: &AppState, key: &str) -> TabInfo {
    let tab = app.db_plan_lookup(key);
    let agent = tab.filter(|t| controlled(t));
    TabInfo {
        label: match (tab, agent) {
            (Some(t), Some(_)) => format!("◆ {}", t.title),
            (Some(t), None) => t.title.clone(),
            (None, _) => "Plan".to_string(),
        }
        .into(),
        title_colour: agent.map_or_else(theme::text, |_| theme::agent_controlled()),
        dot_colour: tab.filter(|t| t.is_running()).map(|_| theme::info()),
        dot_pulse: tab.is_some_and(DbPlanTab::is_running),
        tooltip: tab.map(|t| match agent {
            Some(_) => SharedString::from(format!("Controlled by {}\n{}", t.agent_title, t.sql)),
            None => SharedString::from(t.sql.clone()),
        }),
        ..TabInfo::default()
    }
}

/// An agent is bound to the plan: the tab is marked agent-controlled (§13.3).
fn controlled(tab: &DbPlanTab) -> bool {
    !tab.agent_title.is_empty()
}

pub fn render(
    app: &AppState,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(tab) = app.db_plan_lookup(key) else {
        return note("This plan is closed.", theme::text_faint());
    };
    body(tab, key, window, cx)
}

/// One plan tab's whole body: the toolbar, the confirm, the view and its detail, the findings.
pub fn body(
    tab: &DbPlanTab,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let k = key.to_string();
    let on = |f: fn(&mut AppState, &str, &mut Context<AppState>)| {
        let k = k.clone();
        move |this: &mut AppState, cx: &mut Context<AppState>| f(this, &k, cx)
    };
    let (up, down, left, right, enter, again) = (
        on(|t, k, cx| t.db_plan_step(k, Step::Up, cx)),
        on(|t, k, cx| t.db_plan_step(k, Step::Down, cx)),
        on(|t, k, cx| t.db_plan_step(k, Step::Left, cx)),
        on(|t, k, cx| t.db_plan_step(k, Step::Right, cx)),
        on(|t, k, cx| t.db_plan_toggle_detail(k, cx)),
        on(|t, k, cx| t.db_plan_reexplain(k, cx)),
    );
    let main = match &tab.analysis {
        None if tab.reading.is_some() => note("Reading the plan…", theme::text_faint()),
        None => note(
            tab.error.as_deref().unwrap_or("No plan."),
            theme::text_faint(),
        ),
        Some(a) => match tab.view {
            PlanView::Graph => graph(tab, a, key, window, cx),
            PlanView::Table => table(tab, a, key, cx),
            PlanView::Stats => stats(tab, a),
            PlanView::Raw => raw(tab),
            PlanView::Compare => compare_view(tab),
        },
    };
    let side = tab
        .analysis
        .as_ref()
        .filter(|_| tab.detail && !matches!(tab.view, PlanView::Raw | PlanView::Compare))
        .map(|a| detail(tab, a, key, cx));
    div()
        .id(crate::ui::eid("db-plan-body", tab.session))
        // A file dropped here is read and analyzed in a new plan tab (§11.6).
        .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
            this.db_plan_drop(paths.paths(), cx);
            cx.stop_propagation();
        }))
        .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::accent_soft()))
        .key_context(PLAN_CONTEXT)
        .on_action(cx.listener(move |this, _: &DbPlanUp, _, cx| up(this, cx)))
        .on_action(cx.listener(move |this, _: &DbPlanDown, _, cx| down(this, cx)))
        .on_action(cx.listener(move |this, _: &DbPlanLeft, _, cx| left(this, cx)))
        .on_action(cx.listener(move |this, _: &DbPlanRight, _, cx| right(this, cx)))
        .on_action(cx.listener(move |this, _: &DbPlanDetail, _, cx| enter(this, cx)))
        .on_action(cx.listener(move |this, _: &DbPlanReexplain, _, cx| again(this, cx)))
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .when(controlled(tab), |this| {
            this.border_l(px(theme::accent_edge()))
                .border_color(theme::agent_controlled())
        })
        .child(toolbar(tab, key, cx))
        .when_some(tab.confirm.as_ref(), |this, check| {
            this.child(confirm_bar(key, &check.question(), cx))
        })
        .when_some(tab.ask.as_ref(), |this, ask| {
            this.child(ask_panel(tab, ask, key, cx))
        })
        .when_some(tab.menu, |this, (node, at)| {
            this.child(node_menu(tab, node, at, key, cx))
        })
        .when(tab.analysis.is_some(), |this| {
            this.when_some(tab.error.as_ref(), |this, e| {
                this.child(strip("db-plan-error", theme::danger(), e.clone()))
            })
        })
        .child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.))
                .child(div().flex().flex_col().flex_1().min_w(px(0.)).child(main))
                .children(side),
        )
        .when_some(tab.analysis.as_ref(), |this, a| {
            this.child(findings_list(tab, a, key, cx))
        })
        .into_any_element()
}

fn toolbar(tab: &DbPlanTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let mut row = bar();
    for view in PlanView::ALL {
        if view == PlanView::Compare && tab.compare.is_none() {
            continue;
        }
        row = row.child(choice_pill(
            crate::ui::eid2("db-plan-view", tab.session, view.label()),
            view.label(),
            tab.view == view,
            click(cx, key, move |this, k, _, cx| {
                this.db_plan_set_view(k, view, cx)
            }),
        ));
    }
    if tab.count > 1 {
        row = row.child(div().w(px(theme::hairline())).h_full().bg(theme::border()));
        for i in 0..tab.count {
            let label = format!("Plan {}", i + 1);
            row = row.child(choice_pill(
                crate::ui::eid2("db-plan-pick", tab.session, label.clone()),
                label,
                tab.index == i,
                click(cx, key, move |this, k, _, cx| this.db_plan_pick(k, i, cx)),
            ));
        }
    }
    let live = tab.conn.is_some();
    let totals = tab.analysis.as_ref().map(|a| {
        let p = &a.plan;
        match (p.execution_ms, p.planning_ms) {
            (Some(e), Some(pl)) => format!("{} · planning {}", ms(e), ms(pl)),
            (Some(e), None) => ms(e),
            _ => format!(
                "estimated · cost {}",
                kubiq_db::pg::plan::model::number(p.root.total_cost.unwrap_or(0.0))
            ),
        }
    });
    row.child(div().w(px(theme::hairline())).h_full().bg(theme::border()))
        .when(live, |row| {
            row.child(ghost_button(
                crate::ui::eid("db-plan-reexplain", tab.session),
                Some(IconName::Redo),
                "Re-explain",
                click(cx, key, |this, k, _, cx| this.db_plan_reexplain(k, cx)),
            ))
            .child(toggle_pill(
                crate::ui::eid("db-plan-analyze", tab.session),
                "Analyze",
                theme::accent(),
                tab.analyze,
                click(cx, key, |this, k, _, cx| this.db_plan_toggle_analyze(k, cx)),
            ))
            .child(toggle_pill(
                crate::ui::eid("db-plan-buffers", tab.session),
                "Buffers",
                theme::accent(),
                tab.buffers,
                click(cx, key, |this, k, _, cx| this.db_plan_toggle_buffers(k, cx)),
            ))
            .children(gated_toggles(tab, key, cx))
        })
        .when(tab.analysis.is_some(), |this| {
            this.child(ghost_button(
                crate::ui::eid("db-plan-ask", tab.session),
                Some(IconName::Bot),
                "Ask agent",
                click(cx, key, |this, k, window, cx| {
                    this.db_plan_ask(k, plan::AskAbout::Plan, window, cx)
                }),
            ))
        })
        .when(tab.file.is_none() && !tab.raw.trim().is_empty(), |this| {
            this.child(ghost_button(
                crate::ui::eid("db-plan-save", tab.session),
                Some(IconName::FileText),
                "Save plan…",
                click(cx, key, |this, k, window, cx| {
                    this.db_plan_save(k, window, cx)
                }),
            ))
            .child(toggle_pill(
                crate::ui::eid("db-plan-redact", tab.session),
                "Redact literals",
                theme::accent(),
                tab.redact,
                click(cx, key, |this, k, _, cx| {
                    this.db_plan_toggle(k, |t| t.redact = !t.redact, cx)
                }),
            ))
        })
        .when(!tab.raw.trim().is_empty(), |this| {
            this.child(ghost_button(
                crate::ui::eid("db-plan-export", tab.session),
                Some(IconName::ArrowUp),
                "Export…",
                click(cx, key, |this, k, window, cx| {
                    this.db_plan_export(k, window, cx)
                }),
            ))
        })
        .child(ghost_button(
            crate::ui::eid("db-plan-analyze-dialog", tab.session),
            Some(IconName::Copy),
            "Analyze a plan…",
            click(cx, key, |this, _, window, cx| {
                this.open_db_plan_dialog(window, cx)
            }),
        ))
        .when(tab.is_running(), |this| {
            let word = if tab.query.is_some() {
                "Explaining…"
            } else {
                "Trying…"
            };
            this.child(loading(
                crate::ui::eid("db-plan-loading", tab.session),
                Some(word),
            ))
            .child(
                ghost_button(
                    crate::ui::eid("db-plan-stop", tab.session),
                    Some(IconName::CircleX),
                    "Stop",
                    click(cx, key, |this, k, _, cx| this.db_plan_stop(k, cx)),
                )
                .text_color(theme::danger()),
            )
        })
        .when(tab.reading.is_some(), |this| {
            this.child(loading(
                crate::ui::eid("db-plan-reading", tab.session),
                Some("Reading…"),
            ))
        })
        .child(div().flex_1())
        .when(controlled(tab), |this| {
            this.child(
                div()
                    .flex_none()
                    .max_w(px(theme::scaled(220.0)))
                    .truncate()
                    .px_2()
                    .h_full()
                    .flex()
                    .items_center()
                    .text_color(theme::agent_controlled())
                    .bg(theme::agent_controlled_soft())
                    .child(format!("Agent · {}", tab.agent_title)),
            )
        })
        .when_some(tab.format, |this, f| {
            this.child(
                div()
                    .px_1()
                    .text_color(theme::text_faint())
                    .child(f.name().to_uppercase()),
            )
        })
        .when_some(totals, |this, t| {
            this.child(
                div()
                    .px_2()
                    .font_family(theme::MONO_FONT)
                    .text_color(theme::text_muted())
                    .child(t),
            )
        })
        .into_any_element()
}

/// The toggles the connection's server takes with Analyze as it is (`ExplainGates`):
/// `Generic plan` (16+, without Analyze), `Memory` (17+), `Serialize` (17+, with Analyze) and
/// `Timing` (with Analyze). An option the server does not take is not drawn. `Generic plan` on a
/// server that takes it is drawn off with Analyze, and its tooltip says why.
fn gated_toggles(tab: &DbPlanTab, key: &str, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let gates = tab.gates();
    let generic_offered =
        kubiq_db::pg::plan::capture::ExplainGates::of(tab.version, false).generic_plan;
    let mut out = Vec::new();
    if generic_offered {
        out.push(
            toggle_pill_if(
                crate::ui::eid("db-plan-generic", tab.session),
                "Generic plan",
                theme::accent(),
                tab.generic_plan && gates.generic_plan,
                gates.generic_plan,
                "Off with Analyze: a generic plan has no parameter values, so it cannot run. \
                 Turn Analyze off to use it.",
                click(cx, key, move |this, k, _, cx| {
                    this.db_plan_toggle(k, |t| t.generic_plan = !t.generic_plan, cx)
                }),
            )
            .into_any_element(),
        );
    }
    let rows: [(bool, &str, &str, bool, fn(&mut DbPlanTab)); 3] = [
        (gates.memory, "db-plan-memory", "Memory", tab.memory, |t| {
            t.memory = !t.memory
        }),
        (
            gates.serialize,
            "db-plan-serialize",
            "Serialize",
            tab.serialize,
            |t| t.serialize = !t.serialize,
        ),
        (gates.timing, "db-plan-timing", "Timing", tab.timing, |t| {
            t.timing = !t.timing
        }),
    ];
    out.extend(rows.into_iter().filter(|(offered, ..)| *offered).map(
        |(_, id, label, on, flip)| {
            toggle_pill(
                crate::ui::eid(id, tab.session),
                label,
                theme::accent(),
                on,
                click(cx, key, move |this, k, _, cx| {
                    this.db_plan_toggle(k, flip, cx)
                }),
            )
            .into_any_element()
        },
    ));
    out
}

/// The "Analyze a plan" dialog (§11.6): the plan, its format, the statement and the connection
/// a Re-explain runs on. Analyze opens a plan tab. Nothing runs on the server.
pub fn dialog(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    let Some(d) = db.plan_dialog.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let text = d.plan.read(cx).value().to_string();
    let line = d.line(&text);

    let mut formats: Vec<(&str, Option<&str>)> = vec![("Detect", None)];
    formats.extend(Format::ALL.iter().map(|f| (f.name(), None)));
    let format_at = d
        .format
        .and_then(|f| Format::ALL.iter().position(|x| *x == f))
        .map_or(0, |i| i + 1);
    let pick_format = {
        let view = view.clone();
        move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
            let format = ix.checked_sub(1).and_then(|i| Format::ALL.get(i).copied());
            view.update(cx, |this, cx| {
                this.edit_db_plan_dialog(cx, |d| d.format = format)
            });
        }
    };

    let conns: Vec<(kubiq_proto::ids::DbConnId, String)> = db
        .connections
        .iter()
        .filter(|c| c.config.kind == kubiq_db::conn::DbKind::Postgres)
        .map(|c| (c.id, c.config.name.clone()))
        .collect();
    let mut conn_labels: Vec<(&str, Option<&str>)> = vec![("None", None)];
    conn_labels.extend(conns.iter().map(|(_, n)| (n.as_str(), None)));
    let conn_at = d
        .conn
        .and_then(|c| conns.iter().position(|(id, _)| *id == c))
        .map_or(0, |i| i + 1);
    let ids: Vec<_> = conns.iter().map(|(id, _)| *id).collect();
    let pick_conn = {
        let view = view.clone();
        move |ix: usize, _: &mut Window, cx: &mut gpui::App| {
            let conn = ix.checked_sub(1).and_then(|i| ids.get(i).copied());
            view.update(cx, |this, cx| {
                this.edit_db_plan_dialog(cx, |d| d.conn = conn)
            });
        }
    };

    let area =
        |input: &gpui::Entity<TextareaState>, window: &mut Window, cx: &mut Context<AppState>| {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            field(theme::border(), focused)
                .w_full()
                .px_2()
                .py_1()
                .font_family(theme::MONO_FONT)
                .child(
                    Textarea::new(input)
                        .appearance(false)
                        .bordered(false)
                        .w_full(),
                )
                .into_any_element()
        };
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(setting_row("Plan", "", area(&d.plan, window, cx)))
        .child(modal_note(&line))
        .child(setting_row(
            "Format",
            "",
            choice_group("db-plan-format", &formats, format_at, true, pick_format)
                .into_any_element(),
        ))
        .child(setting_row(
            "Query",
            "Optional. The SQL pane, and the statement a Re-explain runs.",
            area(&d.query, window, cx),
        ))
        .child(setting_row(
            "Connect",
            "Optional. Re-explain runs on it, and asks before an analyze.",
            choice_group("db-plan-conn", &conn_labels, conn_at, true, pick_conn).into_any_element(),
        ))
        .into_any_element();
    // A query and a connection without a plan: Analyze explains the query.
    let ready = !text.trim().is_empty()
        || (d.conn.is_some() && !d.query.read(cx).value().trim().is_empty());
    let footer = div()
        .flex()
        .flex_1()
        .justify_end()
        .gap_2()
        .child(ghost_button(
            "db-plan-dialog-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_db_plan_dialog(cx)),
        ))
        .child(primary_button_if(
            "db-plan-dialog-analyze",
            None,
            "Analyze",
            ready,
            "Paste a plan, or give a query and a connection.",
            cx.listener(|this, _, _, cx| this.submit_db_plan_dialog(cx)),
        ))
        .into_any_element();
    modal_sized(
        "db-plan-dialog",
        theme::accent(),
        640.0,
        None,
        "Analyze a plan",
        None,
        body,
        footer,
        crate::ui::dismiss(&view, Layer::DbPlanDialog, |this, _, cx| {
            this.close_db_plan_dialog(cx)
        }),
        window,
    )
}

/// The "Ask agent" send panel (§12.2): what goes where, the agent picked among the running ones
/// or a new one, and Send. A connection closed to agents sends nothing: the panel says so and
/// opens the connection's settings, whose Agents section gives access.
fn ask_panel(
    tab: &DbPlanTab,
    ask: &plan::AskDialog,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let what = match ask.about {
        plan::AskAbout::Plan => "the plan".to_string(),
        plan::AskAbout::Node(n) => format!("node {n}"),
        plan::AskAbout::Finding(i) => format!("finding {i}"),
    };
    let head = div()
        .text_color(theme::text())
        .child(format!("Ask an agent about {what}."));
    let mut body = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .px_2()
        .py_1()
        .bg(theme::surface_raised())
        .border_b(px(theme::hairline()))
        .border_color(theme::agent_controlled())
        .text_size(theme::font(Family::Chrome, Role::Body))
        .child(head);
    if ask.no_access() {
        let name = ask.conn.as_ref().map_or("", |(_, n, _)| n.as_str());
        return body
            .child(div().text_color(theme::warning()).child(format!(
                "Agents cannot see the connection \"{name}\", so an agent cannot read this \
                 plan. Give agents access in the connection's Agents section."
            )))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .child(ghost_button(
                        crate::ui::eid("db-plan-ask-cancel", tab.session),
                        None,
                        "Cancel",
                        click(cx, key, |this, k, _, cx| this.db_plan_ask_cancel(k, cx)),
                    ))
                    .child(primary_button(
                        crate::ui::eid("db-plan-ask-access", tab.session),
                        None,
                        "Open connection settings",
                        click(cx, key, |this, k, window, cx| {
                            this.db_plan_ask_access(k, window, cx)
                        }),
                    )),
            )
            .into_any_element();
    }
    let redact = if tab.redact {
        "Its literals are replaced with $n placeholders (Redact literals is on)."
    } else {
        "A plan can hold literal values from filters. Turn on Redact literals to send $n \
         placeholders instead."
    };
    body = body.child(
        div()
            .text_size(meta())
            .text_color(theme::text_muted())
            .child(format!(
                "The plan goes to the agent's model provider. {redact}"
            )),
    );
    let mut picks = div().flex().flex_row().flex_wrap().gap_1();
    for (id, title) in &ask.targets {
        let id = *id;
        picks = picks.child(choice_pill(
            crate::ui::eid2("db-plan-ask-pick", tab.session, id.to_string()),
            title.clone(),
            ask.pick == Some(id),
            click(cx, key, move |this, k, _, cx| {
                this.db_plan_ask_pick(k, Some(id), cx)
            }),
        ));
    }
    picks = picks.child(choice_pill(
        crate::ui::eid("db-plan-ask-new", tab.session),
        "New agent…",
        ask.pick.is_none(),
        click(cx, key, |this, k, _, cx| this.db_plan_ask_pick(k, None, cx)),
    ));
    body.child(picks)
        .child(
            div()
                .flex()
                .flex_row()
                .gap_2()
                .child(ghost_button(
                    crate::ui::eid("db-plan-ask-cancel", tab.session),
                    None,
                    "Cancel",
                    click(cx, key, |this, k, _, cx| this.db_plan_ask_cancel(k, cx)),
                ))
                .child(primary_button(
                    crate::ui::eid("db-plan-ask-send", tab.session),
                    Some(IconName::Bot),
                    "Send",
                    click(cx, key, |this, k, window, cx| {
                        this.db_plan_ask_send(k, window, cx)
                    }),
                )),
        )
        .into_any_element()
}

/// A node's context menu: Ask agent about it, and Try its suggested index when HypoPG is there.
fn node_menu(
    tab: &DbPlanTab,
    node: usize,
    at: (f32, f32),
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let index = tab.analysis.as_ref().and_then(|a| {
        (0..a.findings.len())
            .find(|i| a.findings[*i].node == Some(node) && tab.finding_index(*i).is_some())
    });
    let mut items = vec![crate::ui::kit::ContextItem::new(
        "Ask agent about this node",
    )];
    let try_finding = index.filter(|_| tab.can_try());
    if try_finding.is_some() {
        items.push(crate::ui::kit::ContextItem::new("Try the suggested index"));
    }
    let entity = cx.entity();
    let (k1, k2) = (key.to_string(), key.to_string());
    crate::ui::kit::context_menu(
        crate::ui::eid("db-plan-menu", tab.session),
        point(px(at.0), px(at.1)),
        items,
        crate::ui::indexed(&entity, move |this, pick, window, cx| {
            this.db_plan_menu(&k1, None, cx);
            match pick {
                0 => this.db_plan_ask(&k1, plan::AskAbout::Node(node), window, cx),
                _ => {
                    let index = try_finding
                        .and_then(|i| this.db_plan_lookup(&k1).and_then(|t| t.finding_index(i)));
                    if let Some(index) = index {
                        this.db_plan_try(&k1, index, cx);
                    }
                }
            }
        }),
        crate::ui::handler(&entity, move |this, _, cx| this.db_plan_menu(&k2, None, cx)),
    )
    .into_any_element()
}

fn confirm_bar(key: &str, text: &str, cx: &mut Context<AppState>) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .bg(theme::surface_raised())
        .border_b(px(theme::hairline()))
        .border_color(theme::warning())
        .text_size(theme::font(Family::Chrome, Role::Body))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_color(theme::warning())
                .child(SharedString::from(format!("{text} Run?"))),
        )
        .child(ghost_button(
            "db-plan-confirm-cancel",
            None,
            "Cancel",
            click(cx, key, |this, k, _, cx| this.db_plan_confirm(k, false, cx)),
        ))
        .child(primary_button(
            "db-plan-confirm-run",
            None,
            "Run anyway",
            click(cx, key, |this, k, _, cx| this.db_plan_confirm(k, true, cx)),
        ))
        .into_any_element()
}

/// `774 ms · 95 %`, or the exclusive cost when nothing was measured.
fn time_text(n: &PgNode) -> String {
    match (n.calc.exclusive_ms, n.calc.exclusive_pct) {
        (Some(t), Some(p)) => format!("{} · {p:.0} %", ms(t)),
        (Some(t), None) => ms(t),
        _ => format!(
            "cost {}",
            kubiq_db::pg::plan::model::number(n.calc.exclusive_cost.unwrap_or(0.0).round())
        ),
    }
}

/// The share of the bar: of the execution time, else of the costliest node.
fn share(a: &Analysis, n: &PgNode) -> f32 {
    let s = &a.plan.summary;
    let v = match n.calc.exclusive_pct {
        Some(p) => p / 100.0,
        None if s.max_exclusive_cost > 0.0 => {
            n.calc.exclusive_cost.unwrap_or(0.0) / s.max_exclusive_cost
        }
        None => 0.0,
    };
    v as f32
}

fn graph(
    tab: &DbPlanTab,
    a: &Analysis,
    key: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let at = &tab.layout;
    let mut board = Board::new(1.0, MARGIN);
    let nodes = a.plan.nodes();
    if at.len() < nodes.len() || tab.marks.len() < nodes.len() {
        return div().into_any_element();
    }
    let shift = |p: (f32, f32)| (p.0 + MARGIN, p.1 + MARGIN);
    for n in &nodes {
        let Some(parent) = n.calc.parent else {
            continue;
        };
        let (from, to) = (shift(at[parent]), shift(at[n.calc.id]));
        board.link(Link {
            from: point(from.0 + CARD.0 / 2.0, from.1 + CARD.1),
            to: point(to.0 + CARD.0 / 2.0, to.1),
            colour: theme::fade(theme::text_faint(), 0.6),
        });
    }
    // Only the cards in sight are built. The window's size bounds the panel's, and the scroll
    // offset is negative.
    let view = window.viewport_size();
    let off = tab.scroll.offset();
    let (left, top) = (-f32::from(off.x), -f32::from(off.y));
    let (right, bottom) = (left + f32::from(view.width), top + f32::from(view.height));
    for n in &nodes {
        let id = n.calc.id;
        let (x, y) = shift(at[id]);
        if x + CARD.0 < left || x > right || y + CARD.1 < top || y > bottom {
            board.covers((x, y, CARD.0, CARD.1));
            continue;
        }
        let marks = &tab.marks[id];
        let worst = marks.worst;
        let edge = worst.map_or_else(theme::border, severity_colour);
        let card = blocks::block(
            crate::ui::eid2("db-plan-node", tab.session, id),
            (x, y, CARD.0, CARD.1),
            Look::new(edge).selected(tab.selected == id).opaque(true),
            1.0,
        )
        .cursor_pointer()
        .on_click(click(cx, key, move |this, k, _, cx| {
            this.db_plan_select(k, id, cx)
        }))
        .on_mouse_down(MouseButton::Right, {
            let k = key.to_string();
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let at = (f32::from(event.position.x), f32::from(event.position.y));
                this.db_plan_menu(&k, Some((id, at)), cx);
            })
        })
        .child(
            elided(
                crate::ui::eid2("db-plan-node-title", tab.session, id),
                n.label(),
                theme::text(),
                theme::font(Family::Chrome, Role::Body),
            )
            .font_weight(FontWeight::SEMIBOLD),
        )
        .child(elided(
            crate::ui::eid2("db-plan-node-detail", tab.session, id),
            n.detail().unwrap_or_default(),
            theme::text_muted(),
            meta(),
        ))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(mono(time_text(n), theme::text()).text_size(meta()))
                .child(div().flex_1().child(meter(
                    share(a, n),
                    worst.map_or_else(theme::accent, severity_colour),
                ))),
        )
        .child(badges(tab, id, marks));
        board.block((x, y, CARD.0, CARD.1), card);
    }
    blocks::scroller(crate::ui::eid("db-plan-graph", tab.session), &tab.scroll)
        .child(board.content(window.viewport_size()))
        .into_any_element()
}

/// `▲ High ▲ Medium ◆ 2`: one mark per severity above Info, then how many more, then the agents'
/// notes on the node in `agent_controlled` ink (`✎ 1`). The notes mark's tooltip holds every
/// note in full, with its agent's name.
fn badges(tab: &DbPlanTab, node: usize, marks: &NodeMarks) -> AnyElement {
    let sevs = &marks.severities;
    let total = marks.count;
    let texts: Vec<String> = tab
        .notes_on(node)
        .map(|n| format!("{}: {}", n.agent, n.text))
        .collect();
    let notes = texts.len();
    let full: SharedString = texts.join("\n\n").into();
    div()
        .flex()
        .flex_row()
        .gap_2()
        .children(
            sevs.iter()
                .filter(|s| **s != Severity::Info)
                .map(|s| mono(format!("▲ {}", s.label()), severity_colour(*s)).text_size(meta())),
        )
        .when(total > 0, |this| {
            this.child(mono(format!("◆ {total}"), theme::text_faint()).text_size(meta()))
        })
        .when(notes > 0, |this| {
            this.child(
                div()
                    .id(crate::ui::eid2("db-plan-notes", tab.session, node))
                    .child(mono(format!("✎ {notes}"), theme::agent_controlled()).text_size(meta()))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(full.clone()).build(window, cx)
                    }),
            )
        })
        .into_any_element()
}

/// The figures every node view shows: rows, the estimate and its factor.
fn estimate_text(n: &PgNode) -> String {
    match n.calc.estimate {
        Some(e) if e.factor >= 2.0 => format!(
            "×{:.0} {}",
            e.factor,
            if e.direction == Direction::Over {
                "over"
            } else {
                "under"
            }
        ),
        _ => "—".into(),
    }
}

fn buffers_text(n: &PgNode) -> String {
    let b = n.calc.buffers;
    let mut parts = Vec::new();
    if b.shared_hit > 0.0 {
        parts.push(format!("hit {}", blocks(b.shared_hit)));
    }
    if b.shared_read > 0.0 {
        parts.push(format!("read {}", blocks(b.shared_read)));
    }
    if b.temp() > 0.0 {
        parts.push(format!("temp {}", blocks(b.temp())));
    }
    if parts.is_empty() {
        "—".into()
    } else {
        parts.join(" · ")
    }
}

/// One cell of a table row, `w` wide, right-aligned when it is a number.
fn cell(text: impl Into<SharedString>, w: f32, number: bool, colour: Rgba) -> gpui::Div {
    div()
        .flex_none()
        .w(px(theme::scaled(w)))
        .px_1()
        .overflow_hidden()
        .whitespace_nowrap()
        .when(number, |d| {
            d.flex().justify_end().font_family(theme::MONO_FONT)
        })
        .text_color(colour)
        .child(text.into())
}

const TABLE_COLUMNS: [(&str, f32, bool); 8] = [
    ("#", 36.0, true),
    ("Exclusive", 92.0, true),
    ("%", 52.0, true),
    ("Rows", 84.0, true),
    ("Estimated", 84.0, true),
    ("Misestimate", 96.0, true),
    ("Loops", 64.0, true),
    ("Buffers", 200.0, false),
];

fn table(tab: &DbPlanTab, a: &Analysis, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let header = div()
        .flex()
        .flex_row()
        .flex_none()
        .py_1()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .text_size(meta())
        .text_color(theme::text_faint())
        .child(cell("Node", 320.0, false, theme::text_faint()))
        .children(
            TABLE_COLUMNS
                .iter()
                .map(|(h, w, n)| cell(*h, *w, *n, theme::text_faint())),
        );
    let rows = a.plan.nodes().into_iter().map(|n| {
        let id = n.calc.id;
        let selected = tab.selected == id;
        let tint = tab.marks.get(id).and_then(|m| m.worst).map(severity_colour);
        let pct = n
            .calc
            .exclusive_pct
            .map_or_else(|| "—".to_string(), |p| format!("{p:.0}"));
        let opt = |v: Option<f64>| v.map_or_else(|| "—".to_string(), count);
        div()
            .id(crate::ui::eid2("db-plan-row", tab.session, id))
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .py_0p5()
            .text_size(theme::font(Family::Content, Role::Dense))
            .cursor_pointer()
            .when(selected, |d| d.bg(theme::accent_soft()))
            .when(!selected, |d| d.hover(|s| s.bg(theme::hover())))
            .on_click(click(cx, key, move |this, k, _, cx| {
                this.db_plan_select(k, id, cx)
            }))
            .child(
                div()
                    .flex_none()
                    .w(px(theme::scaled(320.0)))
                    .pl(px(theme::scaled(6.0 + 14.0 * n.calc.depth as f32)))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(theme::text())
                    .child(n.label()),
            )
            .child(cell(id.to_string(), 36.0, true, theme::text_faint()))
            .child(cell(
                n.calc.exclusive_ms.map_or_else(|| "—".to_string(), ms),
                92.0,
                true,
                tint.unwrap_or_else(theme::text),
            ))
            .child(cell(pct, 52.0, true, theme::text_muted()))
            .child(cell(opt(n.calc.rows), 84.0, true, theme::text()))
            .child(cell(opt(n.calc.plan_rows), 84.0, true, theme::text_muted()))
            .child(cell(estimate_text(n), 96.0, true, theme::text_muted()))
            .child(cell(
                n.actual_loops.map_or_else(|| "—".to_string(), count),
                64.0,
                true,
                theme::text_muted(),
            ))
            .child(cell(buffers_text(n), 200.0, false, theme::text_muted()))
    });
    div()
        .id(crate::ui::eid("db-plan-table", tab.session))
        .flex_1()
        .min_h(px(0.))
        .overflow_scroll()
        .child(header)
        .children(rows)
        .into_any_element()
}

fn tile(value: String, caption: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w(px(theme::scaled(110.0)))
        .px_3()
        .py_2()
        .border_l(px(theme::accent_edge()))
        .border_color(theme::border())
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Body))
                .text_color(theme::text())
                .child(value),
        )
        .child(
            div()
                .text_size(meta())
                .text_color(theme::text_faint())
                .child(caption.to_string()),
        )
        .into_any_element()
}

fn stat_table(title: &str, rows: Vec<StatRow>, a: &Analysis) -> AnyElement {
    let total = a.plan.summary.execution_ms;
    let analyzed = a.plan.summary.analyzed;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .pt_3()
        .child(
            div()
                .flex()
                .flex_row()
                .py_1()
                .border_b(px(theme::hairline()))
                .border_color(theme::border())
                .text_size(meta())
                .child(cell(title, 240.0, false, theme::text_faint()))
                .child(cell("Nodes", 64.0, true, theme::text_faint()))
                .child(cell(
                    if analyzed { "Exclusive" } else { "Cost" },
                    100.0,
                    true,
                    theme::text_faint(),
                ))
                .child(cell("%", 52.0, true, theme::text_faint()))
                .child(cell("Shared read", 110.0, true, theme::text_faint())),
        )
        .children(rows.into_iter().map(|r| {
            let pct = match total {
                Some(t) if analyzed => format!("{:.0}", r.exclusive_ms / t * 100.0),
                _ => "—".into(),
            };
            div()
                .flex()
                .flex_row()
                .py_0p5()
                .text_size(theme::font(Family::Content, Role::Dense))
                .child(cell(r.name, 240.0, false, theme::text()))
                .child(cell(r.count.to_string(), 64.0, true, theme::text_muted()))
                .child(cell(
                    if analyzed {
                        ms(r.exclusive_ms)
                    } else {
                        kubiq_db::pg::plan::model::number(r.exclusive_cost.round())
                    },
                    100.0,
                    true,
                    theme::text(),
                ))
                .child(cell(pct, 52.0, true, theme::text_muted()))
                .child(cell(blocks(r.read), 110.0, true, theme::text_muted()))
        }))
        .into_any_element()
}

fn stats(tab: &DbPlanTab, a: &Analysis) -> AnyElement {
    let p = &a.plan;
    let s = &p.summary;
    let opt_ms = |v: Option<f64>| v.map_or_else(|| "—".to_string(), ms);
    let workers: (f64, f64) = p.nodes().iter().fold((0.0, 0.0), |acc, n| {
        (
            acc.0 + n.workers_launched.unwrap_or(0.0),
            acc.1 + n.workers_planned.unwrap_or(0.0),
        )
    });
    let mut tiles = vec![
        tile(opt_ms(p.execution_ms), "Execution"),
        tile(opt_ms(p.planning_ms), "Planning"),
        tile(blocks(s.buffers.shared_read), "Shared read"),
        tile(blocks(s.buffers.shared_hit), "Shared hit"),
        tile(blocks(s.buffers.temp()), "Temp"),
        tile(opt_ms(p.jit_ms()), "JIT"),
    ];
    if workers.1 > 0.0 {
        tiles.push(tile(
            format!("{} of {}", count(workers.0), count(workers.1)),
            "Workers launched",
        ));
    }
    div()
        .id(crate::ui::eid("db-plan-stats", tab.session))
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_2()
        .child(div().flex().flex_row().flex_wrap().gap_2().children(tiles))
        .child(stat_table("Node type", plan::by_type(a), a))
        .child(stat_table("Relation", plan::by_relation(a), a))
        .into_any_element()
}

/// The largest Raw text drawn as selectable text. A larger plan is drawn line by line, with Copy.
const SELECTABLE_RAW: usize = 1024 * 1024;

/// A fence the text itself does not close.
fn fenced(text: &str, lang: &str) -> String {
    let mut fence = "```".to_string();
    while text.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}{lang}\n{text}\n{fence}")
}

/// The plan as captured (JSON pretty-printed, any other format as it came), selectable, with a
/// Copy. The text is made with the plan (`DbPlanTab::raw_text`), not on each frame.
fn raw(tab: &DbPlanTab) -> AnyElement {
    let pretty = tab.raw_text.clone();
    let copy = pretty.clone();
    let lang = match tab.format {
        Some(Format::Json) => "json",
        Some(Format::Xml) => "xml",
        Some(Format::Yaml) => "yaml",
        _ => "text",
    };
    let body = if pretty.len() <= SELECTABLE_RAW {
        div()
            .id(crate::ui::eid("db-plan-raw", tab.session))
            .flex_1()
            .min_h(px(0.))
            .overflow_scroll()
            .p_2()
            .cursor_text()
            .child(
                TextView::markdown(
                    crate::ui::eid("db-plan-raw-text", tab.session),
                    fenced(&pretty, lang),
                )
                .selectable(true)
                .text_size(theme::font(Family::Content, Role::Dense)),
            )
    } else {
        div()
            .id(crate::ui::eid("db-plan-raw", tab.session))
            .flex_1()
            .min_h(px(0.))
            .overflow_scroll()
            .p_2()
            .children(pretty.lines().map(|line| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Content, Role::Dense))
                    .text_color(theme::text())
                    .child(SharedString::from(line.to_string()))
            }))
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_none()
                .px_2()
                .py_1()
                .child(ghost_button(
                    crate::ui::eid("db-plan-copy", tab.session),
                    Some(IconName::Copy),
                    "Copy",
                    move |_: &ClickEvent, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.to_string()))
                    },
                )),
        )
        .child(body)
        .into_any_element()
}

/// A figure of the Compare view, or a dash.
fn figure(v: Option<f64>) -> String {
    v.map_or_else(
        || "—".to_string(),
        |v| kubiq_db::pg::plan::model::number(round2(v)),
    )
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// `-75 %`, coloured: less is better, so a drop is `success` and a rise is `danger`.
fn change_cell(before: Option<f64>, after: Option<f64>, w: f32) -> gpui::Div {
    match change(before, after) {
        Some(p) if p.abs() >= 0.5 => cell(
            format!("{p:+.0} %"),
            w,
            true,
            if p < 0.0 {
                theme::success()
            } else {
                theme::danger()
            },
        ),
        _ => cell("—", w, true, theme::text_faint()),
    }
}

/// Compare: two plans of one statement, as totals, a node-by-node table (paired by their place
/// in the tree, a pair of two node types marked) and the findings each side has alone.
fn compare_view(tab: &DbPlanTab) -> AnyElement {
    let Some((c, labels)) = &tab.compare else {
        return note("Nothing to compare.", theme::text_faint());
    };
    let head = |cells: Vec<gpui::Div>| {
        div()
            .flex()
            .flex_row()
            .flex_none()
            .py_1()
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
            .text_size(meta())
            .children(cells)
    };
    let faint = theme::text_faint;
    let totals = c.totals.iter().map(|t| {
        div()
            .flex()
            .flex_row()
            .py_0p5()
            .text_size(theme::font(Family::Content, Role::Dense))
            .child(cell(t.label, 180.0, false, theme::text()))
            .child(cell(figure(t.before), 120.0, true, theme::text_muted()))
            .child(cell(figure(t.after), 120.0, true, theme::text()))
            .child(change_cell(t.before, t.after, 80.0))
    });
    let side = |s: &Option<kubiq_db::pg::plan::compare::Side>| match s {
        Some(s) => (
            s.label.clone(),
            s.exclusive_ms
                .map_or_else(|| format!("cost {}", figure(s.exclusive_cost)), ms),
            figure(s.rows),
            s.depth,
        ),
        None => ("—".to_string(), "—".to_string(), "—".to_string(), 0),
    };
    let nodes = c.nodes.iter().map(|pair| {
        let (bl, bt, br, depth) = side(&pair.before);
        let (al, at, ar, _) = side(&pair.after);
        let colour = if pair.same() {
            theme::text()
        } else {
            theme::warning()
        };
        let ms_of = |s: &Option<kubiq_db::pg::plan::compare::Side>| {
            s.as_ref().and_then(|s| s.exclusive_ms.or(s.exclusive_cost))
        };
        div()
            .flex()
            .flex_row()
            .py_0p5()
            .text_size(theme::font(Family::Content, Role::Dense))
            .child(cell(pair.id.to_string(), 36.0, true, theme::text_faint()))
            .child(
                div()
                    .flex_none()
                    .w(px(theme::scaled(260.0)))
                    .pl(px(theme::scaled(6.0 + 14.0 * depth as f32)))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(colour)
                    .child(bl),
            )
            .child(cell(bt, 100.0, true, theme::text_muted()))
            .child(cell(br, 80.0, true, theme::text_muted()))
            .child(cell(al, 260.0, false, colour))
            .child(cell(at, 100.0, true, theme::text()))
            .child(cell(ar, 80.0, true, theme::text()))
            .child(change_cell(ms_of(&pair.before), ms_of(&pair.after), 80.0))
    });
    let list = |title: &str, items: &[String], colour: Rgba| {
        div()
            .flex()
            .flex_col()
            .pt_3()
            .child(
                div()
                    .text_size(meta())
                    .text_color(theme::text_faint())
                    .child(format!("{title} ({})", items.len())),
            )
            .children(items.iter().map(move |f| {
                div()
                    .text_size(theme::font(Family::Content, Role::Dense))
                    .text_color(colour)
                    .child(f.clone())
            }))
    };
    div()
        .id(crate::ui::eid("db-plan-compare", tab.session))
        .flex_1()
        .min_h(px(0.))
        .overflow_scroll()
        .p_2()
        .when_some(tab.what_if.as_ref(), |d, index| {
            d.child(
                div()
                    .pb_2()
                    .text_size(meta())
                    .text_color(theme::agent_controlled())
                    .child(format!(
                        "What-if with a hypothetical index (HypoPG). Estimates only: nothing \
                         was built. {index}"
                    )),
            )
        })
        .child(head(vec![
            cell("Total", 180.0, false, faint()),
            cell(labels[0].clone(), 120.0, true, faint()),
            cell(labels[1].clone(), 120.0, true, faint()),
            cell("Change", 80.0, true, faint()),
        ]))
        .children(totals)
        .child(div().pt_3().child(head(vec![
            cell("#", 36.0, true, faint()),
            cell(labels[0].clone(), 260.0, false, faint()),
            cell("Time", 100.0, true, faint()),
            cell("Rows", 80.0, true, faint()),
            cell(labels[1].clone(), 260.0, false, faint()),
            cell("Time", 100.0, true, faint()),
            cell("Rows", 80.0, true, faint()),
            cell("Change", 80.0, true, faint()),
        ])))
        .children(nodes)
        .child(list("Findings gone", &c.gone, theme::success()))
        .child(list("Findings new", &c.new, theme::warning()))
        .into_any_element()
}

fn kv(label: &str, value: String, colour: Rgba) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .gap_2()
        .py_0p5()
        .text_size(meta())
        .child(
            div()
                .flex_none()
                .w(px(theme::scaled(120.0)))
                .text_color(theme::text_faint())
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .font_family(theme::MONO_FONT)
                .text_color(colour)
                .child(value),
        )
        .into_any_element()
}

fn heading(text: &str) -> AnyElement {
    div()
        .pt_3()
        .pb_1()
        .text_size(theme::font(Family::Chrome, Role::Micro))
        .text_color(theme::text_faint())
        .child(text.to_uppercase())
        .into_any_element()
}

/// The agents' open proposals (§13.3): the kind, the SQL, the reason and the findings it answers,
/// with Apply (only on a plan with a connection) and ✕.
fn proposals(tab: &DbPlanTab, key: &str, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let mut out = Vec::new();
    if tab.proposals.is_empty() {
        return out;
    }
    out.push(heading("Proposals"));
    for p in &tab.proposals {
        let id = p.id;
        let findings = if p.findings.is_empty() {
            String::new()
        } else {
            let ids: Vec<String> = p.findings.iter().map(|f| format!("#{f}")).collect();
            format!(" · answers {}", ids.join(" "))
        };
        out.push(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .mb_2()
                .p_2()
                .border_l(px(theme::accent_edge()))
                .border_color(theme::agent_controlled())
                .bg(theme::agent_controlled_soft())
                .text_size(meta())
                .child(div().text_color(theme::agent_controlled()).child(format!(
                    "◆ {} · {}{findings}",
                    p.kind.label(),
                    p.agent
                )))
                .child(mono(p.sql.clone(), theme::text()).text_size(meta()))
                .when(!p.reason.is_empty(), |d| {
                    d.child(
                        div()
                            .text_color(theme::text_muted())
                            .child(p.reason.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        // Try: the index as a hypothetical one (HypoPG), nothing built
                        .when(
                            p.kind == kubiq_proto::db::DbProposalKind::Index && tab.can_try(),
                            |d| {
                                let sql = p.sql.clone();
                                d.child(ghost_button(
                                    crate::ui::eid2("db-plan-try", tab.session, id),
                                    Some(IconName::Eye),
                                    "Try",
                                    click(cx, key, move |this, k, _, cx| {
                                        this.db_plan_try(k, sql.clone(), cx)
                                    }),
                                ))
                            },
                        )
                        .when(tab.conn.is_some(), |d| {
                            d.child(ghost_button(
                                crate::ui::eid2("db-plan-apply", tab.session, id),
                                Some(IconName::Check),
                                "Apply",
                                click(cx, key, move |this, k, _, cx| {
                                    this.db_plan_proposal(k, id, true, cx)
                                }),
                            ))
                        })
                        .child(ghost_button(
                            crate::ui::eid2("db-plan-dismiss", tab.session, id),
                            Some(IconName::Close),
                            "Dismiss",
                            click(cx, key, move |this, k, _, cx| {
                                this.db_plan_proposal(k, id, false, cx)
                            }),
                        )),
                )
                .into_any_element(),
        );
    }
    out
}

/// The agents' notes on one node, each with its agent's name.
fn notes(tab: &DbPlanTab, node: usize) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let on: Vec<_> = tab.notes_on(node).collect();
    if on.is_empty() {
        return out;
    }
    out.push(heading("Agent notes"));
    for n in on {
        out.push(
            div()
                .pb_1()
                .text_size(meta())
                .text_color(theme::agent_controlled())
                .child(format!("✎ {}: {}", n.agent, n.text))
                .into_any_element(),
        );
    }
    out
}

fn detail(tab: &DbPlanTab, a: &Analysis, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let Some(n) = a.plan.node(tab.selected) else {
        return div().into_any_element();
    };
    let c = &n.calc;
    let hot = c.exclusive_pct.is_some_and(|p| p > 50.0);
    let mut rows = vec![kv(
        "Exclusive",
        time_text(n),
        if hot { theme::danger() } else { theme::text() },
    )];
    if let Some(r) = c.rows {
        rows.push(kv("Rows", count(r), theme::text()));
    }
    if let Some(p) = c.plan_rows {
        let bad = c.estimate.is_some_and(|e| e.factor >= 10.0);
        let est = match estimate_text(n).as_str() {
            "—" => count(p),
            e => format!("{} · {e}", count(p)),
        };
        rows.push(kv(
            "Estimated",
            est,
            if bad { theme::warning() } else { theme::text() },
        ));
    }
    if let Some(l) = n.actual_loops {
        rows.push(kv("Loops", count(l), theme::text()));
    }
    if let Some(r) = c.removed.filter(|r| *r > 0.0) {
        let pct = c
            .removed_pct
            .map(|p| format!(" · {p:.0} %"))
            .unwrap_or_default();
        rows.push(kv("Removed", format!("{}{pct}", count(r)), theme::danger()));
    }
    if let Some(f) = &n.filter {
        rows.push(kv("Filter", f.clone(), theme::text()));
    }
    if tab.buffers && !c.buffers.is_zero() {
        rows.push(kv("Buffers", buffers_text(n), theme::text()));
    }
    let on: Vec<&Finding> = a.on_node(c.id).collect();
    let mut body = div()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(n.label()),
        )
        .when_some(n.detail(), |d, line| {
            d.child(
                div()
                    .pb_2()
                    .text_size(meta())
                    .text_color(theme::text_muted())
                    .child(line),
            )
        })
        .children(rows)
        .children(notes(tab, c.id))
        .children(proposals(tab, key, cx))
        .child(heading("Findings on this node"));
    if on.is_empty() {
        body = body.child(
            div()
                .text_size(meta())
                .text_color(theme::text_faint())
                .child("No rule matched this node."),
        );
    }
    for f in on {
        body = body.child(
            div()
                .flex()
                .flex_col()
                .pb_2()
                .text_size(meta())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap_2()
                        .child(
                            mono(
                                format!("{} {}", severity_mark(f.severity), f.severity.label()),
                                severity_colour(f.severity),
                            )
                            .text_size(meta()),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .child(f.title.clone()),
                        ),
                )
                .child(div().text_color(theme::text_muted()).child(f.hint.clone()))
                .when_some(f.suggestion.as_ref(), |d, s| {
                    d.child(mono(s.text(), theme::text()).text_size(meta()))
                }),
        );
    }
    // every field, grouped
    let mut group: Option<Group> = None;
    for (g, k, v) in n.fields() {
        if group != Some(g) {
            body = body.child(heading(g.label()));
            group = Some(g);
        }
        body = body.child(kv(&k, v, theme::text_muted()));
    }
    div()
        .id(crate::ui::eid("db-plan-detail", tab.session))
        .flex_none()
        .w(px(theme::scaled(DETAIL_WIDTH)))
        .h_full()
        .overflow_y_scroll()
        .p_3()
        .border_l(px(theme::hairline()))
        .border_color(theme::border())
        .bg(theme::surface())
        .child(body)
        .into_any_element()
}

fn finding_row(
    f: &Finding,
    a: &Analysis,
    id: gpui::ElementId,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    let node = f
        .node
        .and_then(|n| a.plan.node(n))
        .map_or_else(|| "whole plan".to_string(), PgNode::label);
    div()
        .id(id)
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap_2()
        .px_2()
        .py_0p5()
        .text_size(meta())
        .when(selected, |d| d.bg(theme::accent_soft()))
        .child(
            div()
                .flex_none()
                .w(px(theme::scaled(76.0)))
                .child(state_chip(
                    f.severity.label(),
                    severity_colour(f.severity),
                    0.85,
                )),
        )
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(f.title.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme::text_muted())
                .child(f.hint.clone()),
        )
        .child(
            div()
                .flex_none()
                .max_w(px(theme::scaled(240.0)))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(theme::text_faint())
                .child(node),
        )
}

fn findings_list(
    tab: &DbPlanTab,
    a: &Analysis,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rows = a.findings.iter().enumerate().map(|(i, f)| {
        let row = finding_row(
            f,
            a,
            crate::ui::eid2("db-plan-finding", tab.session, i),
            f.node == Some(tab.selected),
        );
        // Ask agent to fix it, and Try its suggested index when HypoPG is there
        let index = tab.finding_index(i).filter(|_| tab.can_try());
        let row = row
            .when_some(index, |row, sql| {
                row.child(ghost_button(
                    crate::ui::eid2("db-plan-finding-try", tab.session, i),
                    Some(IconName::Eye),
                    "Try",
                    click(cx, key, move |this, k, _, cx| {
                        this.db_plan_try(k, sql.clone(), cx)
                    }),
                ))
            })
            .child(ghost_button(
                crate::ui::eid2("db-plan-finding-ask", tab.session, i),
                Some(IconName::Bot),
                "Ask agent",
                click(cx, key, move |this, k, window, cx| {
                    this.db_plan_ask(k, plan::AskAbout::Finding(i), window, cx)
                }),
            ));
        match f.node {
            Some(id) => row
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
                .on_click(click(cx, key, move |this, k, _, cx| {
                    this.db_plan_select(k, id, cx)
                })),
            None => row,
        }
    });
    div()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(theme::scaled(FINDINGS_HEIGHT)))
        .border_t(px(theme::hairline()))
        .border_color(theme::border())
        .child(
            div()
                .px_2()
                .py_1()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(format!("Findings ({})", a.findings.len())),
        )
        .child(
            div()
                .id(crate::ui::eid("db-plan-findings", tab.session))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .when(a.findings.is_empty(), |d| {
                    d.child(
                        div()
                            .px_2()
                            .text_size(meta())
                            .text_color(theme::text_faint())
                            .child("No rule matched this plan."),
                    )
                })
                .children(rows),
        )
        .into_any_element()
}

/// The SQL tab's plan result: the three worst findings over the tree.
pub fn top_findings(a: &Analysis, n: usize, result: usize) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .py_1()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .when(a.findings.is_empty(), |d| {
            d.child(
                div()
                    .px_2()
                    .text_size(meta())
                    .text_color(theme::text_faint())
                    .child("No rule matched this plan."),
            )
        })
        .children(
            a.findings
                .iter()
                .take(n)
                .enumerate()
                .map(|(i, f)| finding_row(f, a, crate::ui::eid2("db-plan-top", result, i), false)),
        )
        .into_any_element()
}
