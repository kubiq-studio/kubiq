//! The Activity panel of an advanced PostgreSQL connection — a centre tab, one per connection,
//! opened from the explorer's Admin group.
//!
//! Top to bottom: the toolbar (database, *Hide idle*, the filter, the poll interval, Pause and
//! Refresh), four stat tiles with sparklines (sessions, transactions per second, blocks hit, temp
//! bytes), the Sessions, Locks and Prepared tabs, and the detail strip of the selected session
//! with its query and *Ask agent*. A session row carries Cancel and Terminate. Both ask first.
//!
//! This file draws. Every gesture is a method of [`AppState`] in `app/db/activity.rs`. The render
//! marks the panel drawn, which is what lets the poll ask again (`state/db/activity.rs`).

use gpui::prelude::FluentBuilder as _;
use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px, uniform_list,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState};

use crate::app::AppState;
use crate::state::db::activity::{
    self as act, ActivityMenu, ActivityView, DbActivityTab, INTERVALS, LONG_SECS,
};
use crate::state::db::db_tab_label;
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::indexed;
use crate::ui::kit::panel::{Tab, tab_strip};
use crate::ui::kit::{
    Picker, RowAction, badge, check_label, confirm_modal, elided, field, ghost_button,
    icon_button_if, loading, row_action, spark,
};
use crate::ui::viewer::note;

use super::table::{bar, click, eid, muted, strip};

/// A stat tile's sparkline, at `ui_scale = 1.0`.
const SPARK_WIDTH: f32 = 72.0;
const SPARK_HEIGHT: f32 = 22.0;
/// A list row's height at `ui_scale = 1.0`.
const ROW_HEIGHT: f32 = 26.0;
/// The query of the selected session, at its tallest before it scrolls.
const QUERY_HEIGHT: f32 = 96.0;

/// The widgets one Activity panel owns, built in `app/db/activity.rs` where there is a `Window`.
pub struct ActivityWidgets {
    pub filter: gpui::Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

impl ActivityWidgets {
    pub fn of(tab: &DbActivityTab) -> Option<&Self> {
        tab.widgets.as_ref()?.downcast_ref()
    }
}

/// The tab: `Activity · <connection>`.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let label = app
        .db(cx)
        .and_then(|db| {
            let tab = db.activity_tab(key)?;
            let conn = db.connection(tab.conn)?;
            Some(format!("Activity \u{b7} {}", conn.config.name))
        })
        .unwrap_or_else(|| db_tab_label(key));
    TabInfo {
        label: label.into(),
        ..TabInfo::default()
    }
}

/// The panel body.
pub fn render(
    app: &AppState,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = db.activity_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let Some(widgets) = ActivityWidgets::of(tab) else {
        return note("Opening activity\u{2026}", theme::text_faint());
    };
    tab.mark_drawn();
    let body = if tab.activity.is_none() {
        match &tab.error {
            Some(error) => {
                strip("db-activity-error", theme::danger(), error.clone()).into_any_element()
            }
            None => div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .items_center()
                .justify_center()
                .child(loading(
                    eid("db-activity-loading", key),
                    Some("Loading activity\u{2026}"),
                ))
                .into_any_element(),
        }
    } else {
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .when_some(tab.error.clone(), |this, error| {
                this.child(strip("db-activity-error", theme::danger(), error))
            })
            .child(tiles(tab))
            .child(views(tab, key, cx))
            .child(list(tab, key, cx))
            .children(detail(tab, key, cx))
            .into_any_element()
    };
    div()
        .id(ElementId::Name(format!("db-activity:{key}").into()))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(toolbar(tab, widgets, key, cx))
        .child(body)
        .children(confirm(tab, key, window, cx))
        .into_any_element()
}

// ── The toolbar ─────────────────────────────────────────────────────

