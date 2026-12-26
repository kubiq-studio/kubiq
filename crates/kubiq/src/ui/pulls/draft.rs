//! The review draft on the right of a pull request. It is only in Kubiq until *Publish*.
//!
//! An entry of an agent has the agents' edge and starts as a proposal. A person accepts it, edits
//! it or drops it. The host checked each entry, and one that cannot arrive cannot be accepted.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::providers::{
    Action, BodyFormat, DraftAt, DraftBy, DraftEntry, DraftState, PullDetail, PullRef, Right,
};

use super::threads::{place, references};
use crate::app::AppState;
use crate::state::items::WorkMenu;
use crate::state::pulls::{CheckedOut, DraftTool, PullView, can_publish, goes};
use crate::state::settings::Status as Tone;
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_page;
use crate::ui::items::body::body as written;
use crate::ui::items::parts::{chip, click, faint, muted, state_mark, strong, text};
use crate::ui::items::scroll;
use crate::ui::kit::{
    Picker, PickerStyle, Width, check_box_if, ghost_button, inline_confirm, mono, primary_button,
    primary_button_if, status_line, text_area, text_field,
};
use crate::ui::{eid, eid2, handler, indexed};

/// How many changed lines the code reference tool shows. The search finds the others.
const LINES_MAX: usize = 60;

pub fn render(
    app: &AppState,
    at: &PullRef,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let draft = app.pulls.drafts.get(at);
    let held = app.pulls.views.get(at);
    let detail = held.and_then(|held| held.detail.as_ref());
    if draft.is_none() && !app.pulls.reviewing.contains(at) {
        let mine = detail.is_some_and(|detail| detail.row.author.me);
        let to = at.clone();
        return empty_page(
            "No review draft",
            if mine {
                "Reply to a thread, and the reply waits here until you publish it."
            } else {
                "Review opens the pull request in a workspace. You and the agents write a draft, \
                 and nothing leaves Kubiq until you publish it."
            },
            IconName::BookOpen,
            (!mine && detail.is_some()).then(|| {
                primary_button(
                    "draft-start",
                    None,
                    "Review",
                    click(&view, move |this, _, cx| {
                        this.check_out(to.clone(), CheckedOut::Review, cx)
                    }),
                )
                .into_any_element()
            }),
        )
        .into_any_element();
    }
    let entries = draft
        .map(|draft| draft.entries.as_slice())
        .unwrap_or_default();
    let summary = entries
        .iter()
        .any(|one| one.at == DraftAt::Summary && one.by == DraftBy::Me);
    let provider = app.provider_label(at.provider);
    let (sum, line) = (at.clone(), app.pulls.tool == Some(DraftTool::NewLine));

    let body = scroll("draft-entries")
        .p_3()
        .gap_2()
        .child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(
                    muted(format!(
                        "A local draft. You and the agents add to it. Nothing reaches {provider} \
                         until you publish."
                    ))
                    .flex_1()
                    .min_w(px(0.)),
                )
                .child(state_mark("Local", theme::agent_controlled())),
        )
        .children((!summary).then(|| {
            // The summary is always offered, as the first entry.
            div()
                .id("draft-summary")
                .flex()
                .flex_col()
                .flex_none()
                .gap_1p5()
                .p_2()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(strong("Me"))
                        .child(muted("Summary")),
                )
                .child(faint(
                    "What should the author know? @path:line refers to code",
                ))
                .on_click(click(&view, move |this, window, cx| {
                    this.add_entry(&sum, DraftAt::Summary, window, cx)
                }))
        }))
        .children(
            entries
                .iter()
                .map(|one| entry(app, at, detail, one, &view, window, cx)),
        )
        .child(div().flex().justify_center().child(ghost_button(
            "draft-line",
            Some(IconName::Plus),
            "Add a line comment\u{2026}",
            click(&view, |this, window, cx| {
                this.keep_entry(cx);
                this.open_draft_tool(Some(DraftTool::NewLine), window, cx)
            }),
        )))
        .children(line.then(|| lines(app, at, &view, window, cx)));

    div()
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(body)
        .child(footer(app, at, provider, &view, cx))
        .into_any_element()
}

