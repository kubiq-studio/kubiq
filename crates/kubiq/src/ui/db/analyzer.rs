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
//! A plan without a connection (pasted, or a `*.pgplan.md` document's) has no Re-explain and no
//! toggles. A text with several plans shows one pill for each. [`body`] draws any plan tab, so the
//! document viewer (`ui::db::plan_doc`) draws its own with it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, point, px,
};
use gpui_component::IconName;
use kubiq_db::pg::plan::findings::{blocks, count, ms};
use kubiq_db::pg::plan::{Analysis, Direction, Finding, Group, PgNode, Severity};

use crate::app::AppState;
use crate::state::db::analyzer::{
    self as plan, CARD, DbPlanTab, NodeMarks, PlanView, StatRow, Step,
};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::blocks::{self, Board, Look};
use crate::ui::kit::canvas::Link;
use crate::ui::kit::{
    choice_pill, elided, ghost_button, loading, meter, mono, primary_button, state_chip,
    toggle_pill,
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
    TabInfo {
        label: tab
            .map_or_else(|| "Plan".to_string(), |t| t.title.clone())
            .into(),
        dot_colour: tab.filter(|t| t.is_running()).map(|_| theme::info()),
        dot_pulse: tab.is_some_and(DbPlanTab::is_running),
        tooltip: tab.map(|t| SharedString::from(t.sql.clone())),
        ..TabInfo::default()
    }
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
        None => note(
            tab.error.as_deref().unwrap_or("No plan."),
            theme::text_faint(),
        ),
        Some(a) => match tab.view {
            PlanView::Graph => graph(tab, a, key, window, cx),
            PlanView::Table => table(tab, a, key, cx),
            PlanView::Stats => stats(tab, a),
            PlanView::Raw => raw(tab),
        },
    };
    let side = tab
        .analysis
        .as_ref()
        .filter(|_| tab.detail && tab.view != PlanView::Raw)
        .map(|a| detail(tab, a));
    div()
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
        .child(toolbar(tab, key, cx))
        .when_some(tab.confirm.as_ref(), |this, check| {
            this.child(confirm_bar(key, &check.question(), cx))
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
        })
        .when(tab.analysis.is_some(), |this| {
            this.child(ghost_button(
                crate::ui::eid("db-plan-ask", tab.session),
                Some(IconName::Bot),
                "Ask agent",
                click(cx, key, |this, k, window, cx| {
                    this.db_plan_ask_agent(k, window, cx)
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
        })
        .child(ghost_button(
            crate::ui::eid("db-plan-paste", tab.session),
            Some(IconName::Copy),
            "Paste plan",
            click(cx, key, |this, _, _, cx| this.db_plan_paste(cx)),
        ))
        .when(tab.is_running(), |this| {
            this.child(loading(
                crate::ui::eid("db-plan-loading", tab.session),
                Some("Explaining…"),
            ))
        })
        .child(div().flex_1())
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
        .child(badges(marks));
        board.block((x, y, CARD.0, CARD.1), card);
    }
    blocks::scroller(crate::ui::eid("db-plan-graph", tab.session), &tab.scroll)
        .child(board.content(window.viewport_size()))
        .into_any_element()
}

/// `▲ High ▲ Medium ◆ 2`: one mark per severity above Info, then how many more.
fn badges(marks: &NodeMarks) -> AnyElement {
    let sevs = &marks.severities;
    let total = marks.count;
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

/// The plan as captured (JSON pretty-printed, any other format as it came), with a Copy.
fn raw(tab: &DbPlanTab) -> AnyElement {
    let pretty = serde_json::from_str::<serde_json::Value>(&tab.raw)
        .ok()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| tab.raw.clone());
    let copy = pretty.clone();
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
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                    },
                )),
        )
        .child(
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
                })),
        )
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

fn detail(tab: &DbPlanTab, a: &Analysis) -> AnyElement {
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