fn toolbar(
    tab: &DbActivityTab,
    widgets: &ActivityWidgets,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let databases: Vec<String> = std::iter::once("All databases".to_string())
        .chain(
            tab.activity
                .as_ref()
                .map(|a| a.databases.clone())
                .unwrap_or_default(),
        )
        .collect();
    let db_index = tab
        .database
        .as_ref()
        .and_then(|d| databases.iter().position(|x| x == d))
        .unwrap_or(0);
    let (open, close, pick) = (key.to_string(), key.to_string(), key.to_string());
    let database = Picker::new(
        eid("db-activity-database", key),
        databases.get(db_index).cloned().unwrap_or_default(),
    )
    .tooltip("Database")
    .items(databases.iter())
    .selected(db_index)
    .open(tab.menu == Some(ActivityMenu::Database))
    .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
        this.db_activity_open_menu(&open, ActivityMenu::Database, cx)
    }))
    .on_pick(indexed(&entity, move |this, index, _, cx| {
        this.db_activity_pick_database(&pick, index, cx)
    }))
    .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
        this.db_activity_close_menu(&close, cx)
    }));

    let labels: Vec<String> = INTERVALS.iter().map(|s| format!("{s} s")).collect();
    let at = INTERVALS
        .iter()
        .position(|s| *s == tab.interval)
        .unwrap_or(1);
    let (open, close, pick) = (key.to_string(), key.to_string(), key.to_string());
    let interval = Picker::new(
        eid("db-activity-interval", key),
        labels.get(at).cloned().unwrap_or_default(),
    )
    .tooltip("Read again every")
    .items(labels.iter())
    .selected(at)
    .open(tab.menu == Some(ActivityMenu::Interval))
    .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
        this.db_activity_open_menu(&open, ActivityMenu::Interval, cx)
    }))
    .on_pick(indexed(&entity, move |this, index, _, cx| {
        this.db_activity_pick_interval(&pick, index, cx)
    }))
    .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
        this.db_activity_close_menu(&close, cx)
    }));

    bar()
        .pr_1()
        .child(database)
        .child(check_label(
            eid("db-activity-idle", key),
            "Hide idle",
            tab.hide_idle,
            true,
            click(cx, key, |this, key, _, cx| {
                this.db_activity_toggle_idle(key, cx)
            }),
        ))
        .child(
            field(theme::border(), false)
                .flex_1()
                .max_w(px(theme::scaled(360.)))
                .h_full()
                .min_w(px(0.))
                .px_2()
                .child(Input::new(&widgets.filter).appearance(false)),
        )
        .child(div().flex_1())
        .child(muted("Refresh"))
        .child(interval)
        .child(ghost_button(
            eid("db-activity-pause", key),
            None,
            if tab.paused { "Resume" } else { "Pause" },
            click(cx, key, |this, key, _, cx| {
                this.db_activity_toggle_pause(key, cx)
            }),
        ))
        .child(icon_button_if(
            eid("db-activity-refresh", key),
            IconName::RotateCw,
            "Read the activity now",
            tab.request.is_none(),
            click(cx, key, |this, key, _, cx| {
                this.db_activity_refresh(key, cx)
            }),
        ))
        .into_any_element()
}

// ── The stat tiles ──────────────────────────────────────────────────

fn tile(value: String, caption: String, series: usize, values: Vec<f64>) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_3()
        .flex_1()
        .min_w(px(0.))
        .px_3()
        .py_2()
        .border_l(px(theme::accent_edge()))
        .border_color(theme::db_chart(series))
        .bg(theme::surface())
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .text_color(theme::text())
                        .font_family(theme::MONO_FONT)
                        .child(value),
                )
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_muted())
                        .child(caption),
                ),
        )
        .child(div().flex_1())
        .child(spark(
            values,
            theme::db_chart(series),
            SPARK_WIDTH,
            SPARK_HEIGHT,
        ))
}

fn tiles(tab: &DbActivityTab) -> AnyElement {
    let last = tab.last().copied().unwrap_or_default();
    let hist = |f: &dyn Fn(&act::Sample) -> Option<f64>| -> Vec<f64> {
        tab.history.iter().filter_map(f).collect()
    };
    div()
        .flex()
        .flex_row()
        .flex_none()
        .gap_px()
        .bg(theme::border())
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .child(tile(
            last.sessions.to_string(),
            format!("Sessions \u{b7} {} active", last.active),
            1,
            hist(&|s| Some(s.sessions as f64)),
        ))
        .child(tile(
            tab.last_tps()
                .map(act::rate)
                .unwrap_or_else(|| "\u{2014}".into()),
            "Transactions / s".into(),
            2,
            hist(&|s| s.tps),
        ))
        .child(tile(
            last.hit
                .map(|h| format!("{h:.1} %"))
                .unwrap_or_else(|| "\u{2014}".into()),
            "Blocks hit".into(),
            3,
            hist(&|s| s.hit),
        ))
        .child(tile(
            act::bytes(last.temp_bytes),
            "Temp files".into(),
            4,
            hist(&|s| Some(s.temp_bytes as f64)),
        ))
        .into_any_element()
}

