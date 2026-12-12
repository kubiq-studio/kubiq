//! The Token usage page: totals, tokens per day by project, by model, and the top agents.
//!
//! The sums come from [`crate::state::token_usage`]. This file only draws them. A reading that
//! has not arrived draws em dashes. A history with no rows draws one empty panel.

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Rgba,
    SharedString, StatefulInteractiveElement, Styled, div, px, relative,
};

use kubiq_proto::ids::ProjectId;

use crate::app::AppState;
use crate::state::stats::TokenRange;
use crate::state::token_usage::{
    self, Day, TopRow, Usage, aggregate, axis, compact, mix, show_x_label, x_label,
};
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_panel;
use crate::ui::indexed;
use crate::ui::kit::{choice_group, mono};
use crate::ui::project_face::project_face;
use crate::ui::stats::UNKNOWN;

/// The height of the chart's plot area.
const CHART_HEIGHT: f32 = 220.;
/// The width of the by-model column.
const SIDE_WIDTH: f32 = 340.;

pub(crate) fn render(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let range = app.stats.range;
    let view = cx.entity();
    let days = range.days();

    let usage = app
        .stats
        .host
        .as_ref()
        .map(|host| aggregate(&host.history, days));
    let empty = app
        .stats
        .host
        .as_ref()
        .is_some_and(|host| host.history.is_empty());

    let start = usage
        .as_ref()
        .and_then(|usage| usage.days.first())
        .map(|day| day.date.format("%b %-d").to_string());
    let note = match start {
        Some(start) => format!("Last {days} days \u{b7} {start} \u{2013} today"),
        None => format!("Last {days} days"),
    };
    let selected = TokenRange::all()
        .iter()
        .position(|candidate| *candidate == range)
        .unwrap_or(0);
    let options: Vec<(&str, Option<&str>)> = TokenRange::all()
        .iter()
        .map(|range| (range.label(), None))
        .collect();

    let top_bar = div()
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(SharedString::from(note)),
        )
        .child(choice_group(
            "tokens-range",
            &options,
            selected,
            true,
            indexed(&view, |this, index, _, cx| {
                let range = TokenRange::all()
                    .get(index)
                    .copied()
                    .unwrap_or(TokenRange::Fortnight);
                this.set_token_range(range, cx);
            }),
        ));

    let mut page = div().flex().flex_col().gap_6().child(top_bar);
    page = page.child(tiles(usage.as_ref(), days));

    if empty {
        page = page.child(section(
            "Token usage",
            None,
            div().h(px(140.)).flex().child(empty_panel(
                "No harness has reported spend yet. Claude Code and ACP endpoints that state \
                     token counts write the rows. Codex does not.",
            )),
        ));
        return page.into_any_element();
    }
    let Some(usage) = usage else {
        return page
            .child(section(
                "Token usage",
                None,
                div()
                    .h(px(140.))
                    .flex()
                    .child(empty_panel("Waiting for the host's first reading.")),
            ))
            .into_any_element();
    };

    page.child(
        div()
            .flex()
            .gap_6()
            .items_start()
            .child(div().flex_1().min_w(px(0.)).child(chart(&usage, cx)))
            .child(div().w(px(SIDE_WIDTH)).flex_none().child(models(&usage))),
    )
    .child(top_table(&usage, cx))
    .into_any_element()
}

/// A bordered surface with a 40px header: the title, then the right-side meta.
fn section(title: &str, meta: Option<AnyElement>, body: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .rounded_md()
        .child(
            div()
                .h(px(40.))
                .flex_none()
                .px_4()
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_strong())
                        .child(SharedString::from(title.to_string())),
                )
                .children(meta),
        )
        .child(body)
        .into_any_element()
}

fn meta_text(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(text.into())
        .into_any_element()
}

// --- Tiles -------------------------------------------------------------------------------------

