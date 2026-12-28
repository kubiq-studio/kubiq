//! Find in a chat transcript (⌘F, Ctrl+F off macOS): a strip at the top of the transcript, with
//! the same field, facets and keys as the Markdown view's (`ui::mdview::search`) and the runbook's.
//! What it searches, and how a hit is addressed, is `state::transcript_find`.
//!
//! The state is the slot's ([`TranscriptScroll::find`]), so a chat tab and its focus mode share one
//! bar. Next and previous ask the transcript to scroll the hit's row into view; each message row
//! paints its own hits through [`TranscriptScroll::mark_body`], the current one in its own colour.
//!
//! **⌘F opens this bar only while the keyboard is inside a conversation view.** It is bound under
//! the view's own key context, and again under `Conversation > Input` so it wins over the
//! composer field's own search.

use std::hash::{Hash as _, Hasher as _};

use gpui::{
    AppContext as _, Context, InteractiveElement as _, IntoElement as _, KeyBinding,
    ParentElement as _, Styled as _, Window, actions, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::app::AppState;
use crate::state::conversation::{Conversation, TranscriptScroll};
use crate::state::transcript_find::position_label;
use crate::theme::{self, Family, Role};
use crate::ui::handler;
use crate::ui::kit;
use crate::ui::mdview::search::{self as md_search, MdFindClose, MdFindNext, MdFindPrev};

use super::ConversationView;

actions!(chat_find, [ChatFindOpen]);

/// The key context every conversation view carries.
pub const KEY_CONTEXT: &str = "Conversation";

/// The open key, for `app::install_key_bindings` to register after the library's own and after
/// the Markdown view's. The bar's own keys (Enter, Shift+Enter, Escape) are the Markdown find's,
/// under `MdFind > Input`.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        // `secondary` is Cmd on macOS and Ctrl elsewhere.
        KeyBinding::new(crate::ui::secondary!("f"), ChatFindOpen, Some(KEY_CONTEXT)),
        KeyBinding::new(
            crate::ui::secondary!("f"),
            ChatFindOpen,
            Some("Conversation > Input"),
        ),
        KeyBinding::new(crate::ui::secondary!("g"), MdFindNext, Some(KEY_CONTEXT)),
        KeyBinding::new(
            crate::ui::secondary!("shift-g"),
            MdFindPrev,
            Some(KEY_CONTEXT),
        ),
    ]
}

fn scroll(app: &AppState, slot: usize) -> Option<&TranscriptScroll> {
    app.transcript_scrolls.get(slot)
}

/// Open the bar (the field is made on first use) and put the caret in it.
pub fn open(app: &mut AppState, slot: usize, window: &mut Window, cx: &mut Context<AppState>) {
    let Some(s) = scroll(app, slot) else {
        return;
    };
    let existing = s.find.borrow().input.clone();
    let input = match existing {
        Some(input) => input,
        None => {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("Find in chat\u{2026}"));
            let watch = cx.subscribe(&input, move |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(s) = scroll(this, slot)
                {
                    s.find.borrow_mut().fresh = true;
                    cx.notify();
                }
            });
            let mut f = s.find.borrow_mut();
            f.input = Some(input.clone());
            f.watch = Some(watch);
            input
        }
    };
    {
        let mut f = s.find.borrow_mut();
        if !f.open {
            f.open = true;
            f.fresh = true;
            f.stamp = None;
        }
    }
    input.update(cx, |state, cx| {
        state.focus(window, cx);
        state.select_all(window, cx);
    });
    cx.notify();
}

/// Close the bar, drop the highlights, and give the keyboard back to the composer.
pub fn close(app: &mut AppState, slot: usize, window: &mut Window, cx: &mut Context<AppState>) {
    if let Some(s) = scroll(app, slot) {
        let mut f = s.find.borrow_mut();
        f.open = false;
        f.forget();
    }
    if let Some(composer) = app.column_inputs.get(slot).cloned() {
        composer.update(cx, |state, cx| state.focus(window, cx));
    }
    cx.notify();
}

/// Step to the next or previous hit, wrapping, and scroll its row into view.
pub fn step(app: &mut AppState, slot: usize, forward: bool, cx: &mut Context<AppState>) {
    let Some(s) = scroll(app, slot) else {
        return;
    };
    let mut f = s.find.borrow_mut();
    let count = f.hits.len();
    if !f.open || count == 0 {
        return;
    }
    let next = match f.current {
        None if forward => 0,
        None => count - 1,
        Some(c) if forward => md_search::next_match(c, count, true),
        Some(c) => md_search::prev_match(c, count, true),
    };
    f.current = Some(next);
    s.request(f.hits[next].block);
    cx.notify();
}

