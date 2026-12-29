//! An agent's canvas: its card in the transcript, and its tab.
//!
//! The card says what the canvas is and what its agent does. The tab has a toolbar, the page, the
//! state and the prompt line. The page is a web panel, so where this build has no embedded browser
//! the tab says that the page is in the external one, and everything else still works.
//!
//! What the clicks do is `app/canvas.rs`.

use std::hash::Hash;
use std::sync::Arc;

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Rgba, SharedString, Styled, Window, div, px,
};
use gpui_component::IconName;
use kubiq_proto::canvas::{CanvasRecord, CanvasRequest, CanvasState};
use kubiq_proto::work::AgentId;

use super::figure::{on, small};
use crate::app::AppState;
use crate::ext::panel::{ExtPanelSpec, register};
use crate::ext::{Registry, ids};
use crate::state::canvas::{Tab, neighbour};
use crate::state::settings::Status;
use crate::state::web_panel::BundleState;
use crate::state::{MenuId, Region};
use crate::theme::{self, Family, Role};
use crate::ui::kit::settings::{banner, inline_confirm};
use crate::ui::kit::strip::{StripItem, ToolStrip};
use crate::ui::kit::{
    KubiqIcon, Width, elided, ghost_button, loading, mono, primary_button_if, state_chip,
    text_field,
};
use crate::ui::viewer::{note, web};
use crate::ui::web_view;

/// The room for `12 of 34` between the two revision buttons.
const REVISION_WIDTH: f32 = 72.0;

/// What changes the height of a card.
pub(super) fn shape(record: &CanvasRecord) -> impl Hash {
    let failed = match &record.state {
        CanvasState::Failed { reason } => reason.len() + 1,
        _ => 0,
    };
    (record.title.len(), record.status.len(), failed)
}

/// The state in a word, with its colour.
fn state_word(state: &CanvasState) -> (&'static str, Rgba) {
    match state {
        CanvasState::Working => ("Working", theme::accent()),
        CanvasState::Idle => ("Ready", theme::success()),
        CanvasState::Failed { .. } => ("Failed", theme::danger()),
        CanvasState::Closed => ("Closed", theme::text_faint()),
    }
}

/// How many messages wait for the agent, when some do.
fn waiting(record: &CanvasRecord) -> Option<String> {
    match record.waiting {
        0 => None,
        1 => Some("1 message waits".to_string()),
        many => Some(format!("{many} messages wait")),
    }
}

/// How many revisions there are, and how many messages wait.
fn counts(record: &CanvasRecord) -> String {
    let revisions = match record.revisions.len() {
        0 => "no page yet".to_string(),
        1 => "1 revision".to_string(),
        many => format!("{many} revisions"),
    };
    match waiting(record) {
        None => revisions,
        Some(waiting) => format!("{revisions} \u{b7} {waiting}"),
    }
}

fn eid(prefix: &str, record: &CanvasRecord, part: &str) -> ElementId {
    ElementId::Name(format!("{prefix}-{}-{part}", record.id).into())
}

// ── The card ────────────────────────────────────────────────────

/// The canvas in the transcript.
pub(super) fn card(
    agent: AgentId,
    record: &Arc<CanvasRecord>,
    prefix: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let (word, colour) = state_word(&record.state);
    let failure = match &record.state {
        CanvasState::Failed { reason } => Some(reason.clone()),
        _ => None,
    };
    let label = theme::font(Family::Conversation, Role::Label);
    let line = |text: String, colour: Rgba| {
        div()
            .w_full()
            .line_clamp(3)
            .text_size(label)
            .text_color(colour)
            .child(text)
    };
    let act = |request: CanvasRequest| {
        let id = record.id.clone();
        on(&view, move |this, _, _| {
            this.ask_canvas(agent, &id, request.clone())
        })
    };
    let retry = failure.is_some().then(|| {
        ghost_button(
            eid(prefix, record, "retry"),
            Some(IconName::RefreshCw),
            "Retry",
            act(CanvasRequest::Retry),
        )
    });
    let id = record.id.clone();
    let open = ghost_button(
        eid(prefix, record, "open"),
        Some(IconName::ExternalLink),
        "Open",
        on(&view, move |this, _, cx| this.open_canvas(agent, &id, cx)),
    );
    let selector = format!("canvas-{}", record.id);
    div()
        .debug_selector(move || selector)
        .w_full()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .px_3()
        .py_2()
        .border_l_2()
        .border_color(match &record.state {
            CanvasState::Failed { .. } => theme::danger(),
            CanvasState::Closed => theme::border(),
            _ => theme::accent(),
        })
        .bg(theme::surface())
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(theme::font(Family::Conversation, Role::Body))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_strong())
                        .child(record.title.clone()),
                )
                .child(div().flex_none().child(state_chip(word, colour, 1.0)))
                .child(div().flex_1())
                .children(retry)
                // The interface serves the canvas on loopback, and a page serves nothing.
                .children((!crate::IN_PAGE).then_some(open)),
        )
        .children(failure.map(|reason| line(reason, theme::danger())))
        .when(!record.status.is_empty(), |card| {
            card.child(line(record.status.clone(), theme::text_muted()))
        })
        .child(
            mono(counts(record), theme::text_faint())
                .text_size(theme::font(Family::Conversation, Role::Meta)),
        )
        .into_any_element()
}