fn tiles(usage: Option<&Usage>, days: usize) -> AnyElement {
    let mut strip = div()
        .flex()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .rounded_md();
    let all = match usage {
        Some(usage) => tile_set(usage, days),
        None => ["Tokens", "Today", "Mix", "Activity"]
            .iter()
            .map(|label| Tile::new(label, UNKNOWN.to_string(), "Waiting for the host.", None))
            .collect(),
    };
    for (index, tile) in all.into_iter().enumerate() {
        strip = strip.child(tile.draw(index));
    }
    strip.into_any_element()
}

struct Tile {
    label: &'static str,
    value: String,
    support: String,
    /// The colour of the support line. Muted when `None`.
    tone: Option<Rgba>,
}

impl Tile {
    fn new(label: &'static str, value: String, support: &str, tone: Option<Rgba>) -> Self {
        Self {
            label,
            value,
            support: support.to_string(),
            tone,
        }
    }

    fn draw(self, index: usize) -> AnyElement {
        div()
            .flex_1()
            .min_w(px(0.))
            .p_4()
            .flex()
            .flex_col()
            .gap_1()
            .when_index(index)
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Micro))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_faint())
                    .child(SharedString::from(self.label.to_uppercase())),
            )
            .child(
                div()
                    .font_family(theme::MONO_FONT)
                    .text_size(px(28.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text_strong())
                    .child(SharedString::from(self.value)),
            )
            .child(
                div()
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(self.tone.unwrap_or_else(theme::text_muted))
                    .child(SharedString::from(self.support)),
            )
            .into_any_element()
    }
}

/// A hairline between tiles: every tile but the first has a left border.
trait WhenIndex: Styled + Sized {
    fn when_index(self, index: usize) -> Self {
        if index > 0 {
            self.border_l_1().border_color(theme::border())
        } else {
            self
        }
    }
}

impl WhenIndex for gpui::Div {}

fn tile_set(usage: &Usage, days: usize) -> Vec<Tile> {
    let (delta, tone) = match usage.delta_percent() {
        Some(0) => ("same as the previous period".to_string(), None),
        Some(percent) if percent > 0 => (
            format!("\u{25b2} {percent}% vs previous {days} days"),
            Some(theme::warning()),
        ),
        Some(percent) => (
            format!("\u{25bc} {}% vs previous {days} days", -percent),
            Some(theme::success()),
        ),
        None => (format!("no usage in the previous {days} days"), None),
    };
    let average = usage.daily_average();
    let today = match usage.today_vs_average() {
        Some(0) => format!("same as the daily average ({})", compact(average)),
        Some(percent) if percent > 0 => {
            format!("{percent}% above the daily average ({})", compact(average))
        }
        Some(percent) => format!(
            "{}% below the daily average ({})",
            -percent,
            compact(average)
        ),
        None => "no daily average yet".to_string(),
    };
    let (input, output, other) = mix(usage);
    vec![
        Tile {
            label: "Tokens",
            value: compact(usage.total),
            support: delta,
            tone,
        },
        Tile::new("Today", compact(usage.today), &today, None),
        Tile::new(
            "Mix",
            format!("{input}%"),
            &format!("input \u{b7} {output}% output \u{b7} {other}% cache and other"),
            None,
        ),
        Tile::new(
            "Activity",
            compact(usage.msgs_in + usage.msgs_out),
            &format!(
                "messages \u{b7} {} in, {} out, {} tool calls",
                compact(usage.msgs_in),
                compact(usage.msgs_out),
                compact(usage.tool_calls)
            ),
            None,
        ),
    ]
}

// --- Projects ----------------------------------------------------------------------------------

/// A project's name and colour. An empty or unknown project reads "No project" in faint text.
fn project_look(project: &str, cx: &Context<AppState>) -> (SharedString, Rgba) {
    project
        .parse::<ProjectId>()
        .ok()
        .and_then(|id| project_face(id, cx))
        .map(|face| (face.name, face.tint))
        .unwrap_or_else(|| (SharedString::from("No project"), theme::text_faint()))
}

fn swatch(colour: Rgba) -> gpui::Div {
    div().size(px(8.)).flex_none().rounded_sm().bg(colour)
}

// --- Chart -------------------------------------------------------------------------------------

