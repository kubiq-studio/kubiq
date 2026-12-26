//! Project discovery: the start dialog and the discovery view (`state::discovery`,
//! `app::discovery`).
//!
//! **The view** is a centre panel in two halves. The left is the draft's summary: a progress line,
//! one card per section with its items, notes and questions, and Save and Discard. The right is
//! the ordinary chat panel, bound to the discovery's agent.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_proto::discovery::{
    Change, Decision, DiscoveryRequest, DraftItem, NoteKind, SectionDraft, Trial,
};

use crate::app::AppState;
use crate::state::Layer;
use crate::state::discovery::{change_label, diff_fields, item_state, key_fields, progress_label};
use crate::state::settings::Status;
use crate::theme::{self, Family, Role};
use crate::ui::empty::empty_panel;
use crate::ui::kit::{
    banner, check_box, check_label, choice_group, ghost_button, ghost_button_if, modal_note,
    modal_sized, mono, panel, primary_button, primary_button_if, slab, state_chip, status_colour,
    text_area, type_tag,
};
use crate::ui::{eid, eid2};

/// The start dialog.
pub fn dialog(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.discovery.form.as_ref() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let agents = app.discovery_agents();
    let picked = form
        .agent
        .as_ref()
        .and_then(|id| agents.iter().position(|(a, _)| a == id));
    let agent_row: AnyElement = if agents.is_empty() {
        modal_note("No installed agent holds a chat conversation.").into_any_element()
    } else {
        let options: Vec<(&str, Option<&str>)> = agents
            .iter()
            .map(|(_, label)| (label.as_str(), None))
            .collect();
        choice_group(
            "discovery-agent",
            &options,
            // No pick selects nothing: an index past the end.
            picked.unwrap_or(usize::MAX),
            true,
            crate::ui::indexed(&view, |this, ix, _, cx| this.pick_discovery_agent(ix, cx)),
        )
        .into_any_element()
    };
    let sections = form
        .sections
        .iter()
        .enumerate()
        .map(|(ix, (id, label, ticked))| {
            check_label(
                eid("discovery-section", id),
                label.clone(),
                *ticked,
                true,
                cx.listener(move |this, _, _, cx| this.toggle_discovery_section(ix, cx)),
            )
            .into_any_element()
        });
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(field_label("Agent"))
        .child(agent_row)
        .child(field_label("Sections"))
        .child(div().flex().flex_wrap().gap_3().children(sections))
        .child(field_label("Custom prompt"))
        .child(text_area(
            "discovery-prompt",
            &app.discovery_prompt,
            window,
            cx,
        ))
        .child(modal_note(
            "The agent proposes the project's configuration. Nothing is written until you save.",
        ))
        .children(
            form.error
                .as_ref()
                .map(|error| banner("discovery-form-error", Status::Error, error, None)),
        )
        .into_any_element();
    let blocked = form.blocked();
    let footer = div()
        .flex()
        .justify_end()
        .gap_2()
        .child(ghost_button(
            "discovery-cancel",
            None,
            "Cancel",
            cx.listener(|this, _, _, cx| this.close_discovery_form(cx)),
        ))
        .child(primary_button_if(
            "discovery-start",
            Some(IconName::Play),
            "Start",
            blocked.is_none(),
            blocked.unwrap_or(""),
            cx.listener(|this, _, window, cx| this.start_discovery(window, cx)),
        ))
        .into_any_element();
    modal_sized(
        "discovery-modal",
        theme::accent(),
        theme::modal_width(),
        None,
        "Discover with an agent",
        None,
        body,
        footer,
        crate::ui::dismiss(&view, Layer::Discovery, |this, _, cx| {
            this.close_discovery_form(cx)
        }),
        window,
    )
}

fn field_label(text: &str) -> impl IntoElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .text_color(theme::text_muted())
        .child(SharedString::from(text.to_string()))
}

