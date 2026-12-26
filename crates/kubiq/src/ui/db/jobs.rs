//! The Jobs panel: the maintenance, import and export jobs this window started, a bottom tab.
//! An import or an export shows its bytes, with a meter when the total is known.
//!
//! The list on the left (statement, state badge, elapsed time), the log of the selected job on the
//! right: the statement, the server's notices as they came, then the outcome. Stop cancels a
//! running job, *Clear finished* drops the rest. State is `state/db/jobs.rs`, gestures
//! `app/db/maintenance.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Rgba,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};

use crate::app::AppState;
use crate::state::db::jobs::{DbJob, JobState};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::eid;
use crate::ui::kit::{
    KubiqIcon, badge, elided, ghost_button_if, icon_button_if, meter, mono, panel,
};

/// The list's width at `ui_scale = 1.0`.
const LIST_WIDTH: f32 = 300.0;

/// The tab: `Jobs`, with a running dot while one runs.
pub fn tab(app: &AppState, cx: &gpui::App) -> TabInfo {
    let running = app.db(cx).is_some_and(|db| db.jobs.running() > 0);
    TabInfo {
        label: "Jobs".into(),
        dot_colour: running.then(theme::accent),
        ..TabInfo::default()
    }
}

fn state_colour(state: &JobState) -> Rgba {
    match state {
        JobState::Queued => theme::text_muted(),
        JobState::Running => theme::accent(),
        JobState::Done => theme::success(),
        JobState::Failed(_) => theme::danger(),
        JobState::Cancelled => theme::warning(),
    }
}

/// A byte count as a person reads it.
fn bytes(n: u64) -> String {
    match n {
        0..1_024 => format!("{n} B"),
        1_024..1_048_576 => format!("{:.1} kB", n as f64 / 1_024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", n as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", n as f64 / 1_073_741_824.0),
    }
}

fn elapsed(job: &DbJob) -> String {
    format!("{:.1} s", job.seconds())
}

/// The panel body.
pub fn render(app: &AppState, _window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return div().into_any_element();
    };
    let jobs = &db.jobs;
    let shown = jobs.shown();
    let size = theme::font(Family::Chrome, Role::Body);

    let any_finished = jobs.list.iter().any(|j| j.state.finished());
    let stop_target = shown
        .filter(|j| !j.state.finished())
        .map(|j| (j.id, j.stopping));
    let toolbar = div()
        .h(px(32.))
        .px_2()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .text_size(size)
                .text_color(theme::text_muted())
                .child(format!("{} running", jobs.running())),
        )
        .child(icon_button_if(
            "db-jobs-stop",
            KubiqIcon::ActionStop,
            "Stop",
            stop_target.is_some_and(|(_, stopping)| !stopping),
            cx.listener(move |this, _, _, cx| {
                if let Some((job, _)) = stop_target {
                    this.stop_db_job(job, cx);
                }
            }),
        ))
        .child(ghost_button_if(
            "db-jobs-clear",
            None,
            "Clear finished",
            any_finished,
            "No job has finished",
            cx.listener(|this, _, _, cx| this.clear_db_jobs(cx)),
        ));

    let list = div()
        .id("db-jobs-list")
        .w(px(LIST_WIDTH))
        .flex_none()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .border_r_1()
        .border_color(theme::border())
        .children(jobs.list.iter().map(|job| {
            let id = job.id;
            let selected = shown.is_some_and(|s| s.id == id);
            div()
                .id(eid("db-job", id))
                .h(px(26.))
                .px_2()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .when(selected, |row| row.bg(theme::selected()))
                .hover(|row| row.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| this.select_db_job(id, cx)))
                .child(div().flex_1().min_w(px(0.)).child(elided(
                    eid("db-job-title", id),
                    job.statement.clone(),
                    theme::text(),
                    size,
                )))
                .child(badge(job.state.word(), state_colour(&job.state)))
                .child(mono(elapsed(job), theme::text_muted()))
        }));

    let log = match shown {
        None => div()
            .flex_1()
            .p_3()
            .text_size(size)
            .text_color(theme::text_muted())
            .child("No job yet. Start one from a database, schema or table row's Maintenance, Import or Export entries.")
            .into_any_element(),
        Some(job) => {
            let outcome = match &job.state {
                JobState::Queued | JobState::Running if job.stopping => {
                    ("Stopping…".to_string(), theme::warning())
                }
                JobState::Queued => (
                    "Queued behind another job on this connection".to_string(),
                    theme::text_muted(),
                ),
                JobState::Running => (format!("Running for {}", elapsed(job)), theme::text_muted()),
                JobState::Done => (format!("Done in {}", elapsed(job)), theme::success()),
                JobState::Failed(cause) => (cause.clone(), theme::danger()),
                JobState::Cancelled => {
                    (format!("Cancelled after {}", elapsed(job)), theme::warning())
                }
            };
            crate::ui::kit::scroll_area(
                div()
                    .id("db-jobs-log")
                    .flex_1()
                    .min_w(px(0.))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll()
                    .child(mono(job.statement.clone(), theme::text_strong()))
                    .when_some(job.progress, |log, (done, total)| {
                        let line = match total {
                            Some(total) => format!("{} of {}", bytes(done), bytes(total)),
                            None => bytes(done),
                        };
                        log.when_some(total.filter(|t| *t > 0), |log, total| {
                            log.child(meter(
                                (done as f64 / total as f64).min(1.0) as f32,
                                theme::accent(),
                            ))
                        })
                        .child(mono(line, theme::text_muted()))
                    })
                    .when(job.dropped > 0, |log| {
                        log.child(mono(
                            format!("… {} earlier lines dropped", job.dropped),
                            theme::text_muted(),
                        ))
                    })
                    .children(job.lines.iter().map(|line| {
                        let colour = match line.severity.as_str() {
                            "WARNING" => theme::warning(),
                            "ERROR" | "FATAL" | "PANIC" => theme::danger(),
                            // A backup or restore tool's own line: its words say what it is.
                            "" if line.message.to_lowercase().contains("error") => theme::danger(),
                            "" if line.message.to_lowercase().contains("warning") => theme::warning(),
                            _ => theme::text(),
                        };
                        mono(line.line(), colour)
                    }))
                    .child(mono(outcome.0, outcome.1)),
            )
            .into_any_element()
        }
    };

    panel()
        .size_full()
        .child(toolbar)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h(px(0.))
                .child(crate::ui::kit::scroll_area(list))
                .child(log),
        )
        .into_any_element()
}