fn chart(usage: &Usage, cx: &mut Context<AppState>) -> AnyElement {
    let max = usage.days.iter().map(|day| day.total).max().unwrap_or(0);
    let (step, top) = axis(max);
    let rows = (top / step) as usize;
    let count = usage.days.len();

    let legend = div()
        .flex()
        .items_center()
        .gap_3()
        .children(usage.projects.iter().take(6).map(|project| {
            let (name, tint) = project_look(project, cx);
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(swatch(tint))
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_muted())
                        .child(name),
                )
        }))
        .into_any_element();

    // The y axis: one label per gridline, from the bottom.
    let mut axis_labels = div().relative().w(px(44.)).h(px(CHART_HEIGHT)).flex_none();
    let mut grid = div().absolute().inset_0();
    for k in 0..=rows {
        let at = relative(k as f32 / rows as f32);
        axis_labels = axis_labels.child(
            div()
                .absolute()
                .right(px(8.))
                .bottom(at)
                .mb(px(-6.))
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Chrome, Role::Micro))
                .text_color(theme::text_faint())
                .child(SharedString::from(if k == 0 {
                    "0".to_string()
                } else {
                    compact(k as u64 * step)
                })),
        );
        grid = grid.child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(at)
                .h(px(1.))
                .bg(theme::border()),
        );
    }

    let mut columns = div().absolute().inset_0().flex().items_end();
    for (index, day) in usage.days.iter().enumerate() {
        columns = columns.child(day_column(index, day, top, cx));
    }

    let mut labels = div().flex().pl(px(44.)).pt_1();
    for (index, day) in usage.days.iter().enumerate() {
        let text = if show_x_label(index, count) {
            x_label(day.date, index, count)
        } else {
            String::new()
        };
        labels = labels.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .justify_center()
                .text_size(theme::font(Family::Chrome, Role::Micro))
                .text_color(theme::text_faint())
                .child(div().whitespace_nowrap().child(SharedString::from(text))),
        );
    }

    section(
        "Tokens per day, by project",
        Some(legend),
        div()
            .p_4()
            .child(
                div().flex().child(axis_labels).child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(CHART_HEIGHT))
                        .child(grid)
                        .child(columns),
                ),
            )
            .child(labels),
    )
}

/// One day: a full-height hover target holding the stacked segments, largest at the bottom.
fn day_column(index: usize, day: &Day, top: u64, cx: &mut Context<AppState>) -> AnyElement {
    let mut tip = format!(
        "{}\n{} tokens",
        day.date.format("%a %b %-d"),
        compact(day.total)
    );
    let mut stack = div()
        .w_full()
        .h(relative(day.total as f32 / top.max(1) as f32))
        .flex()
        .flex_col();
    // Top to bottom: the smallest first, so the largest ends at the bottom.
    for (position, (project, tokens)) in day.by_project.iter().rev().enumerate() {
        let (name, tint) = project_look(project, cx);
        tip.push_str(&format!("\n{name}: {}", compact(*tokens)));
        let segment = div()
            .w_full()
            .h(relative(*tokens as f32 / day.total.max(1) as f32))
            .bg(tint);
        stack = stack.child(if position == 0 {
            segment
        } else {
            segment.border_t_2().border_color(theme::surface())
        });
    }
    let tip = SharedString::from(tip);
    div()
        .id(("tokens-day", index))
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .px(px(3.))
        .flex()
        .flex_col()
        .justify_end()
        .hover(|style| style.bg(theme::hover()))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .child(stack)
        .into_any_element()
}

// --- By model ----------------------------------------------------------------------------------

