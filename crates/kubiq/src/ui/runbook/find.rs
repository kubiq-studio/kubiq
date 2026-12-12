//! Find in the runbook (⌘F): a bar over the body's top-right corner, the same facets and keys as
//! the Markdown view's (`ui::mdview::search`). It searches the parsed model, not the drawn rows —
//! the rows are virtualised, so most of them are not drawn: each prose section's Markdown
//! (`Document::find`), each command as its row shows it (`cell::shown_command`), and each run box
//! that is open in a cell that is not collapsed (`runs::run_shown`). Next and previous scroll the
//! list to the hit's row; the rows read their own hits back ([`prose_find`], [`find_marks`]) and
//! highlight them, the current one in its own colour.

use std::hash::{Hash, Hasher};

use gpui::Subscription;
use kubiq_md::{FindOptions, Match};

use super::*;
use crate::ui::mdview::search::{self as md_search, Find, MdFindClose, MdFindNext, MdFindPrev};

/// Where a hit is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Spot {
    /// A prose section (or an example fence), by block.
    Prose(usize),
    /// A cell's command, by the cell's block.
    Command(usize),
    /// A run box, by its `output` block.
    Run(usize),
}

/// One hit: its list row, its place, and its index among the hits of that place.
#[derive(Clone, Debug)]
pub(super) struct Hit {
    row: usize,
    spot: Spot,
    nth: usize,
    /// A prose hit's match in its section's Markdown document.
    prose: Option<Match>,
}

/// The tab's find state.
#[derive(Default)]
pub(super) struct FindState {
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
    pub(super) fn typing_input(&self) -> Option<Entity<InputState>> {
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
pub(super) fn open_find(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let input = match md_tab(cx, key).find.input.clone() {
        Some(input) => input,
        None => {
            let input =
                cx.new(|cx| InputState::new(window, cx).placeholder("Find in runbook\u{2026}"));
            let k = key.clone();
            let watch = cx.subscribe(&input, move |_this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    md_tab(cx, &k).find.fresh = true;
                    cx.notify();
                }
            });
            let f = &mut md_tab(cx, key).find;
            f.input = Some(input.clone());
            f._watch = Some(watch);
            input
        }
    };
    let f = &mut md_tab(cx, key).find;
    if !f.open {
        f.open = true;
        f.fresh = true;
        f.stamp = None;
    }
    input.update(cx, |state, cx| state.focus(window, cx));
    cx.notify();
}

/// Close the bar, drop the highlights, hand the keyboard back to the tab.
pub(super) fn close_find(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    let f = &mut md_tab(cx, key).find;
    f.open = false;
    f.hits.clear();
    f.current = None;
    f.stamp = None;
    if let Some(focus) = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone()) {
        window.focus(&focus, cx);
    }
    cx.notify();
}

