//! What an agent has to do with the other agents (`D326`): the **Background** mark, the
//! **Controlled by** mark, the line at the head of a chat, and the rows of the agent's menu.
//!
//! A mark is an icon and a word. Its colour is the muted text's, because colour on an agent says the
//! activity.

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_proto::work::{AgentId, WorkAgent};

use super::ConversationView;
use crate::app::AppState;
use crate::state::RailMode;
use crate::state::work::format_tokens;
use crate::theme;
use crate::ui::kit::{ContextItem, KubiqIcon, elided_with, ghost_button, mono};

/// The icon of an agent that works for another agent.
pub fn background_icon() -> Icon {
    Icon::new(IconName::Bot)
}

/// The icon of an agent that another agent started.
pub fn controlled_icon() -> Icon {
    Icon::new(KubiqIcon::ToolDelegate)
}

/// What a row of the agent's menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineageVerb {
    /// Take over (`false`), or give back (`true`).
    Background(bool),
    Revoke,
    StopFamily,
    /// Go to the board or the wiki that the Kubiq agent writes for itself.
    KubiqPlace(RailMode),
    /// Open the definition of the Kubiq agent, which has its prompt.
    KubiqSettings,
}

/// One row that the menu of an agent gets from its lineage. A row with no verb is a line to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineageRow {
    pub label: String,
    /// The time left of an approval.
    pub detail: Option<String>,
    pub verb: Option<LineageVerb>,
}

impl LineageRow {
    pub(super) fn item(&self) -> ContextItem {
        if self.label.is_empty() {
            return ContextItem::separator();
        }
        let mut item = ContextItem::new(self.label.clone());
        if let Some(detail) = &self.detail {
            item = item.detail(detail.clone());
        }
        match self.verb {
            Some(_) => item,
            None => item.disabled(),
        }
    }
}

/// The rows that only the Kubiq agent has (`D342`).
pub fn kubiq_rows() -> Vec<LineageRow> {
    let row = |label: &str, verb| LineageRow {
        label: label.to_string(),
        detail: None,
        verb,
    };
    vec![
        row("", None),
        row("Agent tasks", Some(LineageVerb::KubiqPlace(RailMode::TASKS))),
        row("Agent wiki", Some(LineageVerb::KubiqPlace(RailMode::KB))),
        row("Agent settings\u{2026}", Some(LineageVerb::KubiqSettings)),
    ]
}

/// The rows, under a rule of their own: take over or give back, then each approval that still has
/// time, then **Revoke approvals**, then what is spent of a token budget, then **Stop family** for
/// an agent that `leads` others. Empty for an agent with none of them. `controller` is the handle of
/// the agent that started this one, where the window holds it.
pub fn menu_rows(
    agent: &WorkAgent,
    controller: Option<&str>,
    leads: bool,
    now_ms: i64,
) -> Vec<LineageRow> {
    let row = |label: String, detail, verb| LineageRow {
        label,
        detail,
        verb,
    };
    let mut rows = Vec::new();
    if agent.control.background {
        rows.push(row(
            "Take over".to_string(),
            None,
            Some(LineageVerb::Background(false)),
        ));
    } else if let Some(controller) = controller {
        rows.push(row(
            format!("Give back to {controller}"),
            None,
            Some(LineageVerb::Background(true)),
        ));
    }
    let leases = agent
        .control
        .leases
        .iter()
        .filter(|lease| lease.until > now_ms);
    let held = rows.len();
    rows.extend(leases.map(|lease| {
        row(
            lease.what.clone(),
            Some(time_left(lease.until - now_ms)),
            None,
        )
    }));
    if rows.len() > held {
        rows.push(row(
            "Revoke approvals".to_string(),
            None,
            Some(LineageVerb::Revoke),
        ));
    }
    if let Some(budget) = agent.control.budget {
        rows.push(row(
            "Token budget".to_string(),
            Some(format!(
                "{} of {}",
                format_tokens(budget.spent),
                format_tokens(budget.limit)
            )),
            None,
        ));
    }
    if leads {
        rows.push(row(
            "Stop family".to_string(),
            None,
            Some(LineageVerb::StopFamily),
        ));
    }
    if !rows.is_empty() {
        rows.insert(0, row(String::new(), None, None));
    }
    rows
}

/// How long an approval still has, rounded up to the minute: `15 min left`, `1 h 40 min left`.
pub fn time_left(ms: i64) -> String {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min left"),
        (hours, 0) => format!("{hours} h left"),
        (hours, minutes) => format!("{hours} h {minutes} min left"),
    }
}

/// How many messages from other agents this one has not got yet, or `None` with none.
pub fn waiting_label(waiting: u32) -> Option<String> {
    match waiting {
        0 => None,
        1 => Some("1 message waiting".to_string()),
        many => Some(format!("{many} messages waiting")),
    }
}