// ── The tab ─────────────────────────────────────────────────────

/// Registers the tab of a canvas.
pub fn panel(reg: &mut Registry<ExtPanelSpec>) {
    register(
        reg,
        ExtPanelSpec {
            id: ids::CANVAS_PANEL,
            title: |app, key, _| {
                let tab = app.canvases.tabs.get(key);
                tab.and_then(|tab| app.canvas_record(tab.agent, &tab.canvas))
                    .map_or("Canvas".into(), |record| record.title.clone().into())
            },
            render: tab,
            closed: Some(|app, key, _| app.closed_canvas(key)),
            home: Region::Centre,
        },
    );
}

fn tab(app: &AppState, key: &str, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(tab) = app.canvases.tabs.get(key) else {
        return note("This canvas is closed.", theme::text_faint());
    };
    let Some(record) = app.canvas_record(tab.agent, &tab.canvas) else {
        return note(
            "The conversation of this canvas is not in this window.",
            theme::text_faint(),
        );
    };
    let row = || {
        div()
            .flex_none()
            .w_full()
            .px_3()
            .py_1()
            .flex()
            .items_center()
    };
    div()
        .id(SharedString::from(key.to_string()))
        .debug_selector(|| "canvas-tab".into())
        .size_full()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(
            row()
                .border_b_1()
                .border_color(theme::border())
                .child(toolbar(app, key, tab, record, cx)),
        )
        .children(close_question(key, tab, cx).map(|question| row().child(question)))
        .children(trouble(key, tab, cx))
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .flex_col()
                .child(page(app, key, tab, record, cx)),
        )
        .child(
            div()
                .flex_none()
                .w_full()
                .px_3()
                .py_2()
                .flex()
                .flex_col()
                .gap_2()
                .border_t_1()
                .border_color(theme::border())
                .child(state_line(key, record, cx))
                .children(prompt(key, tab, record, window, cx)),
        )
        .into_any_element()
}