fn entry(
    app: &AppState,
    at: &PullRef,
    detail: Option<&PullDetail>,
    one: &DraftEntry,
    view: &Entity<AppState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let id = one.id;
    let editing = app
        .pulls
        .editing
        .as_ref()
        .is_some_and(|(held, entry)| held == at && entry.id == id);
    let agent = matches!(one.by, DraftBy::Agent(_));
    let by = match &one.by {
        DraftBy::Me => strong("Me"),
        DraftBy::Agent(name) => div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(
                Icon::new(IconName::Bot)
                    .with_size(Size::Small)
                    .text_color(theme::agent_controlled()),
            )
            .child(strong(name.clone())),
    };
    let edge = if one.invalid.is_some() {
        Some(theme::danger())
    } else {
        agent.then(theme::agent_controlled)
    };
    let dropped = one.state == DraftState::Dropped;
    let published = one.state == DraftState::Published;
    let what = match &one.at {
        DraftAt::Summary => muted("Summary").into_any_element(),
        DraftAt::Line(held) => place(
            app,
            &format!("draft-{id}"),
            at,
            detail,
            (&held.path, held.line, held.side),
            view,
        ),
        DraftAt::Thread(thread) => {
            let author = detail
                .and_then(|detail| detail.threads.iter().find(|held| held.id == *thread))
                .and_then(|held| held.comments.first())
                .map(|one| one.author.name.clone());
            muted(match author {
                Some(author) => format!("Reply \u{b7} {author}'s thread"),
                None => "Reply to a thread".into(),
            })
            .into_any_element()
        }
    };
    let state = match &one.state {
        DraftState::Published => Some(chip("Published", theme::success())),
        DraftState::Failed(_) => Some(chip("Not sent", theme::danger())),
        _ => None,
    };
    let checked = |ok: bool, words: String| {
        text(
            format!("{} {words}", if ok { "\u{2713}" } else { "\u{2717}" }),
            if ok {
                theme::success()
            } else {
                theme::danger()
            },
            theme::font(Family::Chrome, Role::Meta),
        )
    };
    let check = match (&one.invalid, &one.at) {
        (Some(why), _) => Some(checked(false, why.clone())),
        (None, DraftAt::Line(held)) => {
            Some(checked(true, format!("Line {} is in the diff", held.line)))
        }
        (None, DraftAt::Thread(_)) => Some(checked(true, "The thread exists".into())),
        (None, DraftAt::Summary) => None,
    };
    let mut root = div()
        .flex()
        .flex_col()
        .flex_none()
        .min_w(px(0.))
        .relative()
        .gap_1p5()
        .p_2()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .children(edge.map(|edge| {
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(theme::accent_edge()))
                .bg(edge)
        }))
        .when(dropped, |this| this.opacity(0.6))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(by)
                .child(what)
                .child(div().flex_1())
                .children(check)
                .children(state),
        );
    if editing && let Some(inputs) = &app.items.inputs {
        root = root.child(text_area(eid("draft-text", id), &inputs.entry, window, cx));
        root = root.child(tools(app, view));
        root = match app.pulls.tool {
            Some(DraftTool::Reference) => root.child(lines(app, at, view, window, cx)),
            Some(DraftTool::Link) => root.child(link(app, detail, view, window, cx)),
            _ => root,
        };
    } else if one.text.trim().is_empty() {
        root = root.child(faint("Empty. An empty entry is not published."));
    } else {
        root = root
            .child(written(
                eid("draft-body", id),
                &one.text,
                BodyFormat::Markdown,
                view,
            ))
            .children(references(
                app,
                &format!("draft-text-{id}"),
                at,
                detail,
                &one.text,
                view,
            ));
    }
    if let DraftState::Failed(why) = &one.state {
        root = root.child(status_line(Tone::Error, why));
    }
    if published {
        return root.into_any_element();
    }
    let accepted = matches!(one.state, DraftState::Accepted | DraftState::Failed(_));
    let (accept, edit, drop) = (at.clone(), at.clone(), at.clone());
    let held = one.clone();
    root.child(
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(check_box_if(
                eid("draft-accept", id),
                accepted,
                one.invalid.is_none() && !dropped,
                one.invalid
                    .clone()
                    .unwrap_or_else(|| "Restore the entry first".into()),
                click(view, move |this, _, cx| {
                    let next = if accepted {
                        DraftState::Proposed
                    } else {
                        DraftState::Accepted
                    };
                    this.set_entry_state(&accept, id, next, cx)
                }),
            ))
            .child(text(
                "Accept",
                theme::text(),
                theme::font(Family::Chrome, Role::Label),
            ))
            .child(div().flex_1())
            .children((!dropped).then(|| {
                ghost_button(
                    eid("draft-edit", id),
                    None,
                    if editing { "Done" } else { "Edit" },
                    click(view, move |this, window, cx| {
                        if editing {
                            this.keep_entry(cx);
                        } else {
                            this.start_entry(&edit, &held, window, cx);
                        }
                    }),
                )
            }))
            .child(ghost_button(
                eid("draft-drop", id),
                None,
                if dropped { "Restore" } else { "Drop" },
                click(view, move |this, _, cx| {
                    let next = if dropped {
                        DraftState::Proposed
                    } else {
                        DraftState::Dropped
                    };
                    this.keep_entry(cx);
                    this.set_entry_state(&drop, id, next, cx)
                }),
            )),
    )
    .into_any_element()
}