// ── The three lists ─────────────────────────────────────────────────

fn views(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let labels = [
        format!("Sessions ({})", tab.visible_sessions().len()),
        format!(
            "Locks ({})",
            tab.locks().len() + tab.activity.as_ref().map_or(0, |a| a.locks_more)
        ),
        format!("Prepared ({})", tab.prepared().len()),
    ];
    let active = ActivityView::ALL
        .iter()
        .position(|v| *v == tab.view)
        .unwrap_or(0);
    let select = key.to_string();
    tab_strip(
        "db-activity-views",
        labels.into_iter().map(Tab::new).collect(),
        active,
        indexed(&cx.entity(), move |this, index, _, cx| {
            let view = ActivityView::ALL.get(index).copied().unwrap_or_default();
            this.db_activity_set_view(&select, view, cx);
        }),
        None,
        None,
    )
    .into_any_element()
}

/// One cell of a list row: fixed width, or the rest of the row when `width` is `None`.
fn cell(width: Option<f32>, child: impl IntoElement) -> Div {
    let cell = div().flex().items_center().min_w(px(0.)).px_1();
    match width {
        Some(w) => cell.w(px(theme::scaled(w))).flex_none(),
        None => cell.flex_1(),
    }
    .child(child)
}

fn text_cell(
    id: ElementId,
    width: Option<f32>,
    text: impl Into<SharedString>,
    colour: Rgba,
) -> Div {
    cell(
        width,
        elided(id, text, colour, theme::font(Family::Chrome, Role::Label)),
    )
}

fn header(columns: &[(&'static str, Option<f32>)]) -> Div {
    div()
        .flex()
        .flex_row()
        .flex_none()
        .h(px(theme::scaled(ROW_HEIGHT)))
        .pl(px(theme::accent_edge()))
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .bg(theme::surface())
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .children(columns.iter().map(|(label, width)| cell(*width, *label)))
}

fn row_frame(id: ElementId, edge: Rgba, selected: bool) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .h(px(theme::scaled(ROW_HEIGHT)))
        .border_l(px(theme::accent_edge()))
        .border_color(edge)
        .border_b(px(theme::hairline()))
        .when(selected, |this| this.bg(theme::selected()))
        .when(!selected, |this| this.hover(|s| s.bg(theme::hover())))
}

/// Draws the rows `range` of one list, from the tab as it stands when the list is laid out.
type Rows =
    fn(&DbActivityTab, &str, Range<usize>, &Entity<AppState>, &mut Window) -> Vec<AnyElement>;

/// A list body: `count` rows in a virtualised list (`uniform_list`), so only the rows on screen
/// are built, and a line counting the `more` rows the host did not send.
#[allow(clippy::too_many_arguments)]
fn scroller(
    id: &str,
    key: &str,
    count: usize,
    more: usize,
    header: Div,
    empty: &str,
    rows: Rows,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let body = if count == 0 {
        note(empty.to_string(), theme::text_faint())
    } else {
        let (view, key) = (cx.entity(), key.to_string());
        uniform_list(
            ElementId::Name(format!("{id}:{key}").into()),
            count,
            move |range, window, cx| {
                let app = view.read(cx);
                match app.db(cx).and_then(|db| db.activity_tab(&key)) {
                    Some(tab) => rows(tab, &key, range, &view, window),
                    None => Vec::new(),
                }
            },
        )
        .flex_1()
        .min_h(px(0.))
        .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(header)
        .child(body)
        .when(more > 0, |this| {
            this.child(div().px_2().py_1().child(muted(format!(
                "{more} more not shown. Narrow the list with the filter or the database."
            ))))
        })
        .into_any_element()
}

fn list(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    match tab.view {
        ActivityView::Sessions => sessions(tab, key, cx),
        ActivityView::Locks => locks(tab, key, cx),
        ActivityView::Prepared => prepared(tab, key, cx),
    }
}

/// The state as a badge: active, idle in xact, idle.
fn state_badge(state: Option<&str>) -> AnyElement {
    let (label, colour) = match state {
        Some("active") => ("active", theme::success()),
        Some(s) if s.starts_with("idle in transaction") => ("idle in xact", theme::warning()),
        Some("idle") => ("idle", theme::text_muted()),
        Some(other) => (other, theme::text_faint()),
        None => ("unknown", theme::text_faint()),
    };
    badge(label, colour).into_any_element()
}

/// A pid that selects its session. Pid 0 is a prepared transaction, which has no session.
fn pid_link(
    id: ElementId,
    pid: i32,
    key: &str,
    view: &Entity<AppState>,
    window: &mut Window,
) -> AnyElement {
    if pid == 0 {
        return muted("\u{2190} prepared")
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .px_1()
            .into_any_element();
    }
    let key = key.to_string();
    div()
        .id(id)
        .flex_none()
        .px_1()
        .cursor_pointer()
        .text_color(theme::danger())
        .font_family(theme::MONO_FONT)
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .hover(|s| s.underline())
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(format!("Blocked by {pid}. Select it."))
                .build(window, cx)
        })
        .on_click(
            window.listener_for(view, move |this, _: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                this.db_activity_select(&key, pid, window, cx)
            }),
        )
        .child(format!("\u{2190} {pid}"))
        .into_any_element()
}

