//! A Plotly chart of a notebook: its card under the cell, and its tab.
//!
//! The card shows the picture that the output carries, or says what the chart holds. The tab draws
//! it with plotly.js in a web panel. What the clicks do is `app/notebook_outputs.rs`.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_notebook::chart::Figure;

use crate::app::AppState;
use crate::ext::panel::{ExtPanelSpec, register};
use crate::ext::{Registry, ids};
use crate::state::Region;
use crate::state::notebook::Key;
use crate::state::notebook_charts::{Chart, panel_key};
use crate::state::web_panel::BundleState;
use crate::theme::{self, Family, Role};
use crate::ui::cells::output;
use crate::ui::kit::{ghost_button, mono};
use crate::ui::viewer::{note, web};
use crate::ui::{handler, web_view};
use crate::web_export::bridge::PLOTLY_APP;

fn name(figure: &Figure) -> String {
    figure.title.clone().unwrap_or_else(|| "Chart".into())
}

/// The chart under its cell. `picture` is a static picture of it, when the output has one.
pub(super) fn card(
    key: &Key,
    cell: &str,
    i: usize,
    figure: Arc<Figure>,
    plain: Option<String>,
    picture: Option<AnyElement>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let (of, at) = (key.clone(), cell.to_string());
    let (title, facts) = (name(&figure), figure.facts());
    // The interface serves the chart on loopback, and a page serves nothing.
    let button = format!("nb-chart-{cell}-{i}-open");
    let open = (!crate::IN_PAGE).then(|| {
        let open = handler(&view, move |this, _, cx| {
            this.open_chart(&of, &at, i, figure.clone(), plain.clone(), cx)
        });
        ghost_button(
            SharedString::from(format!("nb-chart-{cell}-{i}-open")),
            Some(IconName::ExternalLink),
            "Open chart",
            move |_, window, cx| open(window, cx),
        )
        .debug_selector(move || button)
    });
    let selector = format!("nb-chart-{cell}-{i}");
    div()
        .debug_selector(move || selector)
        .w_full()
        .flex()
        .flex_col()
        .gap_2()
        .children(picture)
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_l(px(theme::accent_edge()))
                .border_color(theme::accent())
                .bg(theme::surface())
                .child(
                    Icon::new(IconName::ChartPie)
                        .with_size(Size::Size(theme::icon_sm()))
                        .text_color(theme::text_muted()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::font(Family::Content, Role::Body))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_strong())
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::font(Family::Content, Role::Meta))
                                .text_color(theme::text_faint())
                                .child(facts),
                        ),
                )
                .children(open),
        )
        .into_any_element()
}

/// Give an open tab the figure that its cell has now.
pub(super) fn follow(
    app: &mut AppState,
    key: &Key,
    cell: &str,
    i: usize,
    figure: &Arc<Figure>,
    cx: &mut Context<AppState>,
) {
    let chart = app.charts.tabs.get_mut(&panel_key(key, cell, i));
    if chart.is_some_and(|chart| chart.refresh(figure)) {
        cx.notify();
    }
}

/// Registers the tab of a chart.
pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    register(
        reg,
        ExtPanelSpec {
            id: ids::CHART_PANEL,
            title: |app, key, _| {
                let chart = app.charts.tabs.get(key);
                chart.map_or("Chart".into(), |chart| name(&chart.figure).into())
            },
            render: tab,
            closed: Some(|app, key, _| app.closed_chart(key)),
            home: Region::Centre,
        },
    );
}

fn tab(app: &AppState, key: &str, _: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(chart) = app.charts.tabs.get(key) else {
        return note("This chart is closed.", theme::text_faint());
    };
    div()
        .id(SharedString::from(key.to_string()))
        .debug_selector(|| "chart-tab".into())
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(page(app, key, chart, cx))
        .into_any_element()
}

/// The page, or what stands in its place.
fn page(app: &AppState, key: &str, chart: &Chart, cx: &mut Context<AppState>) -> AnyElement {
    if let Some(reason) = &chart.failed {
        return failed(key, chart, reason.clone(), cx);
    }
    let bundle = app.web_panels.bundle(PLOTLY_APP);
    match &bundle {
        BundleState::Ready { .. } => {}
        BundleState::Unavailable { reason } => {
            let text = format!("The chart library is not available. {reason}");
            return failed(key, chart, text, cx);
        }
        BundleState::Unknown | BundleState::Fetching { .. } => {
            return web::loading(
                bundle
                    .unavailable("the chart library")
                    .unwrap_or_else(|| "Loading the chart library\u{2026}".into()),
                web::fetched(&bundle),
                bundle.fetching_file().map(str::to_string),
                "downloading the chart library",
            );
        }
    }
    if !web_view::SUPPORTED {
        let view = cx.entity();
        let key = key.to_string();
        let show = handler(&view, move |this, _, cx| this.show_chart_outside(&key, cx));
        return div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(mono(
                "The chart opens in your browser on this platform.",
                theme::text_faint(),
            ))
            .child(ghost_button(
                "chart-outside",
                Some(IconName::ExternalLink),
                "Open the page again",
                move |_, window, cx| show(window, cx),
            ))
            .into_any_element();
    }
    let ready = chart.session.as_ref().is_some_and(|session| session.ready);
    ready
        .then(|| web_view::element(key))
        .flatten()
        .unwrap_or_else(|| web::loading("Starting\u{2026}", None, None, "starting the browser"))
}

/// Why there is no chart, and the text that the notebook has for it.
fn failed(key: &str, chart: &Chart, reason: String, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let of = key.to_string();
    let retry = handler(&view, move |this, _, cx| this.retry_chart(&of, cx));
    let facts = chart.figure.facts();
    div()
        .id("chart-failed")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .child(mono(reason, theme::danger()).max_w_full())
        .child(div().flex().child(ghost_button(
            "chart-again",
            Some(IconName::RefreshCw),
            "Try again",
            move |_, window, cx| retry(window, cx),
        )))
        .child(mono(facts.clone(), theme::text_faint()))
        .children(chart.plain.clone().map(|plain| {
            let id = "chart-plain".to_string();
            output::text_block(id, name(&chart.figure), facts, plain, theme::text())
        }))
        .into_any_element()
}
