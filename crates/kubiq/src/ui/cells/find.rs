//! Find in a cell document (⌘F): a bar over the body's top-right corner, the same facets and keys
//! as the Markdown view's (`ui::mdview::search`). It searches what the viewer gives it, not the
//! drawn rows — the rows are virtualised, so most of them are not drawn. Next and previous scroll
//! the list to the hit's row; the rows read their own hits back ([`prose_find`], [`find_marks`])
//! and highlight them, the current one in its own colour.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use kubiq_md::{FindOptions, Match};

use super::page::{Key, Section, page};
use super::{keys, output};
use crate::app::AppState;
use crate::theme::{self, Family, Role};
use crate::ui::mdview::search::{self as md_search, Find, MdFindClose, MdFindNext, MdFindPrev};
use crate::ui::{eid, handler, kit};

/// Which part of a section a hit is in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Spot {
    /// A Markdown section.
    Prose(Section),
    /// A cell's source: the runbook's command, the notebook's code.
    Source(Section),
    /// The cell's (or run box's) output `n`.
    Output(Section, usize),
}

/// One hit: its list row, its place, and its index among the hits of that place.
#[derive(Clone, Debug)]
pub struct Hit {
    pub row: usize,
    pub spot: Spot,
    pub nth: usize,
    /// A prose hit's match in its section's Markdown document.
    pub prose: Option<Match>,
}

/// Adds the hits of `text` at `spot`.
pub fn plain_hits(
    row: usize,
    spot: Spot,
    text: &str,
    query: &str,
    options: FindOptions,
    hits: &mut Vec<Hit>,
) {
    for nth in 0..kubiq_md::matches_in(text, query, options).len() {
        hits.push(Hit {
            row,
            spot,
            nth,
            prose: None,
        });
    }
}

/// Adds the hits of a Markdown section.
pub fn prose_hits(
    row: usize,
    section: Section,
    doc: &kubiq_md::Document,
    query: &str,
    options: FindOptions,
    hits: &mut Vec<Hit>,
) {
    for (nth, m) in doc.find(query, options).into_iter().enumerate() {
        hits.push(Hit {
            row,
            spot: Spot::Prose(section),
            nth,
            prose: Some(m),
        });
    }
}

/// The tab's find state.
#[derive(Default)]
pub struct FindState {
    pub(super) open: bool,
    options: FindOptions,
    input: Option<Entity<InputState>>,
    _watch: Option<Subscription>,
    /// A hash of what `hits` was computed from.
    stamp: Option<u64>,
    hits: Vec<Hit>,
    current: Option<usize>,
    /// A new query or facet: the next refresh lands on the first hit.
    fresh: bool,
}

impl FindState {
    fn input(&self) -> Option<Entity<InputState>> {
        self.input.clone()
    }

    /// The field, while the bar is open: when it has the keyboard, the cell letters type into it.
    fn typing_input(&self) -> Option<Entity<InputState>> {
        self.input.clone().filter(|_| self.open)
    }

    fn position(&self, query: &str) -> String {
        match (query.trim().is_empty(), self.hits.len(), self.current) {
            (true, _, _) => String::new(),
            (false, 0, _) => "no matches".into(),
            (false, n, Some(c)) => format!("{} of {n}", c + 1),
            (false, n, None) => format!("{n} matches"),
        }
    }
}

/// Open the bar (the field is made on first use) and put the caret in it.
pub fn open_find(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let input = match page(cx, key).find.input.clone() {
        Some(input) => input,
        None => {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find\u{2026}"));
            let k = key.clone();
            let watch = cx.subscribe(&input, move |_this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    page(cx, &k).find.fresh = true;
                    cx.notify();
                }
            });
            let f = &mut page(cx, key).find;
            f.input = Some(input.clone());
            f._watch = Some(watch);
            input
        }
    };
    let f = &mut page(cx, key).find;
    if !f.open {
        f.open = true;
        f.fresh = true;
        f.stamp = None;
    }
    input.update(cx, |state, cx| state.focus(window, cx));
    cx.notify();
}