const SESSION_COLUMNS: [(&str, Option<f32>); 9] = [
    ("pid", Some(110.)),
    ("user", Some(96.)),
    ("application", Some(120.)),
    ("database", Some(96.)),
    ("state", Some(90.)),
    ("duration", Some(70.)),
    ("wait", Some(140.)),
    ("query", None),
    ("", Some(76.)),
];

fn sessions(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    scroller(
        "db-activity-sessions",
        key,
        tab.visible().len(),
        0,
        header(&SESSION_COLUMNS),
        "No session matches. Clear the filter or show idle sessions.",
        session_rows,
        cx,
    )
}

/// The session rows `range` of the list.
fn session_rows(
    tab: &DbActivityTab,
    key: &str,
    range: Range<usize>,
    view: &Entity<AppState>,
    window: &mut Window,
) -> Vec<AnyElement> {
    let visible = tab.visible();
    let Some(shown) = visible.get(range) else {
        return Vec::new();
    };
    shown
        .iter()
        .map(|&(s, text)| {
            let pid = s.pid;
            let id = |tag: &str| ElementId::Name(format!("db-act-{tag}:{key}:{pid}").into());
            let selected = tab.selected == Some(pid);
            let long = s.duration_secs().is_some_and(|d| d > LONG_SECS)
                && (s.is_active() || s.idle_in_transaction());
            let edge = if !s.blocked_by.is_empty() {
                theme::danger()
            } else if long {
                theme::warning()
            } else if selected {
                theme::accent()
            } else {
                theme::transparent()
            };
            let mut pid_cell = div().flex().flex_row().items_center().child(
                div()
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Chrome, Role::Label))
                    .child(pid.to_string()),
            );
            if let Some(&blocker) = s.blocked_by.first() {
                pid_cell = pid_cell.child(pid_link(id("blocker"), blocker, key, view, window));
            }
            let actions: AnyElement = if s.own {
                muted("this session")
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .into_any_element()
            } else {
                let (cancel, terminate) = (key.to_string(), key.to_string());
                div()
                    .flex()
                    .flex_row()
                    .child(
                        row_action(
                            id("cancel"),
                            RowAction::Stop,
                            window.listener_for(view, move |this, _: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.db_activity_ask_signal(&cancel, pid, false, cx)
                            }),
                        )
                        .tip(format!("Cancel the query of pid {pid}"))
                        .enabled(s.is_active() && tab.signal_request.is_none()),
                    )
                    .child(
                        row_action(
                            id("terminate"),
                            RowAction::Delete,
                            window.listener_for(view, move |this, _: &gpui::ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.db_activity_ask_signal(&terminate, pid, true, cx)
                            }),
                        )
                        .tip(format!("Terminate the session of pid {pid}"))
                        .enabled(tab.signal_request.is_none()),
                    )
                    .into_any_element()
            };
            let select = key.to_string();
            row_frame(id("row"), edge, selected)
                .cursor_pointer()
                .on_click(window.listener_for(
                    view,
                    move |this, _: &gpui::ClickEvent, window, cx| {
                        this.db_activity_select(&select, pid, window, cx)
                    },
                ))
                .child(cell(Some(110.), pid_cell))
                .child(text_cell(
                    id("user"),
                    Some(96.),
                    s.user.clone().unwrap_or_default(),
                    theme::text(),
                ))
                .child(text_cell(
                    id("app"),
                    Some(120.),
                    s.application.clone(),
                    theme::text(),
                ))
                .child(text_cell(
                    id("db"),
                    Some(96.),
                    s.database.clone().unwrap_or_default(),
                    theme::text_muted(),
                ))
                .child(cell(Some(90.), state_badge(s.state.as_deref())))
                .child(text_cell(
                    id("dur"),
                    Some(70.),
                    s.duration_secs().map(act::duration).unwrap_or_default(),
                    theme::text_muted(),
                ))
                .child(text_cell(
                    id("wait"),
                    Some(140.),
                    s.wait().unwrap_or_else(|| "\u{2014}".into()),
                    theme::text_muted(),
                ))
                .child(
                    text_cell(id("query"), None, text.line.clone(), theme::text())
                        .font_family(theme::MONO_FONT),
                )
                .child(cell(Some(76.), actions))
                .into_any_element()
        })
        .collect()
}

