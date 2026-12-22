//! The answer half of a request tab: the status line, and the Body, Headers, Sent and History
//! subtabs. A history entry is drawn in the same place, under a line that says so.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, ImageSource, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, px, relative, uniform_list,
};
use gpui_component::IconName;
use gpui_component::input::Editor;
use kubiq_proto::api::{Exchange, HistoryOutcome, HistoryRow, Pair, ResponseView, SendFailure};

use super::tables::row;
use super::{method_mark, quiet};
use crate::app::AppState;
use crate::state::api::body::{BodyKind, BodyView, size_label, time_label};
use crate::state::api::json::{JsonKind, JsonTree};
use crate::state::api::tab::{Answer, ApiTab, Outcome};
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    Disclosure, Status, Tab, choice_group, elided, ghost_button, ghost_button_if, loading,
    row_height, state_chip, status_line, tab_strip, tree_line,
};
use crate::ui::viewer::note;

/// The colour of a status class.
fn status_tint(status: u16) -> gpui::Rgba {
    match status {
        200..300 => theme::success(),
        300..400 => theme::info(),
        400..500 => theme::warning(),
        500.. => theme::danger(),
        _ => theme::text_muted(),
    }
}

/// The body's size. That of a cut body is the least it can be.
fn size_text(response: &ResponseView) -> String {
    match response.truncated {
        true => format!("more than {}", size_label(response.size)),
        false => size_label(response.size),
    }
}