/// Close the bar, drop the highlights, hand the keyboard back to the tab.
pub fn close_find(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let f = &mut page(cx, key).find;
    f.open = false;
    f.hits.clear();
    f.current = None;
    f.stamp = None;
    if let Some(focus) = page(cx, key).focus.clone() {
        window.focus(&focus, cx);
    }
    cx.notify();
}

/// Step to the next or previous hit, wrapping, and scroll its row into view.
pub fn find_step(key: &Key, forward: bool, cx: &mut Context<AppState>) {
    let tab = page(cx, key);
    let count = tab.find.hits.len();
    if !tab.find.open || count == 0 {
        return;
    }
    let next = match tab.find.current {
        None if forward => 0,
        None => count - 1,
        Some(c) if forward => md_search::next_match(c, count, true),
        Some(c) => md_search::prev_match(c, count, true),
    };
    tab.find.current = Some(next);
    let row = tab.find.hits[next].row;
    if let Some(list) = &tab.list {
        list.scroll_to_reveal_item(row);
    }
    cx.notify();
}

/// What a viewer's search depends on beside its own document: the query and its facets. `None`
/// while the bar is shut.
pub fn query(key: &Key, cx: &mut Context<AppState>) -> Option<(String, FindOptions)> {
    let f = &page(cx, key).find;
    if !f.open {
        return None;
    }
    let (input, options) = (f.input(), f.options);
    Some((text_of(input, cx), options))
}

/// Bring the hits up to date with what the frame draws. `stamp` covers everything `search` reads:
/// the search runs again only when it changed. A fresh query lands on its first hit.
pub fn refresh(
    key: &Key,
    stamp: u64,
    search: impl FnOnce(&mut Context<AppState>) -> Vec<Hit>,
    cx: &mut Context<AppState>,
) {
    if page(cx, key).find.stamp == Some(stamp) {
        return;
    }
    let hits = search(cx);
    let tab = page(cx, key);
    let f = &mut tab.find;
    f.stamp = Some(stamp);
    f.hits = hits;
    let fresh = std::mem::take(&mut f.fresh);
    f.current = match (fresh, f.hits.len()) {
        (_, 0) => None,
        (true, _) => Some(0),
        (false, n) => f.current.map(|c| c.min(n - 1)),
    };
    if fresh && let (Some(c), Some(list)) = (f.current, &tab.list) {
        list.scroll_to_reveal_item(f.hits[c].row);
    }
}

/// The current hit, if it is at `spot`: its index among the hits there.
fn current_at(f: &FindState, spot: Spot) -> Option<usize> {
    f.current
        .and_then(|c| f.hits.get(c))
        .filter(|h| h.spot == spot)
        .map(|h| h.nth)
}

/// The Markdown view's find state for Markdown `section`: its matches and its current one, for
/// `mdview::blocks::row` to highlight. `None` when the bar is shut or the section has no hit.
pub fn prose_find(key: &Key, section: Section, cx: &mut Context<AppState>) -> Option<Find> {
    let f = &page(cx, key).find;
    if !f.open {
        return None;
    }
    let spot = Spot::Prose(section);
    let matches: Vec<Match> = f
        .hits
        .iter()
        .filter(|h| h.spot == spot)
        .filter_map(|h| h.prose.clone())
        .collect();
    (!matches.is_empty()).then(|| Find::with_matches(matches, current_at(f, spot)))
}

/// What a command or a run box highlights, or `None` when the bar is shut or empty.
pub fn find_marks(key: &Key, spot: Spot, cx: &mut Context<AppState>) -> Option<output::Marks> {
    let query = {
        let f = &page(cx, key).find;
        if !f.open || f.hits.is_empty() {
            return None;
        }
        f.input.clone()
    }?
    .read(cx)
    .value()
    .to_string();
    let f = &page(cx, key).find;
    Some(output::Marks {
        query,
        options: f.options,
        current: current_at(f, spot),
    })
}

