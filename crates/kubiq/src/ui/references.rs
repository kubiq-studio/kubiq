//! The References panel: every occurrence of one name across the project, grouped by file.
//!
//! The query is `AppState::references`, filled by the nav family's `ReferencesBatch` replies as
//! they stream in (`app/code_nav.rs`). The header names the symbol and counts each role. The three
//! filters — Definitions, References, Text matches — hide rows. Text matches are off by default,
//! and turning them on asks the host again with `text_matches`. A row is drawn the way a search
//! hit is (`ui/search.rs`), and a click goes to it through `AppState::navigate`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Focusable, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, StyledText, Window, div, px,
};
use gpui_component::input::Input;
use kubiq_proto::nav::NavRole;

use crate::app::AppState;
use crate::state::references::ProjectHits;
use crate::theme::{self, Family, Role};
use crate::ui::code_nav::role_marker;
use crate::ui::empty::empty_panel;
use crate::ui::kit::{filter_bar, mono, panel, row_height};
use crate::ui::search::{SHOWN_HITS, nav_hit_line};

pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(query) = &app.references.query else {
        return panel()
            .child(header(app, None, cx))
            .child(path_filter(app, window, cx))
            .child(empty_panel(
                "Find occurrences of a name: secondary+shift+click or shift-F12 in a code file.",
            ))
            .into_any_element();
    };
    let body = if query.is_empty() {
        let note = match query.finished {
            true => "No occurrences.",
            false => "Searching\u{2026}",
        };
        empty_panel(note).into_any_element()
    } else {
        results(app, query, cx)
    };
    panel()
        .child(header(app, Some(query), cx))
        .child(path_filter(app, window, cx))
        .child(body)
        .child(status(app, query))
        .into_any_element()
}

/// The symbol's name and the three filters, each with its count.
fn header(app: &AppState, query: Option<&ProjectHits>, cx: &mut Context<AppState>) -> AnyElement {
    let refs_state = &app.references;
    let (defs, refs, text) = query.map_or((0, 0, 0), |q| refs_state.counts(q));
    let filters = [
        (
            NavRole::Definition,
            "Definitions",
            refs_state.show_definitions,
            Some(defs),
        ),
        (
            NavRole::Reference,
            "References",
            refs_state.show_references,
            Some(refs),
        ),
        // Text matches are counted only when they were asked for.
        (
            NavRole::Text,
            "Text matches",
            refs_state.show_text,
            query.filter(|q| q.text_matches).map(|_| text),
        ),
    ];
    let mut bar = div()
        .h(px(30.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(theme::border())
        .child(
            mono(
                query.map_or(String::new(), |q| q.name.clone()),
                theme::text(),
            )
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(theme::font(Family::Content, Role::Body))
            .flex_1()
            .min_w(px(0.))
            .truncate(),
        );
    for (role, label, on, count) in filters {
        bar = bar.child(filter(role, label, on, count, cx));
    }
    bar.into_any_element()
}

/// The path filter field: a case-insensitive substring of a file's path.
fn path_filter(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let focused = app
        .references_filter
        .read(cx)
        .focus_handle(cx)
        .is_focused(window);
    filter_bar(
        Input::new(&app.references_filter).appearance(false),
        div(),
        focused,
    )
    .into_any_element()
}

/// One role filter: its label and count, lit when on.
fn filter(
    role: NavRole,
    label: &'static str,
    on: bool,
    count: Option<usize>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let colour = match on {
        true => theme::accent(),
        false => theme::text_faint(),
    };
    let text = match count {
        Some(count) => format!("{label} {count}"),
        None => label.to_string(),
    };
    let tip = match on {
        true => format!("Hide {}", label.to_lowercase()),
        false => format!("Show {}", label.to_lowercase()),
    };
    div()
        .id(("references-filter", role as usize))
        .h_full()
        .px_1()
        .flex()
        .flex_none()
        .items_center()
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()))
        .child(mono(text, colour).text_size(theme::font(Family::Chrome, Role::Meta)))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_references_role(role, cx)))
        .into_any_element()
}