/// The two tools that put something into the text.
fn tools(app: &AppState, view: &Entity<AppState>) -> AnyElement {
    let button = |tool: DraftTool, id: &'static str, label: &'static str| {
        let on = app.pulls.tool == Some(tool);
        ghost_button(
            id,
            None,
            label,
            click(view, move |this, window, cx| {
                this.open_draft_tool(Some(tool), window, cx)
            }),
        )
        .when(on, |this| this.bg(theme::accent_soft()))
    };
    div()
        .flex()
        .gap_1()
        .child(button(
            DraftTool::Reference,
            "draft-tool-code",
            "Code reference",
        ))
        .child(button(DraftTool::Link, "draft-tool-link", "Link"))
        .into_any_element()
}

/// The changed lines, with a search over the file, the line number and the code.
fn lines(
    app: &AppState,
    at: &PullRef,
    view: &Entity<AppState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let held: Option<&PullView> = app.pulls.views.get(at);
    let (Some(held), Some(inputs)) = (held, &app.items.inputs) else {
        return div().into_any_element();
    };
    let found = held.changed_lines(&inputs.tool.read(cx).value());
    let more = found.len().saturating_sub(LINES_MAX);
    let mut last = String::new();
    let mut rows: Vec<AnyElement> = Vec::new();
    for (ix, (reference, code)) in found.iter().take(LINES_MAX).cloned().enumerate() {
        if reference.path != last {
            last = reference.path.clone();
            rows.push(faint(last.clone()).pt_1().into_any_element());
        }
        let to = at.clone();
        let line = reference.line;
        rows.push(
            div()
                .id(eid2("draft-code", ix, line))
                .flex()
                .flex_none()
                .gap_2()
                .px_1()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(line.to_string(), theme::text_faint())
                        .w(px(40.))
                        .flex_none()
                        .text_right()
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .child(
                    mono(code, theme::text())
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .on_click(click(view, move |this, window, cx| {
                    this.pick_reference(&to, reference.clone(), window, cx)
                }))
                .into_any_element(),
        );
    }
    if rows.is_empty() {
        rows.push(faint("No changed line matches.").into_any_element());
    }
    if more > 0 {
        rows.push(faint(format!("{more} more. Search to find them.")).into_any_element());
    }
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .p_2()
        .bg(theme::surface_raised())
        .child(
            text_field("draft-tool-search", &inputs.tool, Width::Grow, window, cx)
                .w_full()
                .max_w_full(),
        )
        .child(crate::ui::kit::scroll_area(
            div()
                .id("draft-tool-lines")
                .flex()
                .flex_col()
                .max_h(px(220.))
                .overflow_y_scroll()
                .children(rows),
        ))
        .into_any_element()
}

fn link(
    app: &AppState,
    detail: Option<&PullDetail>,
    view: &Entity<AppState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let Some(inputs) = &app.items.inputs else {
        return div().into_any_element();
    };
    // The pull request and its items are what a review links to most.
    let mut quick: Vec<(String, String)> = Vec::new();
    if let Some(detail) = detail {
        quick.push((detail.row.key.clone(), detail.row.url.clone()));
        quick.extend(
            detail
                .items
                .iter()
                .filter_map(|one| Some((one.key.clone()?, one.url.clone()))),
        );
    }
    quick.retain(|(_, url)| crate::state::items::web(url));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1p5()
        .p_2()
        .bg(theme::surface_raised())
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().flex_1().min_w(px(0.)).child(text_field(
                    "draft-tool-address",
                    &inputs.tool,
                    Width::Fill,
                    window,
                    cx,
                )))
                .child(ghost_button(
                    "draft-tool-insert",
                    None,
                    "Insert",
                    click(view, |this, window, cx| this.insert_link(window, cx)),
                )),
        )
        .children(
            app.pulls
                .bad_link
                .then(|| status_line(Tone::Error, "Start the address with https://")),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(quick.into_iter().enumerate().map(|(ix, (key, url))| {
                    ghost_button(
                        eid("draft-quick", ix),
                        None,
                        key,
                        click(view, move |this, window, cx| {
                            this.insert_text(&url, window, cx)
                        }),
                    )
                })),
        )
        .into_any_element()
}