/// The bar, when open: the field, "3 of 17", the case and whole-word facets, previous, next, close.
pub fn find_bar(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let input = {
        let f = &page(cx, key).find;
        (f.input.clone().filter(|_| f.open)?, f.options)
    };
    let (input, options) = (input.0, input.1);
    let query = text_of(Some(input.clone()), cx);
    let position = page(cx, key).find.position(&query);
    let none = position == "no matches";
    let entity = cx.entity();
    let act = |k: &Key, f: fn(&Key, &mut Window, &mut Context<AppState>)| {
        let (entity, k) = (entity.clone(), k.clone());
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            let k = k.clone();
            handler(&entity, move |_this, window, cx| f(&k, window, cx))(window, cx)
        }
    };
    let (k1, k2, k3, k4, k5) = (
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
    );
    Some(
        div()
            .id(eid("cells-find", &key.1))
            .key_context(md_search::KEY_CONTEXT)
            .absolute()
            .top(px(8.))
            .right(px(16.))
            .h(px(30.))
            .flex()
            .items_center()
            .bg(theme::surface_raised())
            .border_l(px(theme::ACCENT_EDGE))
            .border_color(theme::accent())
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .text_size(theme::font(Family::Chrome, Role::Body))
            // The bar's keys (`MdFind > Input`), and the cell keys that would otherwise reach the
            // page from inside the field: Shift-Enter steps back, ⌘⏎ does nothing, Escape closes.
            .on_action(cx.listener(move |_this, _: &MdFindNext, _w, cx| find_step(&k1, true, cx)))
            .on_action(cx.listener(move |_this, _: &MdFindPrev, _w, cx| find_step(&k2, false, cx)))
            .on_action(
                cx.listener(move |_this, _: &keys::RunAdvance, _w, cx| find_step(&k3, false, cx)),
            )
            .on_action(cx.listener(|_this, _: &keys::RunInPlace, _w, _cx| {}))
            .on_action(
                cx.listener(move |_this, _: &MdFindClose, window, cx| close_find(&k4, window, cx)),
            )
            .on_action(
                cx.listener(move |_this, _: &keys::CommandMode, window, cx| {
                    close_find(&k5, window, cx)
                }),
            )
            .child(
                div()
                    .w(px(200.))
                    .px_1()
                    .child(Input::new(&input).appearance(false)),
            )
            .child(
                div()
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
                "cells-find-case",
                "Aa",
                "Match case",
                options.case_sensitive,
                act(key, toggle_case),
            ))
            .child(md_search::facet(
                "cells-find-word",
                "W",
                "Whole word",
                options.whole_word,
                act(key, toggle_word),
            ))
            .child(kit::icon_button_if(
                "cells-find-prev",
                IconName::ChevronUp,
                "Previous match",
                true,
                act(key, |k, _w, cx| find_step(k, false, cx)),
            ))
            .child(kit::icon_button_if(
                "cells-find-next",
                IconName::ChevronDown,
                "Next match",
                true,
                act(key, |k, _w, cx| find_step(k, true, cx)),
            ))
            .child(kit::icon_button_if(
                "cells-find-close",
                Icon::new(IconName::Close).with_size(Size::XSmall),
                "Close",
                true,
                act(key, close_find),
            ))
            .into_any_element(),
    )
}

/// The bar's "Aa": match case, then search again from the first hit.
fn toggle_case(key: &Key, _window: &mut Window, cx: &mut Context<AppState>) {
    let f = &mut page(cx, key).find;
    f.options.case_sensitive = !f.options.case_sensitive;
    f.fresh = true;
    cx.notify();
}

/// The bar's "W": whole words, then search again from the first hit.
fn toggle_word(key: &Key, _window: &mut Window, cx: &mut Context<AppState>) {
    let f = &mut page(cx, key).find;
    f.options.whole_word = !f.options.whole_word;
    f.fresh = true;
    cx.notify();
}

/// What the field holds.
fn text_of(input: Option<Entity<InputState>>, cx: &gpui::App) -> String {
    input
        .map(|i| i.read(cx).value().to_string())
        .unwrap_or_default()
}

/// Whether the find field or the navigator's field has the keyboard: the cell letters type then.
pub fn typing(key: &Key, window: &Window, cx: &mut Context<AppState>) -> bool {
    let tab = page(cx, key);
    let (input, nav) = (
        tab.find.typing_input(),
        tab.nav.as_ref().map(|(n, _)| n.clone()),
    );
    input.is_some_and(|i| gpui::Focusable::focus_handle(i.read(cx), cx).is_focused(window))
        || nav.is_some_and(|n| n.read(cx).is_open())
}