/// The discovery view: the summary and the chat.
pub fn view(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return panel()
            .child(empty_panel("No project open."))
            .into_any_element();
    };
    app.discovery_load(project);
    let chat: AnyElement = match app.discovery_chat(cx) {
        Some(chat) => crate::ui::chat::render(app, crate::state::ChatHost::Tab(chat), window, cx)
            .into_any_element(),
        None => panel()
            .border_l_1()
            .border_color(theme::border())
            .child(empty_panel("No agent chat for this discovery."))
            .into_any_element(),
    };
    div()
        .size_full()
        .flex()
        .min_h(px(0.))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .min_h(px(0.))
                .child(summary(app, project, cx)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(theme::chat_width()))
                .min_h(px(0.))
                .child(chat),
        )
        .into_any_element()
}

/// The left half: the progress line, the notice, one card per section, Save and Discard.
fn summary(
    app: &AppState,
    project: kubiq_proto::ids::ProjectId,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let draft = app.discovery.drafts.get(&project);
    let notice = app.discovery.notice.get(&project);
    let mut root = panel();
    let Some(draft) = draft else {
        return root
            .children(notice.map(|(kind, text)| banner("discovery-notice", *kind, text, None)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(
                        div()
                            .text_size(theme::font(Family::Chrome, Role::Body))
                            .text_color(theme::text_faint())
                            .child("No discovery for this project."),
                    )
                    .child(primary_button(
                        "discovery-new",
                        Some(IconName::Bot),
                        "Discover with an agent",
                        cx.listener(|this, _, _, cx| this.open_discovery_form(None, cx)),
                    )),
            )
            .into_any_element();
    };
    let accepted = draft
        .sections
        .iter()
        .flat_map(|s| &s.items)
        .filter(|item| item.decision == Decision::Accepted)
        .count();
    let progress = progress_label(draft.progress);
    let bar = div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .px_3()
        .h(px(40.))
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .truncate()
                        .child(progress),
                )
                .children(draft.summary.as_ref().map(|summary| {
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(summary.clone())
                })),
        )
        .child(ghost_button(
            "discovery-discard",
            None,
            "Discard",
            cx.listener(|this, _, _, cx| this.discovery_act(DiscoveryRequest::Discard, cx)),
        ))
        .child(primary_button_if(
            "discovery-save",
            Some(IconName::Check),
            "Save",
            accepted > 0,
            "No item is accepted.",
            cx.listener(|this, _, _, cx| this.discovery_act(DiscoveryRequest::Save, cx)),
        ));
    root = root.child(bar);
    if let Some((kind, text)) = notice {
        root = root.child(banner("discovery-notice", *kind, text, None));
    }
    let cards = draft
        .sections
        .iter()
        .map(|section| section_card(section, cx))
        .collect::<Vec<_>>();
    root.child(crate::ui::kit::scroll_area(
        div()
            .id("discovery-summary")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap_3()
            .py_3()
            .pr_3()
            .children(cards),
    ))
    .into_any_element()
}

/// One section: its items, its findings, its questions.
fn section_card(section: &SectionDraft, cx: &mut Context<AppState>) -> AnyElement {
    let mut card = slab(theme::accent())
        .flex()
        .flex_col()
        .gap_2()
        .px_3()
        .py_2()
        .bg(theme::surface())
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Title))
                        .text_color(theme::text())
                        .child(section.label.clone()),
                )
                .child(type_tag(&format!("{} items", section.items.len()))),
        );
    if section.items.is_empty() {
        card = card.child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_faint())
                .child("No item proposed yet."),
        );
    }
    for item in &section.items {
        card = card.child(item_row(section, item, cx));
    }
    for (ix, note) in section.notes.iter().enumerate() {
        let text = div()
            .flex_1()
            .min_w(px(0.))
            .text_size(theme::font(Family::Chrome, Role::Body))
            .whitespace_normal()
            .child(note.text.clone());
        let line = div().flex().items_start().gap_2();
        card = card.child(match note.kind {
            NoteKind::Finding => line
                .child(mono("\u{2022}", theme::text_muted()))
                .child(text.text_color(theme::text_muted()))
                .into_any_element(),
            NoteKind::Question => line
                .child(mono("?", theme::warning()))
                .child(text.text_color(theme::text()))
                .child(ghost_button(
                    eid2("discovery-answer", &section.id, ix),
                    None,
                    "Answer",
                    cx.listener(|this, _, window, cx| this.focus_discovery_chat(window, cx)),
                ))
                .into_any_element(),
        });
    }
    card.into_any_element()
}