/// The lower half of a request tab.
pub(super) fn area(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let k = key.to_string();
    let on_screen = tab.on_screen();
    let tabs = Answer::ALL
        .into_iter()
        .map(|answer| {
            let count = match answer {
                Answer::Headers => {
                    on_screen.map_or(0, |(exchange, _)| exchange.response.headers.len())
                }
                Answer::History => tab.history.as_ref().map_or(0, |rows| rows.len()),
                _ => 0,
            };
            Tab::new(match count {
                0 => answer.label().to_string(),
                n => format!("{} {n}", answer.label()),
            })
        })
        .collect();
    let active = Answer::ALL
        .iter()
        .position(|answer| *answer == tab.answer)
        .unwrap_or(0);
    let strip = tab_strip(
        "api-answers",
        tabs,
        active,
        move |index, _, cx| {
            if let Some(answer) = Answer::ALL.get(index).copied() {
                view.update(cx, |this, cx| this.show_api_answer(&k, answer, cx));
            }
        },
        None,
        None,
    );
    let content = match (tab.answer, on_screen) {
        (Answer::History, _) => history(tab, key, cx),
        (_, None) => waiting(tab, key, cx),
        (Answer::Body, Some((_, body))) => body_view(tab, body, key, cx),
        (Answer::Headers, Some((exchange, _))) => scroll(pairs(&exchange.response.headers)),
        (Answer::Sent, Some((exchange, _))) => sent(exchange),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .border_t_1()
        .border_color(theme::border())
        .child(strip)
        .children(viewing_line(tab, key, cx))
        .children(
            on_screen
                .filter(|_| tab.answer != Answer::History)
                .map(|(exchange, _)| summary(tab, exchange, key, cx)),
        )
        .child(content)
        .into_any_element()
}

fn scroll(content: impl IntoElement) -> AnyElement {
    div()
        .id("api-answer")
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .py_1()
        .child(content)
        .into_any_element()
}

/// Says that an old exchange is on screen, and goes back to the last answer.
fn viewing_line(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> Option<AnyElement> {
    tab.viewing.as_ref()?;
    let k = key.to_string();
    Some(
        row()
            .child(
                div()
                    .flex_1()
                    .child(quiet("From the history. Secret values are masked.")),
            )
            .child(ghost_button(
                "api-history-close",
                None,
                "Back to the last answer",
                cx.listener(move |this, _, _, cx| this.view_api_history(&k, None, cx)),
            ))
            .into_any_element(),
    )
}

/// The status, the time, the size and what can be done with the answer.
fn summary(tab: &ApiTab, exchange: &Exchange, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let response = &exchange.response;
    let mut line = row()
        .child(state_chip(
            format!("{} {}", response.status, response.status_text)
                .trim()
                .to_string(),
            status_tint(response.status),
            1.0,
        ))
        .child(quiet(time_label(response.elapsed_ms)))
        .child(quiet(size_text(response)));
    if !response.redirects.is_empty() {
        line = line.child(quiet(match response.redirects.len() {
            1 => "1 redirect".to_string(),
            n => format!("{n} redirects"),
        }));
    }
    line = line.child(div().flex_1());
    if tab.viewing.is_none() {
        let k = key.to_string();
        line = line.child(ghost_button_if(
            "api-save-example",
            None,
            "Save as example",
            tab.example_response().is_some(),
            "This body is not text, or it is not complete.",
            cx.listener(move |this, _, window, cx| this.ask_save_api_example(&k, window, cx)),
        ));
    }
    let k = key.to_string();
    line.child(ghost_button(
        "api-copy-body",
        Some(IconName::Copy),
        "Copy",
        cx.listener(move |this, _, _, cx| this.copy_api_body(&k, cx)),
    ))
    .into_any_element()
}

/// The area with no answer on screen: nothing sent, a send that runs, or a failure.
fn waiting(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    if let Some(viewing) = &tab.viewing {
        return match &viewing.result {
            Some(Err(reason)) => div()
                .p_3()
                .child(status_line(Status::Error, reason))
                .into_any_element(),
            _ => div()
                .p_3()
                .child(loading("api-history-loading", Some("Loading\u{2026}")))
                .into_any_element(),
        };
    }
    if tab.running.is_some() {
        return div()
            .p_3()
            .child(loading("api-sending", Some("Sending\u{2026}")))
            .into_any_element();
    }
    let Some(Outcome::Failed { failure, .. }) = &tab.outcome else {
        return note("Send the request to see its answer.", theme::text_faint());
    };
    let (status, text, again) = match failure {
        SendFailure::Unresolved(names) => (
            Status::Error,
            format!(
                "Not sent. These variables have no value: {}.",
                names.join(", ")
            ),
            false,
        ),
        SendFailure::NeedsOrigin { origin, .. } => (
            Status::Warning,
            format!("Not sent. A secret goes to {origin} only after your yes."),
            true,
        ),
        SendFailure::NeedsConfirm { method, .. } => (
            Status::Warning,
            format!("Not sent. {method} on a protected environment needs your yes."),
            true,
        ),
        SendFailure::Cancelled => (Status::Warning, "Cancelled.".to_string(), false),
        SendFailure::Failed(reason) => (Status::Error, reason.clone(), false),
    };
    let mut out = div()
        .flex()
        .flex_col()
        .items_start()
        .gap_2()
        .p_3()
        .child(status_line(status, &text));
    if again {
        let k = key.to_string();
        out = out.child(ghost_button(
            "api-ask-again",
            None,
            "Ask again",
            cx.listener(move |this, _, _, cx| this.ask_api_failure(&k, cx)),
        ));
    }
    out.into_any_element()
}

fn body_view(tab: &ApiTab, body: &BodyView, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let mut out = div().flex().flex_col().flex_1().min_h(px(0.));
    if body.cut {
        out = out.child(row().child(quiet("The body is long. Only its first part is shown.")));
    }
    match &body.kind {
        BodyKind::Empty => note("The body is empty.", theme::text_faint()),
        BodyKind::Binary => {
            let size = tab
                .on_screen()
                .map_or_else(String::new, |(exchange, _)| size_text(&exchange.response));
            note(format!("Binary content, {size}."), theme::text_faint())
        }
        BodyKind::Image(image) => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .p_2()
            .child(
                img(ImageSource::Image(image.clone()))
                    .max_w(relative(1.))
                    .max_h(relative(1.))
                    .object_fit(gpui::ObjectFit::Contain),
            )
            .into_any_element(),
        BodyKind::Text => out.child(raw(tab)).into_any_element(),
        BodyKind::Json(tree) => {
            let view = cx.entity();
            let k = key.to_string();
            let switch = choice_group(
                "api-body-view",
                &[("Tree", None), ("Raw", None)],
                usize::from(tab.raw),
                true,
                move |index, _, cx| {
                    view.update(cx, |this, cx| this.show_api_raw(&k, index == 1, cx));
                },
            );
            out.child(row().child(switch))
                .child(match tab.raw {
                    true => raw(tab),
                    false => json(tab, tree, key, cx),
                })
                .into_any_element()
        }
    }
}

fn raw(tab: &ApiTab) -> AnyElement {
    let Some(widgets) = &tab.widgets else {
        return div().flex_1().into_any_element();
    };
    div()
        .flex_1()
        .min_h(px(0.))
        .child(
            Editor::new(&widgets.raw)
                .readonly(true)
                .h(relative(1.))
                .p_0()
                .border_0()
                .text_size(theme::font(Family::Content, Role::Body)),
        )
        .into_any_element()
}

/// The JSON body as a tree. Only the rows on screen are built.
fn json(tab: &ApiTab, tree: &Arc<JsonTree>, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let rows = Arc::new(tree.rows(&tab.shut));
    let (tree, shut, selected) = (tree.clone(), tab.shut.clone(), tab.json_selected);
    let (view, key) = (cx.entity(), key.to_string());
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    uniform_list("api-json", rows.len(), move |range, _: &mut Window, _| {
        range
            .filter_map(|ix| {
                let at = *rows.get(ix)?;
                Some(json_line(
                    &tree,
                    at,
                    !shut.contains(&at),
                    selected == Some(at),
                    font,
                    &view,
                    &key,
                ))
            })
            .collect::<Vec<AnyElement>>()
    })
    .flex_1()
    .min_h(px(0.))
    .into_any_element()
}

fn json_line(
    tree: &JsonTree,
    at: usize,
    open: bool,
    selected: bool,
    font: f32,
    view: &gpui::Entity<AppState>,
    key: &str,
) -> AnyElement {
    let node = &tree.nodes[at];
    let folds = matches!(node.kind, JsonKind::Object | JsonKind::Array) && node.count > 0;
    let click = |folds: bool| {
        let (view, key) = (view.clone(), key.to_string());
        move |_: &ClickEvent, _: &mut Window, cx: &mut gpui::App| {
            view.update(cx, |this, cx| this.click_api_json(&key, at, folds, cx));
        }
    };
    let disclosure = match folds {
        true => Disclosure::twisty(("api-json-twisty", at), open, click(true)),
        false => Disclosure::Gap,
    };
    let tint = match node.kind {
        JsonKind::Object | JsonKind::Array => theme::text_faint(),
        JsonKind::Text => theme::success(),
        JsonKind::Number => theme::info(),
        JsonKind::Word => theme::warning(),
    };
    let size = px(font);
    let mut name = div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .gap_2()
        .font_family(theme::MONO_FONT)
        .text_size(size);
    if let Some(label) = tree.label(at) {
        name = name.child(
            div()
                .flex_none()
                .text_color(theme::text())
                .child(format!("{label}:")),
        );
    }
    let name = name.child(div().flex_1().min_w(px(0.)).child(elided(
        ("api-json-value", at),
        tree.preview(at),
        tint,
        size,
    )));
    tree_line(
        ("api-json-row", at),
        node.depth,
        selected,
        font,
        disclosure,
        div().into_any_element(),
        name,
    )
    .on_click(click(folds))
    .into_any_element()
}

/// Names and values, one to a line.
fn pairs(list: &[Pair]) -> AnyElement {
    let size = theme::font(Family::Content, Role::Dense);
    if list.is_empty() {
        return row().child(quiet("No headers.")).into_any_element();
    }
    div()
        .flex()
        .flex_col()
        .children(list.iter().map(|pair| {
            div()
                .flex()
                .px_3()
                .py_0p5()
                .gap_3()
                .font_family(theme::MONO_FONT)
                .text_size(size)
                .child(
                    div()
                        .flex_none()
                        .w(px(theme::scaled(200.0)))
                        .text_color(theme::text_muted())
                        .child(pair.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_color(theme::text())
                        .child(pair.value.clone()),
                )
        }))
        .into_any_element()
}

/// The request as it left.
fn sent(exchange: &Exchange) -> AnyElement {
    let sent = &exchange.sent;
    let mono = |text: String| {
        div()
            .px_3()
            .py_1()
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, Role::Dense))
            .text_color(theme::text())
            .child(text)
    };
    let mut out = div()
        .flex()
        .flex_col()
        .child(mono(format!("{} {}", sent.method, sent.url)))
        .children(
            exchange
                .response
                .redirects
                .iter()
                .map(|url| mono(format!("\u{2192} {url}")).text_color(theme::text_muted())),
        )
        .child(pairs(&sent.headers));
    if !sent.body.is_empty() {
        out = out.child(mono(sent.body.clone()).pt_2());
    }
    scroll(out)
}

fn history(tab: &ApiTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let Some(rows) = &tab.history else {
        return div()
            .flex_1()
            .p_3()
            .child(loading("api-history-list", Some("Loading\u{2026}")))
            .into_any_element();
    };
    if rows.is_empty() {
        return note("No sends yet.", theme::text_faint());
    }
    let k = key.to_string();
    let head = row()
        .child(div().flex_1().child(quiet("Kept on this machine, masked.")))
        .child(ghost_button(
            "api-history-clear",
            None,
            "Clear history",
            cx.listener(move |this, _, _, cx| this.clear_api_history(&k, cx)),
        ));
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(head)
        .child(scroll(div().flex().flex_col().children(
            rows.iter().map(|held| history_row(tab, held, key, cx)),
        )))
        .into_any_element()
}

fn history_row(
    tab: &ApiTab,
    held: &HistoryRow,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = held.id;
    let k = key.to_string();
    let selected = tab.viewing.as_ref().is_some_and(|view| view.id == id);
    let (word, tint, time) = match &held.outcome {
        HistoryOutcome::Answered { status, elapsed_ms } => (
            status.to_string(),
            status_tint(*status),
            time_label(*elapsed_ms),
        ),
        HistoryOutcome::Failed(_) => ("Failed".to_string(), theme::danger(), String::new()),
    };
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let mut line = div()
        .id(crate::ui::eid("api-history", id))
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .h(px(row_height(font)))
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()));
    if selected {
        line = line.bg(theme::accent_soft());
    }
    line.child(quiet(crate::state::store::human_time(held.at / 1000)))
        .child(
            div()
                .flex_none()
                .w(px(theme::scaled(52.0)))
                .font_family(theme::MONO_FONT)
                .text_size(px(font))
                .text_color(tint)
                .child(word),
        )
        .child(method_mark(&held.method).w(px(theme::scaled(48.0))))
        .child(div().flex_1().min_w(px(0.)).child(elided(
            crate::ui::eid("api-history-url", id),
            held.url.clone(),
            theme::text(),
            px(font),
        )))
        .children(held.example.clone().map(quiet))
        .children(held.environment.clone().map(quiet))
        .child(quiet(time))
        .on_click(cx.listener(move |this, _, _, cx| this.view_api_history(&k, Some(id), cx)))
        .into_any_element()
}