const LOCK_COLUMNS: [(&str, Option<f32>); 6] = [
    ("pid", Some(80.)),
    ("lock type", Some(120.)),
    ("relation", None),
    ("mode", Some(170.)),
    ("granted", Some(90.)),
    ("database", Some(120.)),
];

fn locks(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    scroller(
        "db-activity-locks",
        key,
        tab.locks().len(),
        tab.activity.as_ref().map_or(0, |a| a.locks_more),
        header(&LOCK_COLUMNS),
        "No lock is held by another session.",
        lock_rows,
        cx,
    )
}

/// The lock rows `range` of the list.
fn lock_rows(
    tab: &DbActivityTab,
    key: &str,
    range: Range<usize>,
    view: &Entity<AppState>,
    window: &mut Window,
) -> Vec<AnyElement> {
    let start = range.start;
    let Some(shown) = tab.locks().get(range) else {
        return Vec::new();
    };
    shown
        .iter()
        .enumerate()
        .map(|(at, l)| {
            let i = start + at;
            let id = |tag: &str| ElementId::Name(format!("db-lock-{tag}:{key}:{i}").into());
            let pid = l.pid;
            let holder = match &l.prepared {
                Some(gid) => format!("prepared {gid}"),
                None => pid.to_string(),
            };
            let select = key.to_string();
            row_frame(
                id("row"),
                if l.granted {
                    theme::transparent()
                } else {
                    theme::danger()
                },
                false,
            )
            .cursor_pointer()
            .on_click(
                window.listener_for(view, move |this, _: &gpui::ClickEvent, window, cx| {
                    this.db_activity_select(&select, pid, window, cx)
                }),
            )
            .child(
                text_cell(id("pid"), Some(80.), holder, theme::text())
                    .font_family(theme::MONO_FONT),
            )
            .child(text_cell(
                id("type"),
                Some(120.),
                l.lock_type.clone(),
                theme::text_muted(),
            ))
            .child(text_cell(
                id("rel"),
                None,
                l.relation.clone().unwrap_or_else(|| "\u{2014}".into()),
                theme::text(),
            ))
            .child(text_cell(
                id("mode"),
                Some(170.),
                l.mode.clone(),
                theme::text(),
            ))
            .child(cell(
                Some(90.),
                if l.granted {
                    badge("granted", theme::success())
                } else {
                    badge("waiting", theme::danger())
                },
            ))
            .child(text_cell(
                id("db"),
                Some(120.),
                l.database.clone().unwrap_or_default(),
                theme::text_muted(),
            ))
            .into_any_element()
        })
        .collect()
}

const PREPARED_COLUMNS: [(&str, Option<f32>); 5] = [
    ("transaction", Some(110.)),
    ("gid", None),
    ("owner", Some(120.)),
    ("database", Some(120.)),
    ("prepared", Some(200.)),
];

fn prepared(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    scroller(
        "db-activity-prepared",
        key,
        tab.prepared().len(),
        0,
        header(&PREPARED_COLUMNS),
        "No prepared transaction waits for COMMIT PREPARED.",
        prepared_rows,
        cx,
    )
}