fn toolbar(
    app: &AppState,
    key: &str,
    tab: &Tab,
    record: &CanvasRecord,
    cx: &mut Context<AppState>,
) -> ToolStrip {
    let view = cx.entity();
    let run = |act: fn(&mut AppState, &str, &mut Context<AppState>)| {
        let key = key.to_string();
        on(&view, move |this, _, cx| act(this, &key, cx))
    };
    let live = tab.live();
    let closed = record.state == CanvasState::Closed;
    let working = record.state == CanvasState::Working;
    let place = record
        .revisions
        .iter()
        .position(|revision| revision.number == record.current);
    let revision = match place {
        Some(at) => format!("{} of {}", at + 1, record.revisions.len()),
        None => "no page".to_string(),
    };

    let items = [
        StripItem::button(
            "canvas-older",
            IconName::ChevronLeft,
            "Older revision",
            false,
            run(|this, key, _| this.step_canvas(key, -1)),
        )
        .enabled(neighbour(record, -1).is_some()),
        StripItem::element(
            "canvas-revision",
            REVISION_WIDTH,
            div()
                .w(px(REVISION_WIDTH))
                .flex()
                .justify_center()
                .child(mono(revision, theme::text_muted())),
        )
        .inline("Revision"),
        StripItem::button(
            "canvas-newer",
            IconName::ChevronRight,
            "Newer revision",
            false,
            run(|this, key, _| this.step_canvas(key, 1)),
        )
        .enabled(neighbour(record, 1).is_some()),
        StripItem::rule(),
        StripItem::button(
            "canvas-comment",
            KubiqIcon::BoardComment,
            match tab.comment_mode {
                true => "Stop commenting",
                false => "Comment on an element",
            },
            tab.comment_mode,
            run(|this, key, cx| this.toggle_canvas_comments(key, cx)),
        )
        .enabled(live && !closed),
        StripItem::button(
            "canvas-reload",
            IconName::RefreshCw,
            "Reload",
            false,
            run(|this, key, cx| this.reload_canvas(key, cx)),
        ),
        StripItem::rule(),
        StripItem::button(
            "canvas-pin",
            KubiqIcon::TabPin,
            "Pin to chat",
            tab.pinning.is_some(),
            run(|this, key, cx| this.pin_canvas(key, cx)),
        )
        .enabled(live && tab.pinning.is_none()),
        StripItem::button(
            "canvas-save",
            IconName::FolderOpen,
            "Save to project",
            false,
            run(|this, key, cx| this.canvas_action(key, CanvasRequest::Save, cx)),
        )
        .enabled(place.is_some()),
        StripItem::rule(),
        StripItem::button(
            "canvas-stop",
            KubiqIcon::ActionStop,
            "Stop the agent",
            false,
            run(|this, key, cx| this.canvas_action(key, CanvasRequest::Stop, cx)),
        )
        .enabled(working),
        StripItem::button(
            "canvas-close",
            IconName::CircleX,
            "Close canvas",
            false,
            run(|this, key, cx| this.confirm_close_canvas(key, true, cx)),
        )
        .enabled(!closed),
    ];

    // The window owns the state of the More panel, so that the page hides under it.
    let at = app
        .canvases
        .menu
        .as_ref()
        .filter(|(of, _)| of == key && app.workbench.open_menu == Some(MenuId::Canvas))
        .map(|(_, at)| *at);
    let (opened, dismissed, of) = (view.clone(), view.clone(), key.to_string());
    ToolStrip::new(format!("canvas-tools-{}", record.id))
        .items(items)
        .open_state(
            at,
            move |at, _, cx| {
                opened.update(cx, |this, cx| {
                    this.canvases.menu = Some((of.clone(), at));
                    this.open_menu(MenuId::Canvas, cx);
                })
            },
            move |_, cx| dismissed.update(cx, |this, cx| this.close_menu(cx)),
        )
}

/// The question that *Close canvas* asks. A closed canvas does not open again.
fn close_question(key: &str, tab: &Tab, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let view = cx.entity();
    let (yes, no) = (key.to_string(), key.to_string());
    tab.confirm_close.then(|| {
        inline_confirm(
            "canvas-close-confirm",
            "Stop the agent for good? The page stays.",
            "Close canvas",
            "Keep it",
            true,
            on(&view, move |this, _, cx| {
                this.canvas_action(&yes, CanvasRequest::Close, cx)
            }),
            on(&view, move |this, _, cx| {
                this.confirm_close_canvas(&no, false, cx)
            }),
        )
    })
}

/// What went wrong, over the page. The page itself can still work.
fn trouble(key: &str, tab: &Tab, cx: &mut Context<AppState>) -> Vec<AnyElement> {
    let mut shown = Vec::new();
    if tab.hung {
        shown.push(banner(
            "canvas-hung",
            Status::Warning,
            "The page does not answer. Press Reload to start it again.",
            None,
        ));
    }
    if let Some((status, text)) = &tab.notice {
        let key = key.to_string();
        shown.push(banner(
            "canvas-notice",
            *status,
            text,
            Some(Box::new(on(&cx.entity(), move |this, _, cx| {
                this.dismiss_canvas_notice(&key, cx)
            }))),
        ));
    }
    shown
}