/// Bring the hits up to date with the transcript this frame draws. Only while the bar is open.
/// A fresh query lands on the newest hit — the one nearest the tail, where a chat reader is — and
/// a refresh caused by new text keeps the current hit.
pub fn refresh(
    scroll: &TranscriptScroll,
    conversation: &Conversation,
    visible: &[usize],
    tail: u64,
    cx: &gpui::App,
) {
    let mut f = scroll.find.borrow_mut();
    if !f.open {
        return;
    }
    let query = f
        .input
        .as_ref()
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_default();
    let stamp = {
        let mut h = std::hash::DefaultHasher::new();
        conversation.id.hash(&mut h);
        conversation.viewing_subagent().hash(&mut h);
        tail.hash(&mut h);
        query.hash(&mut h);
        (f.options.case_sensitive, f.options.whole_word).hash(&mut h);
        h.finish()
    };
    if f.stamp == Some(stamp) && !f.fresh {
        return;
    }
    f.stamp = Some(stamp);
    f.search(&conversation.blocks, visible, &query);
    let fresh = std::mem::take(&mut f.fresh);
    f.current = match (fresh, f.hits.len()) {
        (_, 0) => None,
        (true, n) => Some(n - 1),
        (false, n) => f.current.map(|c| c.min(n - 1)),
    };
    if fresh && let Some(c) = f.current {
        scroll.request(f.hits[c].block);
    }
}

/// The bar, when open: the field, "3 of 17", the case and whole-word facets, previous, next, close.
pub fn bar(
    app: &AppState,
    view: &ConversationView,
    cx: &mut Context<AppState>,
) -> Option<gpui::AnyElement> {
    let slot = view.slot;
    let (input, options, count, current) = {
        let f = scroll(app, slot)?.find.borrow();
        if !f.open {
            return None;
        }
        (f.input.clone()?, f.options, f.hits.len(), f.current)
    };
    let query = input.read(cx).value().to_string();
    let position = position_label(&query, count, current);
    let none = position == "no matches";
    let entity = cx.entity();
    let act = |f: fn(&mut AppState, usize, &mut Window, &mut Context<AppState>)| {
        let entity = entity.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            handler(&entity, move |this, window, cx| f(this, slot, window, cx))(window, cx)
        }
    };
    Some(
        div()
            .id(view.eid("find"))
            .key_context(md_search::KEY_CONTEXT)
            .flex_none()
            .w_full()
            .h(px(30.))
            .flex()
            .items_center()
            .bg(theme::surface_raised())
            .border_l(px(theme::ACCENT_EDGE))
            .border_color(theme::accent())
            .text_size(theme::font(Family::Chrome, Role::Body))
            .on_action(cx.listener(move |this, _: &MdFindNext, _w, cx| step(this, slot, true, cx)))
            .on_action(cx.listener(move |this, _: &MdFindPrev, _w, cx| step(this, slot, false, cx)))
            .on_action(
                cx.listener(move |this, _: &MdFindClose, window, cx| close(this, slot, window, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .px_1()
                    .child(Input::new(&input).appearance(false)),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(64.))
                    .px_1()
                    .text_color(if none {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(position),
            )
            .child(md_search::facet(
                "chat-find-case",
                "Aa",
                "Match case",
                options.case_sensitive,
                act(|this, slot, _w, cx| toggle(this, slot, true, cx)),
            ))
            .child(md_search::facet(
                "chat-find-word",
                "W",
                "Whole word",
                options.whole_word,
                act(|this, slot, _w, cx| toggle(this, slot, false, cx)),
            ))
            .child(kit::icon_button_if(
                "chat-find-prev",
                IconName::ChevronUp,
                "Previous match",
                true,
                act(|this, slot, _w, cx| step(this, slot, false, cx)),
            ))
            .child(kit::icon_button_if(
                "chat-find-next",
                IconName::ChevronDown,
                "Next match",
                true,
                act(|this, slot, _w, cx| step(this, slot, true, cx)),
            ))
            .child(kit::icon_button_if(
                "chat-find-close",
                Icon::new(IconName::Close).with_size(Size::XSmall),
                "Close",
                true,
                act(close),
            ))
            .into_any_element(),
    )
}

/// The bar's "Aa" (`case`) or "W": flip the facet, then search again.
fn toggle(app: &mut AppState, slot: usize, case: bool, cx: &mut Context<AppState>) {
    if let Some(s) = scroll(app, slot) {
        let mut f = s.find.borrow_mut();
        if case {
            f.options.case_sensitive = !f.options.case_sensitive;
        } else {
            f.options.whole_word = !f.options.whole_word;
        }
        f.fresh = true;
    }
    cx.notify();
}
