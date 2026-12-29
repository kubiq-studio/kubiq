//! The Control screen: the window's dashboard across every project it holds open.
//!
//! It answers three questions: what runs now and whether anything needs the user, how to start
//! work, and what the agents have spent. The header carries the live summary and the two ways to
//! start work — New Mission and New Agent. Under it a strip holds two pages: **Overview**
//! ([`overview`]) and **Token usage** ([`tokens`]).
//!
//! **It answers whether or not a project is open.** The host is one process behind every window,
//! so its memory, its uptime and its token history are facts about the application rather than
//! about a folder.
//!
//! The host figures come from [`crate::state::stats::StatsState`], which the window refreshes on a
//! timer while this screen is up — see `AppState::poll_stats`. The agents come from the window's
//! open projects, which are pushed.

pub(crate) mod kubiq_agent;
mod overview;
mod overview_side;
mod tokens;

pub(crate) use overview_side::stop_confirm;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::IconName;

use crate::app::AppState;
use crate::state::stats::StatsTab;
use crate::theme;
use crate::ui::indexed;
use crate::ui::kit::panel::tab_strip;
use crate::ui::kit::{
    ButtonStyle, KUBIQ_AGENT_ICON, Tab, key_tooltip, mono, primary_button, secondary_button,
    text_button,
};

/// What a figure reads as before the first answer has arrived. An em dash rather than a zero: the
/// host has not said, and a host that has not said is not a host using nothing.
pub(crate) const UNKNOWN: &str = "\u{2014}";

/// The New Agent shortcut on this platform, for the button's tooltip.
pub(crate) const NEW_AGENT_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-shift-n"
} else {
    "ctrl-shift-n"
};

/// The New Mission shortcut on this platform, for the button's tooltip.
pub(crate) const NEW_MISSION_KEYS: &str = if cfg!(target_os = "macos") {
    "cmd-shift-m"
} else {
    "ctrl-shift-m"
};

pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let tab = app.stats.tab;
    let active = StatsTab::all()
        .iter()
        .position(|candidate| *candidate == tab)
        .unwrap_or(0);

    let tabs: Vec<Tab> = StatsTab::all()
        .iter()
        .map(|tab| Tab::new(tab.label()))
        .collect();

    let page = match tab {
        StatsTab::Overview => page(overview::render(app, window, cx)),
        StatsTab::Tokens => page(tokens::render(app, cx)),
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::app_bg())
        .child(header(app, cx))
        .child(tab_strip(
            "stats-tabs",
            tabs,
            active,
            indexed(&view, |this, index, _, cx| {
                let tab = StatsTab::all()
                    .get(index)
                    .copied()
                    .unwrap_or(StatsTab::Overview);
                this.set_stats_tab(tab, cx);
            }),
            None,
            Some(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        mono(tab.note(), theme::text_faint())
                            .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta)),
                    )
                    .child(text_button(
                        "control-kubiq-agent",
                        ButtonStyle::Ghost,
                        Some(KUBIQ_AGENT_ICON.into()),
                        "Kubiq agent",
                        cx.listener(|this, _, _, cx| this.show_kubiq_agent(cx)),
                    ))
                    .into_any_element(),
            ),
        ))
        .child(page)
        .into_any_element()
}

/// A page that scrolls in a centred column.
fn page(body: AnyElement) -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id("stats-page")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(
                div()
                    .w_full()
                    .max_w(px(1280.))
                    .mx_auto()
                    .p_6()
                    .flex()
                    .flex_col()
                    .gap_6()
                    .child(body),
            ),
    )
    .into_any_element()
}

/// The title, the pulse line under it, and the two ways to start work. New Agent is the one
/// primary button on the screen; New Mission is secondary.
fn header(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let census = overview::census(app, cx);

    let mut pulse = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
        .text_color(theme::text_muted())
        .child(strong(census.working.to_string()))
        .child("working \u{b7}")
        .child(strong(census.live.to_string()))
        .child(format!(
            "live across {} {} \u{b7}",
            census.projects,
            plural(census.projects, "project", "projects")
        ));
    pulse = match census.needs {
        0 => pulse.child("nothing needs you"),
        n => pulse.child(
            div()
                .text_color(theme::warning())
                .child(format!("{n} {} you", plural(n, "needs", "need"))),
        ),
    };

    let new_mission = {
        let view = view.clone();
        secondary_button(
            "control-new-mission",
            None,
            "New Mission",
            move |_, window, cx| {
                view.update(cx, |this, cx| this.open_new_mission(window, cx));
            },
        )
        .h(px(32.))
        .tooltip(key_tooltip("Start a new mission", NEW_MISSION_KEYS))
    };
    let new_agent = {
        let view = view.clone();
        primary_button(
            "control-new-agent",
            Some(IconName::Plus),
            "New Agent",
            move |_, window, cx| {
                view.update(cx, |this, cx| this.open_new_agent_direct(window, cx));
            },
        )
        .h(px(32.))
        .tooltip(key_tooltip("Start a new agent", NEW_AGENT_KEYS))
    };

    div()
        .flex_none()
        .px_6()
        .pt_6()
        .pb_4()
        .flex()
        .flex_wrap()
        .items_end()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(theme::font(theme::Family::Chrome, theme::Role::Title) * 1.5)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::text_strong())
                        .child("Dashboard"),
                )
                .child(pulse),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(new_mission)
                .child(new_agent),
        )
        .into_any_element()
}

fn strong(text: String) -> impl IntoElement {
    div()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .child(SharedString::from(text))
}

/// The singular or the plural, by count.
pub(crate) fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    match n {
        1 => one,
        _ => many,
    }
}

/// A count the host has answered with, or the em dash for one it has not.
pub(crate) fn count(value: Option<usize>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| UNKNOWN.to_string())
}

/// A byte count as a human reads one. Decimal units, because that is what a process monitor shows
/// and this figure is read beside one.
pub(crate) fn humanise(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "kB")];
    for (scale, unit) in UNITS {
        if bytes >= scale {
            let whole = bytes / scale;
            // One decimal below ten, where the difference between 1.2 and 1.9 is the whole story;
            // none above it, where it is noise.
            return match whole < 10 {
                true => format!("{:.1} {unit}", bytes as f64 / scale as f64),
                false => format!("{whole} {unit}"),
            };
        }
    }
    format!("{bytes} B")
}

/// How long the coordinator has been up, at the coarsest scale that still says something: hours
/// and minutes once there is an hour, minutes and seconds before that.
pub(crate) fn uptime(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    match hours > 0 {
        true => format!("{hours}h {minutes:02}m"),
        false => format!("{minutes:02}m {seconds:02}s"),
    }
}