fn results(app: &AppState, query: &ProjectHits, cx: &mut Context<AppState>) -> AnyElement {
    let font = f32::from(theme::font(Family::Content, Role::Dense));
    let row = row_height(font);
    let project = query.project;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut drawn = 0usize;
    let mut at_current = None;
    let refs = &app.references;
    for group in query.groups() {
        if drawn >= SHOWN_HITS {
            break;
        }
        let count = refs.shown_in(group);
        if count == 0 {
            continue;
        }
        let path = group.path.as_str();
        let mut hits = group
            .hits
            .iter()
            .map(|&index| query.hit(index))
            .filter(|hit| refs.shows(hit.role));
        let Some(first) = hits.next() else {
            continue;
        };
        let (to, line, col, len) = (path.to_string(), first.line, first.col, span(first));
        rows.push(
            div()
                .id(gpui::ElementId::Name(
                    format!("references-file-{path}").into(),
                ))
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.goto_nav_place(project, &to, line, col, len, cx)
                }))
                .h(px(row + 2.))
                .px_3()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .child(
                    mono(path.to_string(), theme::accent())
                        .text_size(theme::font(Family::Content, Role::Body))
                        .flex_1()
                        .min_w(px(0.))
                        .truncate(),
                )
                .child(
                    mono(format!("{count}"), theme::text_faint())
                        .text_size(theme::font(Family::Content, Role::Dense))
                        .flex_none(),
                )
                .into_any_element(),
        );
        for hit in std::iter::once(first).chain(hits) {
            if drawn >= SHOWN_HITS {
                break;
            }
            drawn += 1;
            let (body, mark) = nav_hit_line(hit);
            // Number and marker are one gutter, so the lines stay in a column.
            let gutter = format!("{:>5} {:<3}  ", hit.line, role_marker(hit.role));
            let shift = gutter.len();
            let text = format!("{gutter}{body}");
            let highlights = vec![
                (
                    0..shift,
                    HighlightStyle {
                        color: Some(theme::text_faint().into()),
                        ..Default::default()
                    },
                ),
                (
                    mark.start + shift..mark.end + shift,
                    HighlightStyle {
                        color: Some(theme::text().into()),
                        background_color: Some(match hit.role {
                            NavRole::Definition => theme::symbol_highlight_def().into(),
                            _ => theme::accent_soft().into(),
                        }),
                        ..Default::default()
                    },
                ),
            ];
            let (to, line, col, len) = (hit.path.clone(), hit.line, hit.col, span(hit));
            // The hit F4 stopped on: marked, and scrolled to once.
            let current = refs
                .current
                .as_ref()
                .is_some_and(|(path, l, c)| *path == hit.path && *l == hit.line && *c == hit.col);
            if current {
                at_current = Some(rows.len());
            }
            rows.push(
                div()
                    .id(gpui::ElementId::Name(
                        format!("references-hit-{}-{}-{}", hit.path, hit.line, hit.col).into(),
                    ))
                    .cursor_pointer()
                    .when(current, |this| this.bg(theme::selected()))
                    .hover(|this| this.bg(theme::hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.goto_nav_place(project, &to, line, col, len, cx)
                    }))
                    .h(px(row))
                    .px_3()
                    .flex()
                    .flex_none()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .font_family(theme::MONO_FONT)
                            .text_size(theme::font(Family::Content, Role::Body))
                            .line_height(px(row))
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(StyledText::new(text).with_highlights(highlights)),
                    )
                    .into_any_element(),
            );
        }
    }
    if let Some(at) = at_current
        && refs.scroll_to_current.take()
    {
        app.references_scroll.scroll_to_item(at);
    }
    crate::ui::kit::scroll_area_with(
        &app.references_scroll,
        div()
            .id("references-results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .children(rows),
    )
    .into_any_element()
}

/// The length of a hit's name.
fn span(hit: &kubiq_proto::nav::NavHit) -> usize {
    hit.range.1.saturating_sub(hit.range.0) as usize
}

/// How many occurrences in how many files, whether the search is still running, and whether the
/// host stopped at its ceiling.
fn status(app: &AppState, query: &ProjectHits) -> AnyElement {
    let refs = &app.references;
    let (defs, uses, text) = refs.counts(query);
    let hits = [
        (NavRole::Definition, defs),
        (NavRole::Reference, uses),
        (NavRole::Text, text),
    ]
    .into_iter()
    .filter(|(role, _)| refs.shows(*role))
    .map(|(_, n)| n)
    .sum::<usize>();
    let files = query
        .groups()
        .iter()
        .filter(|group| refs.shown_in(group) > 0)
        .count();
    let mut said = format!("{hits} occurrences in {files} files");
    if !query.finished {
        said.push_str(" \u{b7} searching\u{2026}");
    }
    if query.truncated {
        said.push_str(" \u{b7} truncated");
    }
    if hits > SHOWN_HITS {
        said.push_str(&format!(" \u{b7} shown first {SHOWN_HITS}"));
    }
    let colour = match query.truncated {
        true => theme::warning(),
        false => theme::text_faint(),
    };
    div()
        .h(px(24.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .border_t_1()
        .border_color(theme::border())
        .child(mono(said, colour).text_size(theme::font(Family::Content, Role::Micro)))
        .into_any_element()
}