/// Step to the next or previous hit, wrapping, and scroll its row into view.
pub(super) fn find_step(key: &Key, forward: bool, cx: &mut Context<AppState>) {
    let tab = md_tab(cx, key);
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

/// Bring the hits up to date with what the frame draws. Only while the bar is open; a fresh query
/// lands on its first hit.
pub(super) fn refresh(
    key: &Key,
    parsed: &Parsed,
    layout: &Layout,
    unsaved: bool,
    cx: &mut Context<AppState>,
) {
    let (open, input, options, last) = {
        let f = &md_tab(cx, key).find;
        (f.open, f.input(), f.options, f.stamp)
    };
    if !open {
        return;
    }
    let query = text_of(input, cx);
    let tab = runbooks(cx).tabs.get(key);
    let stamp = {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        parsed.generation.hash(&mut h);
        // The rows themselves: an open editor adds or replaces one, and moves the indices.
        layout.serial.hash(&mut h);
        query.hash(&mut h);
        (options.case_sensitive, options.whole_word).hash(&mut h);
        unsaved.hash(&mut h);
        if let Some(t) = tab {
            let mut shut: Vec<&String> = t.shut.iter().collect();
            shut.sort();
            shut.hash(&mut h);
            let mut code: Vec<&String> = t.code_shut.iter().collect();
            code.sort();
            code.hash(&mut h);
            let mut runs: Vec<(&String, &bool)> = t.runs_open.iter().collect();
            runs.sort();
            runs.hash(&mut h);
            let mut got: Vec<&(String, u64)> = t
                .excerpts
                .iter()
                .filter(|(_, v)| v.is_some())
                .map(|(k, _)| k)
                .collect();
            got.sort();
            got.hash(&mut h);
            t.snapshot.as_ref().map(|s| s.rev.clone()).hash(&mut h);
            t.snapshot
                .as_ref()
                .map(|s| Rc::as_ptr(s) as usize)
                .hash(&mut h);
        }
        h.finish()
    };
    if last == Some(stamp) {
        return;
    }
    let hits = if query.trim().is_empty() {
        Vec::new()
    } else {
        search(tab, parsed, layout, &query, options, unsaved)
    };
    let f = &mut md_tab(cx, key).find;
    f.stamp = Some(stamp);
    f.hits = hits;
    let fresh = std::mem::take(&mut f.fresh);
    f.current = match (fresh, f.hits.len()) {
        (_, 0) => None,
        (true, _) => Some(0),
        (false, n) => f.current.map(|c| c.min(n - 1)),
    };
    if fresh && let (Some(c), Some(list)) = (f.current, md_tab(cx, key).list.clone()) {
        let row = md_tab(cx, key).find.hits[c].row;
        list.scroll_to_reveal_item(row);
    }
}

/// Every hit, in row order: a prose section's in its order, a cell's command before its runs.
#[allow(clippy::type_complexity)]
fn search(
    tab: Option<&Tab>,
    parsed: &Parsed,
    layout: &Layout,
    query: &str,
    options: FindOptions,
    unsaved: bool,
) -> Vec<Hit> {
    let book = &parsed.book;
    let mut hits = Vec::new();
    let mut plain = |row: usize, spot: Spot, text: &str, hits: &mut Vec<Hit>| {
        for nth in 0..kubiq_md::matches_in(text, query, options).len() {
            hits.push(Hit {
                row,
                spot,
                nth,
                prose: None,
            });
        }
    };
    let shut = |cell: &str| tab.is_some_and(|t| t.shut.contains(cell));
    let run = |row: usize,
               i: usize,
               hits: &mut Vec<Hit>,
               plain: &mut dyn FnMut(usize, Spot, &str, &mut Vec<Hit>)| {
        if let Some(BlockKind::Fence(f)) = book.source.blocks.get(i).map(|b| &b.kind) {
            let of = f.attrs.as_ref().and_then(|a| a.get("cell")).unwrap_or("");
            let open = open_by_default(&layout.latest, of, i);
            if let Some(text) = run_shown(tab, i, f, open).1.searchable() {
                plain(row, Spot::Run(i), &text, hits);
            }
        }
    };
    for (row, item) in layout.rows.iter().enumerate() {
        match item {
            Row::Prose { block, doc } => {
                for (nth, m) in doc.find(query, options).into_iter().enumerate() {
                    hits.push(Hit {
                        row,
                        spot: Spot::Prose(*block),
                        nth,
                        prose: Some(m),
                    });
                }
            }
            Row::Cell { cell, runs, .. } => {
                let Some(cell) = book.cells.get(*cell) else {
                    continue;
                };
                if shut(&cell.id) {
                    continue;
                }
                let not_saved = tab.is_some_and(|t| not_saved(t, cell, unsaved));
                let snap = tab.and_then(|t| t.snapshot.as_deref());
                let shown = shown_command(cell, snap, not_saved);
                // A collapsed code block shows only its first lines: no hit in it.
                let code_shut = tab.is_some_and(|t| t.code_shut.contains(&cell.id));
                if !(code_shut && first_lines(&shown).is_some()) {
                    plain(row, Spot::Command(cell.block), &shown, &mut hits);
                }
                for &i in runs {
                    run(row, i, &mut hits, &mut plain);
                }
            }
            Row::Run { block } => {
                let of = match book.source.blocks.get(*block).map(|b| &b.kind) {
                    Some(BlockKind::Fence(f)) => f.attrs.as_ref().and_then(|a| a.get("cell")),
                    _ => None,
                };
                if !of.is_some_and(shut) {
                    run(row, *block, &mut hits, &mut plain);
                }
            }
            Row::Editor | Row::First => {}
        }
    }
    hits
}

/// The current hit, if it is at `spot`: its index among the hits there.
fn current_at(f: &FindState, spot: Spot) -> Option<usize> {
    f.current
        .and_then(|c| f.hits.get(c))
        .filter(|h| h.spot == spot)
        .map(|h| h.nth)
}

/// The Markdown view's find state for prose section `block`: its matches and its current one, for
/// `mdview::blocks::row` to highlight. `None` when the bar is shut or the section has no hit.
pub(super) fn prose_find(key: &Key, block: usize, cx: &mut Context<AppState>) -> Option<Find> {
    let f = &md_tab(cx, key).find;
    if !f.open {
        return None;
    }
    let spot = Spot::Prose(block);
    let matches: Vec<Match> = f
        .hits
        .iter()
        .filter(|h| h.spot == spot)
        .filter_map(|h| h.prose.clone())
        .collect();
    (!matches.is_empty()).then(|| Find::with_matches(matches, current_at(f, spot)))
}

/// What a command or a run box highlights, or `None` when the bar is shut or empty.
pub(super) fn find_marks(
    key: &Key,
    spot: Spot,
    cx: &mut Context<AppState>,
) -> Option<output::Marks> {
    let query = {
        let f = &md_tab(cx, key).find;
        if !f.open || f.hits.is_empty() {
            return None;
        }
        f.input.clone()
    }?
    .read(cx)
    .value()
    .to_string();
    let f = &md_tab(cx, key).find;
    Some(output::Marks {
        query,
        options: f.options,
        current: current_at(f, spot),
    })
}

/// The bar, when open: the field, "3 of 17", the case and whole-word facets, previous, next, close.
pub(super) fn find_bar(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let input = {
        let f = &md_tab(cx, key).find;
        (f.input.clone().filter(|_| f.open)?, f.options)
    };
    let (input, options) = (input.0, input.1);
    let query = text_of(Some(input.clone()), cx);
    let position = md_tab(cx, key).find.position(&query);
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
            .id(eid("rb-find", &key.1))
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
                "rb-find-case",
                "Aa",
                "Match case",
                options.case_sensitive,
                act(key, toggle_case),
            ))
            .child(md_search::facet(
                "rb-find-word",
                "W",
                "Whole word",
                options.whole_word,
                act(key, toggle_word),
            ))
            .child(kit::icon_button_if(
                "rb-find-prev",
                IconName::ChevronUp,
                "Previous match",
                true,
                act(key, |k, _w, cx| find_step(k, false, cx)),
            ))
            .child(kit::icon_button_if(
                "rb-find-next",
                IconName::ChevronDown,
                "Next match",
                true,
                act(key, |k, _w, cx| find_step(k, true, cx)),
            ))
            .child(kit::icon_button_if(
                "rb-find-close",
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
    let f = &mut md_tab(cx, key).find;
    f.options.case_sensitive = !f.options.case_sensitive;
    f.fresh = true;
    cx.notify();
}

/// The bar's "W": whole words, then search again from the first hit.
fn toggle_word(key: &Key, _window: &mut Window, cx: &mut Context<AppState>) {
    let f = &mut md_tab(cx, key).find;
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