/// The page, or what stands in its place.
fn page(
    app: &AppState,
    key: &str,
    tab: &Tab,
    record: &CanvasRecord,
    cx: &mut Context<AppState>,
) -> AnyElement {
    if let Some(reason) = &tab.failed {
        return centred(reason.clone(), theme::danger(), again(key, "Try again", cx));
    }
    if tab.doc.is_none() {
        return match (&record.state, record.revisions.is_empty()) {
            (CanvasState::Working, true) => div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(loading(
                    "canvas-writes",
                    Some("The agent writes the page\u{2026}"),
                ))
                .into_any_element(),
            (_, true) => note("This canvas has no page yet.", theme::text_faint()),
            (_, false) => web::loading("Loading the page\u{2026}", None, None, "loading the page"),
        };
    }
    for pack in tab.packs() {
        let bundle = app.web_panels.bundle(pack.app());
        match &bundle {
            BundleState::Ready { .. } => {}
            BundleState::Unavailable { reason } => {
                let text = format!(
                    "The {} library pack is not available. {reason}",
                    pack.name()
                );
                return centred(text, theme::danger(), again(key, "Try again", cx));
            }
            BundleState::Unknown | BundleState::Fetching { .. } => {
                return web::loading(
                    bundle
                        .unavailable("the canvas libraries")
                        .unwrap_or_else(|| "Loading the canvas libraries\u{2026}".into()),
                    web::fetched(&bundle),
                    bundle.fetching_file().map(str::to_string),
                    "downloading the canvas libraries",
                );
            }
        }
    }
    if !web_view::SUPPORTED {
        let key = key.to_string();
        return centred(
            "The canvas opens in your browser on this platform.",
            theme::text_faint(),
            ghost_button(
                "canvas-outside",
                Some(IconName::ExternalLink),
                "Open the page again",
                on(&cx.entity(), move |this, _, cx| {
                    this.show_canvas_outside(&key, cx)
                }),
            )
            .into_any_element(),
        );
    }
    let ready = tab.session.as_ref().is_some_and(|session| session.ready);
    ready
        .then(|| web_view::element(key))
        .flatten()
        .unwrap_or_else(|| web::loading("Starting\u{2026}", None, None, "starting the browser"))
}

/// A sentence with a button under it, in the middle of the page.
fn centred(text: impl Into<SharedString>, colour: Rgba, button: AnyElement) -> AnyElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .child(mono(text, colour).max_w_full().text_center())
        .child(button)
        .into_any_element()
}

fn again(key: &str, label: &'static str, cx: &mut Context<AppState>) -> AnyElement {
    let key = key.to_string();
    ghost_button(
        "canvas-again",
        Some(IconName::RefreshCw),
        label,
        on(&cx.entity(), move |this, _, cx| {
            this.reload_canvas(&key, cx)
        }),
    )
    .into_any_element()
}

/// What the agent does, over the prompt line.
fn state_line(key: &str, record: &CanvasRecord, cx: &mut Context<AppState>) -> AnyElement {
    let (word, colour) = state_word(&record.state);
    let (text, ink) = match &record.state {
        CanvasState::Failed { reason } => (reason.clone(), theme::danger()),
        _ => (record.status.clone(), theme::text_muted()),
    };
    let retry = matches!(record.state, CanvasState::Failed { .. }).then(|| {
        let key = key.to_string();
        small(ghost_button(
            "canvas-retry",
            None,
            "Retry",
            on(&cx.entity(), move |this, _, cx| {
                this.canvas_action(&key, CanvasRequest::Retry, cx)
            }),
        ))
        .w_auto()
    });
    let meta = theme::font(Family::Chrome, Role::Meta);
    div()
        .w_full()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_none().child(state_chip(word, colour, 1.0)))
        .child(elided(
            "canvas-status",
            text,
            ink,
            theme::font(Family::Chrome, Role::Label),
        ))
        .children(retry)
        .children(waiting(record).map(|waiting| {
            mono(waiting, theme::text_faint())
                .flex_none()
                .text_size(meta)
        }))
        .into_any_element()
}

/// The prompt line. A closed canvas has none, because no agent reads it.
fn prompt(
    key: &str,
    tab: &Tab,
    record: &CanvasRecord,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if record.state == CanvasState::Closed {
        return None;
    }
    let input = &tab.prompt.as_ref()?.input;
    let written = !input.read(cx).value().trim().is_empty();
    let key = key.to_string();
    let send = primary_button_if(
        "canvas-send",
        Some(IconName::ArrowUp),
        "Send",
        written,
        "Write a message first",
        on(&cx.entity(), move |this, window, cx| {
            this.send_canvas_prompt(&key, window, cx)
        }),
    );
    Some(
        div()
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .child(text_field("canvas-prompt", input, Width::Grow, window, cx))
            .child(send)
            .into_any_element(),
    )
}