/// The prepared transaction rows `range` of the list.
fn prepared_rows(
    tab: &DbActivityTab,
    key: &str,
    range: Range<usize>,
    _view: &Entity<AppState>,
    _window: &mut Window,
) -> Vec<AnyElement> {
    let start = range.start;
    let Some(shown) = tab.prepared().get(range) else {
        return Vec::new();
    };
    shown
        .iter()
        .enumerate()
        .map(|(at, p)| {
            let i = start + at;
            let id = |tag: &str| ElementId::Name(format!("db-prep-{tag}:{key}:{i}").into());
            row_frame(id("row"), theme::warning(), false)
                .child(text_cell(
                    id("xact"),
                    Some(110.),
                    p.transaction.clone(),
                    theme::text(),
                ))
                .child(text_cell(id("gid"), None, p.gid.clone(), theme::text()))
                .child(text_cell(
                    id("owner"),
                    Some(120.),
                    p.owner.clone(),
                    theme::text_muted(),
                ))
                .child(text_cell(
                    id("db"),
                    Some(120.),
                    p.database.clone(),
                    theme::text_muted(),
                ))
                .child(text_cell(
                    id("at"),
                    Some(200.),
                    p.prepared.clone(),
                    theme::text_muted(),
                ))
                .into_any_element()
        })
        .collect()
}

// ── The detail strip ────────────────────────────────────────────────

fn detail(tab: &DbActivityTab, key: &str, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let frame = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .px_2()
        .py_1()
        .border_t(px(theme::hairline()))
        .border_color(theme::border())
        .bg(theme::surface())
        .text_size(theme::font(Family::Chrome, Role::Label));
    let Some(s) = tab.selected_session() else {
        return Some(
            frame
                .child(muted(
                    "Select a session to see its query and what blocks it.",
                ))
                .into_any_element(),
        );
    };
    let blocked = !s.blocked_by.is_empty();
    Some(
        frame
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w(px(0.)).child(elided(
                        eid("db-activity-summary", key),
                        tab.summary(s),
                        if blocked {
                            theme::danger()
                        } else {
                            theme::text()
                        },
                        theme::font(Family::Chrome, Role::Label),
                    )))
                    .child(ghost_button(
                        eid("db-activity-ask", key),
                        None,
                        "Ask agent",
                        click(cx, key, |this, key, window, cx| {
                            this.db_activity_ask_agent(key, window, cx)
                        }),
                    )),
            )
            .child(
                div()
                    .id(eid("db-activity-query", key))
                    .max_h(px(theme::scaled(QUERY_HEIGHT)))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .bg(theme::pane_bg())
                    .font_family(theme::MONO_FONT)
                    .text_color(theme::text())
                    .child(if s.query_truncated {
                        format!("{}\u{2026}", s.query)
                    } else {
                        s.query.clone()
                    }),
            )
            .into_any_element(),
    )
}

// ── The question ────────────────────────────────────────────────────

fn confirm(
    tab: &DbActivityTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let ask = tab.confirm.as_ref()?;
    let who = format!(
        "{} from {} on {}",
        if ask.user.is_empty() { "?" } else { &ask.user },
        if ask.application.is_empty() {
            "an unnamed application"
        } else {
            &ask.application
        },
        if ask.database.is_empty() {
            "?"
        } else {
            &ask.database
        },
    );
    let query = if ask.query.chars().count() > 300 {
        format!(
            "{}\u{2026}",
            ask.query.chars().take(300).collect::<String>()
        )
    } else {
        ask.query.clone()
    };
    let (title, message, label) = if ask.terminate {
        (
            format!("Terminate pid {}", ask.pid),
            format!(
                "This ends the session of {who}.{} Its client loses the connection.\n\nQuery: {query}\n\nRuns SELECT pg_terminate_backend({}).",
                if ask.in_transaction {
                    " Its open transaction rolls back."
                } else {
                    ""
                },
                ask.pid
            ),
            "Terminate session",
        )
    } else {
        (
            format!("Cancel pid {}", ask.pid),
            format!(
                "This cancels the running query of {who}. The session stays connected.\n\nQuery: {query}\n\nRuns SELECT pg_cancel_backend({}).",
                ask.pid
            ),
            "Cancel query",
        )
    };
    let (yes, no) = (key.to_string(), key.to_string());
    Some(confirm_modal(
        "db-activity-confirm",
        &title,
        &message,
        label,
        ask.terminate,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_activity_confirm(&yes, true, cx)
        }),
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_activity_confirm(&no, false, cx)
        }),
        window,
    ))
}