/// Do what a menu row says.
pub(super) fn run(
    app: &mut AppState,
    agent: AgentId,
    verb: Option<LineageVerb>,
    cx: &mut Context<AppState>,
) {
    app.dismiss_conversation_menu(cx);
    match verb {
        Some(LineageVerb::Background(background)) => {
            app.set_agent_background(agent, background, cx)
        }
        Some(LineageVerb::Revoke) => app.revoke_agent_leases(agent, cx),
        Some(LineageVerb::StopFamily) => app.stop_agent_family(agent, cx),
        Some(LineageVerb::KubiqPlace(mode)) => {
            app.show_kubiq_place(mode, cx);
        }
        Some(LineageVerb::KubiqSettings) => app.open_kubiq_settings(cx),
        None => {}
    }
}

/// An icon and a word, in the muted colour.
fn mark(icon: Icon, word: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .min_w(px(0.))
        .items_center()
        .gap_1()
        .text_size(theme::font(
            theme::Family::Conversation,
            theme::Role::Meta,
        ))
        .text_color(theme::text_muted())
        .child(icon.with_size(Size::XSmall).text_color(theme::text_muted()))
        .child(div().min_w(px(0.)).truncate().child(word.into()))
}

/// The marks of a sidebar row, on a line of their own under it, or `None` for an agent that no
/// agent controls. A click on the second mark goes to the agent that it names.
pub fn sidebar_marks(
    app: &AppState,
    agent: &WorkAgent,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let id = agent.id;
    let controller = app
        .controller_of(agent)
        .map(|it| (it.id, it.name.clone()));
    if !agent.control.background && controller.is_none() {
        return None;
    }
    let eid = |part: &str| ElementId::Name(format!("agents-row-{part}-{id}").into());
    Some(
        div()
            .h(px(18.))
            .pl(px(42.))
            .pr_3()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .children(agent.control.background.then(|| {
                mark(background_icon(), "Background")
                    .flex_none()
                    .id(eid("background"))
                    .tooltip(|window, cx| {
                        gpui_component::tooltip::Tooltip::new(
                            "Works for the agent that started it. Its composer is closed.",
                        )
                        .build(window, cx)
                    })
            }))
            .children(controller.map(|(controller, name)| {
                let tip = SharedString::from(format!("Controlled by {name}. Click to go to it."));
                mark(controlled_icon(), format!("Controlled by {name}"))
                    .id(eid("controller"))
                    .cursor_pointer()
                    .hover(|this| this.bg(theme::hover()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.go_to_agent(controller, cx);
                    }))
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
            }))
            .into_any_element(),
    )
}

/// The line at the head of a chat: that the agent is in the background, who controls it, how many
/// messages wait for it, and **Take over**. `None` for an agent with nothing of this to say.
pub(super) fn head_line(
    app: &AppState,
    agent: AgentId,
    view: &ConversationView,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let record = app.teams_agent(agent, cx)?;
    let background = record.control.background;
    let controller = app
        .controller_of(record)
        .map(|it| (it.id, it.name.clone(), it.title_or_handle().to_string()));
    let waiting = waiting_label(record.control.waiting);
    if !background && controller.is_none() && waiting.is_none() {
        return None;
    }

    let size = theme::font(theme::Family::Conversation, theme::Role::Label);
    let says = match (background, controller.is_some()) {
        (true, true) => Some("Background agent, controlled by"),
        (true, false) => Some("Background agent"),
        (false, true) => Some("Controlled by"),
        (false, false) => None,
    };
    Some(
        div()
            .h(px(28.))
            .pl_3()
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .border_b_1()
            .border_color(theme::border())
            .text_size(size)
            .text_color(theme::text_muted())
            .debug_selector(|| "lineage-line".into())
            .children(says.map(|says| {
                let icon = match background {
                    true => background_icon(),
                    false => controlled_icon(),
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .child(icon.with_size(Size::XSmall).text_color(theme::text_muted()))
                    .child(says)
            }))
            .children(controller.map(|(controller, name, title)| {
                elided_with(
                    view.eid("lineage-controller"),
                    name,
                    format!("Go to {title}"),
                    theme::accent(),
                    size,
                )
                .flex_initial()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_agent(controller, cx)))
            }))
            .child(div().flex_1().min_w(px(0.)))
            .children(waiting.map(|waiting| {
                mono(waiting, theme::text_muted())
                    .flex_none()
                    .pr_3()
                    .text_size(theme::font(
                        theme::Family::Conversation,
                        theme::Role::Meta,
                    ))
            }))
            .children(background.then(|| {
                div()
                    .flex_none()
                    .debug_selector(|| "lineage-take-over".into())
                    .child(ghost_button(
                        view.eid("take-over"),
                        None,
                        "Take over",
                        cx.listener(move |this, _, _, cx| {
                            this.set_agent_background(agent, false, cx)
                        }),
                    ))
            }))
            .into_any_element(),
    )
}

