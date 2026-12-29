//! The Kubiq agent in the side panel of the Dashboard: its chat, or the one thing to do about having
//! none (`D342`).

use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::IconName;

use crate::app::{AppState, KubiqStatus};
use crate::state::agents::KUBIQ_SLOT;
use crate::theme;
use crate::ui::conversation::{self, ConversationView};
use crate::ui::empty::empty_page;
use crate::ui::kit::{ghost_button, primary_button};

const WHAT: &str = "It sees the agents, the tasks and the wiki of every open project. It can write \
                    tasks, message agents and start them, and you approve each of these.";

pub(crate) fn render(
    app: &AppState,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let page = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::app_bg());
    if let Some(conversation) = app.kubiq_conversation(cx) {
        let view = ConversationView {
            id: "kubiq-agent".into(),
            slot: KUBIQ_SLOT,
            footer: true,
            composer: true,
            header: true,
        };
        return page
            .child(conversation::render(app, conversation, view, window, cx))
            .into_any_element();
    }

    let state = &app.stats.kubiq;
    let status = app.kubiq_status(cx);
    let view = cx.entity();
    let action = |id, icon, label, act: fn(&mut AppState, &mut Context<AppState>)| {
        primary_button(id, Some(icon), label, move |_, _, cx| {
            view.update(cx, act);
        })
        .into_any_element()
    };
    let (title, note, button) = if let Some(slot) = app.kubiq_elsewhere(cx) {
        (
            "The Kubiq agent is in another window",
            format!("Window {} has it. One window at a time can.", slot.label),
            Some(action(
                "kubiq-agent-go",
                IconName::ExternalLink,
                "Go to it",
                AppState::show_kubiq_agent_elsewhere,
            )),
        )
    } else if status == KubiqStatus::Starting {
        ("Starting\u{2026}", WHAT.to_string(), None)
    } else if status == KubiqStatus::Stopped {
        (
            "Conversation stopped",
            "Kubiq stopped while this conversation was open. Restore it to carry on.".to_string(),
            Some(action(
                "kubiq-agent-restore",
                IconName::Play,
                "Restore",
                AppState::restore_kubiq_agent,
            )),
        )
    } else {
        (
            "One agent over every open project",
            state.error.clone().unwrap_or_else(|| WHAT.to_string()),
            Some(action(
                "kubiq-agent-start",
                IconName::Play,
                "Start the Kubiq agent",
                AppState::start_kubiq_agent,
            )),
        )
    };
    // The host writes the definition at the first start, so there is no prompt to edit before it.
    let prompt = (app.has_kubiq_definition() && button.is_some()).then(|| {
        ghost_button(
            "kubiq-agent-prompt",
            None,
            "Edit its prompt\u{2026}",
            cx.listener(|this, _, _, cx| this.edit_kubiq_prompt(cx)),
        )
    });
    let footer = button.map(|button| {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(button)
            .children(prompt)
            .into_any_element()
    });
    page.child(empty_page(title, &note, IconName::Bot, footer))
        .into_any_element()
}