fn models(usage: &Usage) -> AnyElement {
    let largest = usage.models.first().map(|(_, tokens)| *tokens).unwrap_or(0);
    let body = div().p_4().flex().flex_col().gap_3().children(
        usage
            .models
            .iter()
            .take(8)
            .enumerate()
            .map(|(index, (model, tokens))| {
                let name = if model.is_empty() { UNKNOWN } else { model };
                div()
                    .id(("tokens-model", index))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .min_w(px(0.))
                                    .truncate()
                                    .text_size(theme::font(Family::Chrome, Role::Label))
                                    .text_color(theme::text())
                                    .child(SharedString::from(name.to_string())),
                            )
                            .child(
                                mono(
                                    format!(
                                        "{} \u{b7} {}%",
                                        compact(*tokens),
                                        usage.share(*tokens)
                                    ),
                                    theme::text_muted(),
                                )
                                .text_size(theme::font(Family::Chrome, Role::Meta))
                                .flex_none(),
                            ),
                    )
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_sm()
                            .bg(theme::hover())
                            .child(
                                div()
                                    .h_full()
                                    .rounded_sm()
                                    .bg(theme::accent())
                                    .w(relative(*tokens as f32 / largest.max(1) as f32)),
                            ),
                    )
            }),
    );
    section("By model", None, body)
}

// --- Top agents --------------------------------------------------------------------------------

/// Column widths: agent, project, model, input, output, cache and other, total.
const WIDTHS: [f32; 7] = [180., 200., 170., 90., 90., 110., 100.];

fn top_table(usage: &Usage, cx: &mut Context<AppState>) -> AnyElement {
    let header = table_row(
        [
            "Agent",
            "Project",
            "Model",
            "Input",
            "Output",
            "Cache & other",
            "Total",
        ]
        .map(|label| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Micro))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_faint())
                .child(SharedString::from(label.to_uppercase()))
                .into_any_element()
        }),
        true,
    );
    let mut rows = div()
        .flex()
        .flex_col()
        .min_w(px(WIDTHS.iter().sum::<f32>()))
        .child(header);
    for row in &usage.top {
        rows = rows.child(top_row(row, cx));
    }
    section(
        "Top agents",
        Some(meta_text(format!("top {}", token_usage::TOP_ROWS))),
        div().id("tokens-top").overflow_x_scroll().child(rows),
    )
}

fn top_row(row: &TopRow, cx: &mut Context<AppState>) -> AnyElement {
    let agent = if row.subagent.is_empty() {
        row.harness.clone()
    } else {
        format!("{} \u{b7} {}", row.harness, row.subagent)
    };
    let (name, tint) = project_look(&row.project, cx);
    let text = |value: String| {
        div()
            .truncate()
            .text_size(theme::font(Family::Chrome, Role::Label))
            .text_color(theme::text())
            .child(SharedString::from(value))
            .into_any_element()
    };
    let number = |value: u64, strong: bool| {
        let cell = mono(compact(value), theme::text_muted())
            .text_size(theme::font(Family::Chrome, Role::Label));
        if strong {
            cell.text_color(theme::text_strong())
                .font_weight(FontWeight::SEMIBOLD)
        } else {
            cell
        }
        .into_any_element()
    };
    let model = if row.model.is_empty() {
        UNKNOWN.to_string()
    } else {
        row.model.clone()
    };
    table_row(
        [
            text(agent),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(swatch(tint))
                .child(
                    div()
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Label))
                        .text_color(if row.project.is_empty() {
                            theme::text_faint()
                        } else {
                            theme::text()
                        })
                        .child(name),
                )
                .into_any_element(),
            text(model),
            number(row.input, false),
            number(row.output, false),
            number(row.other, false),
            number(row.total, true),
        ],
        false,
    )
}

/// One row of fixed-width cells. The last four are numbers, so they sit at the right.
fn table_row(cells: [AnyElement; 7], head: bool) -> AnyElement {
    let mut row = div()
        .flex()
        .items_center()
        .h(px(if head { 32. } else { 36. }))
        .px_4()
        .gap_3();
    if !head {
        row = row.border_t_1().border_color(theme::border());
    }
    for (index, cell) in cells.into_iter().enumerate() {
        let mut slot = div().w(px(WIDTHS[index])).flex_none().min_w(px(0.)).flex();
        if index >= 3 {
            slot = slot.justify_end();
        }
        row = row.child(slot.child(cell));
    }
    row.into_any_element()
}