/// What the composer of a background agent draws in place of its field.
pub(super) fn closed_composer(
    app: &AppState,
    agent: AgentId,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let record = app.teams_agent(agent, cx)?;
    if !record.control.background {
        return None;
    }
    let whom = match app.controller_of(record) {
        Some(controller) => controller.name.clone(),
        None => "another agent".to_string(),
    };
    Some(
        div()
            .px_2()
            .py_1p5()
            .flex()
            .flex_none()
            .debug_selector(|| "composer-closed".into())
            .child(
                mono(
                    format!("This agent works for {whom}. Take over to write to it."),
                    theme::disabled_text(),
                )
                .text_size(theme::font(
                    theme::Family::Conversation,
                    theme::Role::Label,
                )),
            )
            .into_any_element(),
    )
}

/// Who wrote a turn that another agent sent: the head of its row in the transcript.
pub(super) fn sender(name: &str) -> AnyElement {
    div()
        .pb_1()
        .flex()
        .items_center()
        .gap_1p5()
        .debug_selector(|| "mail-sender".into())
        .child(
            controlled_icon()
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        )
        .child(
            mono(name.to_string(), theme::text())
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(
                    theme::Family::Conversation,
                    theme::Role::Label,
                )),
        )
        .child(
            div()
                .flex_none()
                .text_size(theme::font(
                    theme::Family::Conversation,
                    theme::Role::Meta,
                ))
                .text_color(theme::text_faint())
                .child("agent message"),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubiq_proto::ids::SessionId;
    use kubiq_proto::work::{Activity, AgentControl, AgentLease};

    fn agent(control: AgentControl) -> WorkAgent {
        WorkAgent {
            id: AgentId::generate(),
            session: SessionId::generate(),
            task: None,
            parent: Some(AgentId::generate()),
            name: "claude 2".to_string(),
            title: None,
            definition: None,
            summary: None,
            activity: Activity::Thinking,
            branch: String::new(),
            tokens: 0.0,
            harness: "Claude Code".to_string(),
            account: String::new(),
            model: String::new(),
            context_pct: 0,
            persistent: false,
            accept_all: false,
            restorable: false,
            debug_dump: None,
            run_dir: None,
            config_dir: None,
            control,
            thread: Vec::new(),
        }
    }

    fn labels(rows: &[LineageRow]) -> Vec<&str> {
        rows.iter().map(|row| row.label.as_str()).collect()
    }

    /// The menu lists the approvals that still have time, and one that ended gives no row.
    #[test]
    fn the_menu_lists_live_approvals_and_revoke() {
        let lease = |what: &str, until| AgentLease {
            what: what.to_string(),
            to: None,
            until,
        };
        let held = agent(AgentControl {
            leases: vec![lease("Start agents", 6_000_000), lease("Old", 999)],
            ..Default::default()
        });
        let rows = menu_rows(&held, None, false, 1_000);
        assert_eq!(labels(&rows), ["", "Start agents", "Revoke approvals"]);
        assert_eq!(rows[1].detail.as_deref(), Some("1 h 40 min left"));
        assert_eq!(rows[1].verb, None, "a line to read");
        assert_eq!(rows[2].verb, Some(LineageVerb::Revoke));
        assert!(menu_rows(&held, None, false, 7_000_000).is_empty());
        let rows = menu_rows(&held, None, true, 7_000_000);
        assert_eq!(labels(&rows), ["", "Stop family"]);

        let limited = agent(AgentControl {
            budget: Some(kubiq_proto::work::AgentBudget {
                step: 5_000_000,
                limit: 5_000_000,
                spent: 1_200_000,
                stopped: false,
            }),
            ..Default::default()
        });
        let rows = menu_rows(&limited, None, false, 0);
        assert_eq!(rows[1].detail.as_deref(), Some("1.2M of 5.0M"));
    }

    /// Take over does not need the parent, because it opens a composer. Give back names it.
    #[test]
    fn take_over_and_give_back_are_one_row() {
        let background = agent(AgentControl {
            background: true,
            ..Default::default()
        });
        let rows = menu_rows(&background, None, false, 0);
        assert_eq!(labels(&rows), ["", "Take over"]);
        assert_eq!(rows[1].verb, Some(LineageVerb::Background(false)));

        let taken = agent(AgentControl::default());
        let rows = menu_rows(&taken, Some("boss"), false, 0);
        assert_eq!(labels(&rows), ["", "Give back to boss"]);
        assert_eq!(rows[1].verb, Some(LineageVerb::Background(true)));
        assert!(
            menu_rows(&taken, None, false, 0).is_empty(),
            "nobody to give it to"
        );
    }

    #[test]
    fn time_left_rounds_up() {
        assert_eq!(time_left(1), "1 min left");
        assert_eq!(time_left(900_000), "15 min left");
        assert_eq!(time_left(7_200_000), "2 h left");
    }
}