fn footer(
    app: &AppState,
    at: &PullRef,
    provider: &str,
    view: &Entity<AppState>,
    cx: &gpui::App,
) -> AnyElement {
    let draft = app.draft_now(at, cx);
    let draft = draft.as_ref();
    let old = app.verdict_is_old(at);
    let traits = app
        .binding(at.provider)
        .and_then(|held| app.providers.info(held))
        .map(|info| info.traits.clone())
        .unwrap_or_default();
    let vote = app
        .pulls
        .views
        .get(at)
        .map(|held| held.rights.of(Action::Vote).clone())
        .unwrap_or_default();
    let picked = draft.and_then(|draft| draft.verdict);
    let unsent = app.pulls.unsent.get(at).into_iter().flatten();
    let count = goes(draft);
    let busy = app.publishing(at);
    let to = at.clone();
    let mut root = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .p_3()
        .bg(theme::pane_bg())
        .border_t_1()
        .border_color(theme::border())
        .children(unsent.map(|why| status_line(Tone::Warning, why)));
    let verdict = (vote.drawn() && !traits.verdicts.is_empty()).then(|| {
        if let Right::Denied(why) = &vote {
            return muted(why.clone()).into_any_element();
        }
        let to = at.clone();
        let offered = traits.verdicts.clone();
        let menu = WorkMenu::Verdict;
        let names = offered.iter().map(|one| one.label());
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(text(
                "Verdict",
                theme::text(),
                theme::font(Family::Chrome, Role::Label),
            ))
            .child(
                Picker::new(
                    "draft-verdict",
                    picked.map_or("No verdict", |one| one.label()),
                )
                .items(std::iter::once("No verdict").chain(names))
                .selected(
                    picked
                        .and_then(|one| offered.iter().position(|held| *held == one))
                        .map_or(0, |at| at + 1),
                )
                .style(PickerStyle::Chip)
                .open(app.work_menu_open(menu))
                .on_toggle(handler(view, move |this, _, cx| {
                    this.open_work_menu(menu, cx)
                }))
                .on_dismiss(handler(view, |this, _, cx| this.close_menu(cx)))
                .on_pick(indexed(view, move |this, at, _, cx| {
                    this.close_menu(cx);
                    let next = at.checked_sub(1).and_then(|at| offered.get(at).copied());
                    this.set_verdict(&to, next, cx)
                })),
            )
            .into_any_element()
    });
    let few = verdict.is_some() && traits.verdicts.len() < 4;
    if few {
        let words: Vec<String> = traits
            .verdicts
            .iter()
            .map(|one| one.label().to_lowercase())
            .collect();
        root = root.child(faint(format!(
            "{provider} offers {} only.",
            words.join(" or ")
        )));
    }
    if app.pulls.discarding.as_ref() == Some(at) && draft.is_some() {
        let (gone, kept) = (at.clone(), view.clone());
        return root
            .debug_selector(|| "draft-discard-sure".into())
            .child(inline_confirm(
                "draft-discard",
                "Discard the whole draft?",
                "Discard",
                "Keep",
                true,
                click(view, move |this, _, cx| this.discard_draft(&gone, cx)),
                click(&kept, |this, _, cx| {
                    this.pulls.discarding = None;
                    cx.notify();
                }),
            ))
            .into_any_element();
    }
    root.children(
        (!traits.review_whole).then(|| faint(format!("{provider} takes the entries one by one."))),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .children(verdict)
            .child(div().flex_1())
            .children(draft.is_some().then(|| {
                let to = at.clone();
                div()
                    .debug_selector(|| "draft-discard".into())
                    .child(ghost_button(
                        "draft-discard",
                        None,
                        "Discard",
                        click(view, move |this, _, cx| {
                            this.pulls.discarding = Some(to.clone());
                            cx.notify();
                        }),
                    ))
            }))
            .child(primary_button_if(
                "draft-publish",
                None,
                match count {
                    _ if busy => "Publishing\u{2026}".to_string(),
                    0 => "Publish".to_string(),
                    1 => "Publish 1 entry".to_string(),
                    n => format!("Publish {n} entries"),
                },
                can_publish(draft) && !busy && !old,
                if busy {
                    "The review is on its way"
                } else if old {
                    "Somebody pushed. Reload, and look at the changes again"
                } else {
                    "Accept or write an entry first"
                },
                click(view, move |this, _, cx| this.publish_draft(&to, cx)),
            )),
    )
    .into_any_element()
}