/// One item: the accept tick, its name, state and change, its key fields, a diff when it changed,
/// the agent's reason, and Try with its result.
fn item_row(section: &SectionDraft, item: &DraftItem, cx: &mut Context<AppState>) -> AnyElement {
    let accepted = item.decision == Decision::Accepted;
    let (state, kind) = item_state(item.decision, &item.trial);
    let id = format!("{}-{}", section.id, item.name);
    let (sec, name) = (section.id.clone(), item.name.clone());
    let toggle = {
        let (sec, name) = (sec.clone(), name.clone());
        cx.listener(move |this, _, _, cx| {
            this.discovery_act(
                DiscoveryRequest::Decide {
                    section: sec.clone(),
                    item: name.clone(),
                    accepted: !accepted,
                },
                cx,
            )
        })
    };
    let trying = item.trial == Trial::Trying;
    let mut head = div()
        .flex()
        .items_center()
        .gap_2()
        .child(check_box(eid("discovery-accept", &id), accepted, toggle))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(if accepted {
                    theme::text()
                } else {
                    theme::text_faint()
                })
                .child(item.name.clone()),
        )
        .child(type_tag(change_label(item.change)))
        .child(state_chip(state, status_colour(kind), 0.85));
    if section.can_try {
        head = head.child(ghost_button_if(
            eid("discovery-try", &id),
            Some(IconName::Play),
            "Try",
            !trying,
            "A Try runs now.",
            cx.listener(move |this, _, _, cx| {
                this.discovery_act(
                    DiscoveryRequest::Try {
                        section: sec.clone(),
                        item: name.clone(),
                    },
                    cx,
                )
            }),
        ));
    }
    let fields = key_fields(&item.payload)
        .into_iter()
        .map(|(key, value)| {
            div()
                .flex()
                .gap_1()
                .text_size(theme::font(Family::Content, Role::Dense))
                .child(mono(format!("{key}:"), theme::text_muted()))
                .child(mono(value, theme::text()))
                .into_any_element()
        })
        .collect::<Vec<_>>();
    let diff = match (&item.change, &item.saved) {
        (Change::Changed, Some(saved)) => diff_fields(saved, &item.payload),
        _ => Vec::new(),
    };
    let trial: Option<(Status, String)> = match &item.trial {
        Trial::Tried { result } => Some((Status::Ok, result.clone())),
        Trial::Failed { error } => Some((Status::Error, error.clone())),
        _ => None,
    };
    div()
        .id(eid("discovery-item", &id))
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .border_t_1()
        .border_color(theme::border())
        .child(head)
        .child(
            div()
                .pl(px(26.))
                .flex()
                .flex_wrap()
                .gap_x_3()
                .children(fields),
        )
        .when(!diff.is_empty(), |this| {
            this.child(
                div()
                    .pl(px(26.))
                    .flex()
                    .flex_col()
                    .children(diff.into_iter().map(|(key, old, new)| {
                        div()
                            .flex()
                            .gap_1()
                            .text_size(theme::font(Family::Content, Role::Dense))
                            .child(mono(format!("{key}:"), theme::text_muted()))
                            .child(mono(old, theme::danger()))
                            .child(mono("\u{2192}", theme::text_faint()))
                            .child(mono(new, theme::success()))
                    })),
            )
        })
        .when(!item.reason.is_empty(), |this| {
            this.child(
                div()
                    .pl(px(26.))
                    .text_size(theme::font(Family::Chrome, Role::Meta))
                    .text_color(theme::text_muted())
                    .whitespace_normal()
                    .child(item.reason.clone()),
            )
        })
        .children(trial.map(|(kind, text)| {
            div()
                .pl(px(26.))
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(status_colour(kind))
                .whitespace_normal()
                .child(text)
        }))
        .into_any_element()
}
