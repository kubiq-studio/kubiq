//! What can be done to a cell, and the `⋯` menu that lists it. The keys (`actions`) run the same
//! verbs.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Verb {
    RunAbove,
    RunFromHere,
    CodeAbove,
    CodeBelow,
    MarkdownAbove,
    MarkdownBelow,
    MoveUp,
    MoveDown,
    Duplicate,
    Copy,
    Cut,
    PasteAbove,
    PasteBelow,
    To(CellKind),
    Clear,
    Ask,
    Delete,
}

fn kind_word(kind: CellKind) -> &'static str {
    match kind {
        CellKind::Code => "Change to code",
        CellKind::Markdown => "Change to markdown",
        CellKind::Raw => "Change to raw",
    }
}

/// The rows of the menu. A row with no verb is a separator.
fn rows(
    at: usize,
    len: usize,
    kind: CellKind,
    outputs: bool,
    bound: bool,
) -> Vec<(kit::ContextItem, Option<Verb>)> {
    let item = |label: &'static str, icon: gpui_component::Icon, key: &'static str| {
        let item = kit::ContextItem::new(label).icon(icon);
        if key.is_empty() {
            item
        } else {
            item.detail(key)
        }
    };
    let only = |item: kit::ContextItem, when: bool| if when { item } else { item.disabled() };
    let line = || (kit::ContextItem::separator(), None);
    let mut rows = vec![
        (
            only(item("Run above", IconName::Play.into(), ""), at > 0),
            Some(Verb::RunAbove),
        ),
        (
            item("Run from here", IconName::Play.into(), ""),
            Some(Verb::RunFromHere),
        ),
        line(),
        (
            item("Code above", IconName::Plus.into(), "A"),
            Some(Verb::CodeAbove),
        ),
        (
            item("Code below", IconName::Plus.into(), "B"),
            Some(Verb::CodeBelow),
        ),
        (
            item("Markdown above", IconName::Plus.into(), ""),
            Some(Verb::MarkdownAbove),
        ),
        (
            item("Markdown below", IconName::Plus.into(), ""),
            Some(Verb::MarkdownBelow),
        ),
        line(),
        (
            only(item("Move up", IconName::ArrowUp.into(), "Alt-Up"), at > 0),
            Some(Verb::MoveUp),
        ),
        (
            only(
                item("Move down", IconName::ArrowDown.into(), "Alt-Down"),
                at + 1 < len,
            ),
            Some(Verb::MoveDown),
        ),
        (
            item("Duplicate", kit::KubiqIcon::ActionClone.into(), "Shift-D"),
            Some(Verb::Duplicate),
        ),
        (item("Copy", IconName::Copy.into(), "C"), Some(Verb::Copy)),
        (item("Cut", IconName::Minus.into(), "X"), Some(Verb::Cut)),
        (
            item("Paste below", IconName::Inbox.into(), "V"),
            Some(Verb::PasteBelow),
        ),
        line(),
    ];
    for (to, key) in [
        (CellKind::Code, "Y"),
        (CellKind::Markdown, "M"),
        (CellKind::Raw, "R"),
    ] {
        if to != kind {
            rows.push((
                kit::ContextItem::new(kind_word(to))
                    .icon(IconName::Replace)
                    .detail(key),
                Some(Verb::To(to)),
            ));
        }
    }
    rows.push(line());
    rows.push((
        only(
            kit::ContextItem::new("Clear outputs").icon(IconName::CircleX),
            outputs,
        ),
        Some(Verb::Clear),
    ));
    let ask = kit::ContextItem::new("Ask the bound agent\u{2026}").icon(IconName::Bot);
    rows.push((
        if bound {
            ask
        } else {
            ask.disabled()
                .tooltip("No agent is bound: pick one in the header")
        },
        Some(Verb::Ask),
    ));
    rows.push((
        kit::ContextItem::new("Delete")
            .icon(kit::KubiqIcon::ActionDelete)
            .detail("D, D"),
        Some(Verb::Delete),
    ));
    rows
}

/// The open menu of the tab, if any: a cell's, or the agent-run policy's.
pub(super) fn overlay(key: &Key, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let (menu, at) = view(cx, key).menu.clone()?;
    let cell = match menu {
        Menu::Policy => return Some(header::policy_menu(key, at, cx)),
        Menu::Cell(cell) => cell,
    };
    let rows = with_tab(cx, key, |t| {
        let n = t.index_of(&cell)?;
        let c = &t.cells[n];
        Some(rows(
            n,
            t.cells.len(),
            c.kind,
            !c.outputs.is_empty(),
            t.bound.is_some(),
        ))
    })
    .flatten()?;
    let verbs: Vec<Option<Verb>> = rows.iter().map(|(_, v)| *v).collect();
    let items = rows.into_iter().map(|(i, _)| i).collect();
    let entity = cx.entity();
    let (k1, k2) = (key.clone(), key.clone());
    Some(
        kit::context_menu(
            eid("nb-menu", &key.1),
            gpui::point(px(at.0), px(at.1)),
            items,
            ui::indexed(&entity, move |this, index, window, cx| {
                view(cx, &k1).menu = None;
                if let Some(Some(verb)) = verbs.get(index) {
                    act(this, &k1, &cell, *verb, window, cx);
                }
                cx.notify();
            }),
            handler(&entity, move |_this, _w, cx| {
                view(cx, &k2).menu = None;
                cx.notify();
            }),
        )
        .into_any_element(),
    )
}

/// Do `verb` to `cell`. Each request that depends on typed text sends it first
/// (`AppState::notebook_request`).
pub(super) fn act(
    this: &mut AppState,
    key: &Key,
    cell: &str,
    verb: Verb,
    window: &mut Window,
    cx: &mut Context<AppState>,
) {
    let Some((n, len)) = with_tab(cx, key, |t| Some((t.index_of(cell)?, t.cells.len()))).flatten()
    else {
        return;
    };
    let id = cell.to_string();
    match verb {
        Verb::RunAbove => {
            let range = RunRange::Above(id);
            this.notebook_request(key, NotebookRequest::ExecuteRange { range }, cx);
        }
        Verb::RunFromHere => {
            let range = RunRange::FromHere(id);
            this.notebook_request(key, NotebookRequest::ExecuteRange { range }, cx);
        }
        Verb::CodeAbove => this.notebook_insert(key, n, CellKind::Code, true, cx),
        Verb::CodeBelow => this.notebook_insert(key, n + 1, CellKind::Code, true, cx),
        Verb::MarkdownAbove => this.notebook_insert(key, n, CellKind::Markdown, true, cx),
        Verb::MarkdownBelow => this.notebook_insert(key, n + 1, CellKind::Markdown, true, cx),
        Verb::MoveUp | Verb::MoveDown => {
            if let Some(to) = moved(n, len, verb == Verb::MoveUp) {
                this.notebook_edit(key, vec![CellOp::Move { id, to }], cx);
            }
        }
        Verb::Duplicate => {
            this.notebook_request(key, NotebookRequest::Duplicate { cell: id }, cx);
        }
        Verb::Copy | Verb::Cut => {
            let cut = verb == Verb::Cut;
            if cut {
                editing::close(this, key, window, cx);
            }
            let cells = vec![id];
            this.notebook_request(key, NotebookRequest::Copy { cells, cut }, cx);
        }
        Verb::PasteAbove => {
            this.notebook_request(key, NotebookRequest::Paste { index: n }, cx);
        }
        Verb::PasteBelow => {
            this.notebook_request(key, NotebookRequest::Paste { index: n + 1 }, cx);
        }
        Verb::To(kind) => {
            this.notebook_edit(key, vec![CellOp::Kind { id, kind }], cx);
        }
        Verb::Clear => {
            this.notebook_edit(key, vec![CellOp::ClearOutputs { id: Some(id) }], cx);
        }
        Verb::Ask => cell::open_question(key, &id, window, cx),
        Verb::Delete => {
            editing::close(this, key, window, cx);
            this.notebook_edit(key, vec![CellOp::Delete { id }], cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_what_the_cell_can_do() {
        let verb = |rows: &[(kit::ContextItem, Option<Verb>)], v: Verb| {
            rows.iter()
                .find(|(_, x)| *x == Some(v))
                .map(|(item, _)| item.enabled)
        };
        let first = rows(0, 2, CellKind::Code, false, false);
        assert_eq!(verb(&first, Verb::MoveUp), Some(false));
        assert_eq!(verb(&first, Verb::MoveDown), Some(true));
        assert_eq!(verb(&first, Verb::Clear), Some(false));
        assert_eq!(verb(&first, Verb::Ask), Some(false));
        assert_eq!(verb(&first, Verb::To(CellKind::Code)), None);
        assert_eq!(verb(&first, Verb::To(CellKind::Raw)), Some(true));
        let last = rows(1, 2, CellKind::Markdown, true, true);
        assert_eq!(verb(&last, Verb::MoveDown), Some(false));
        assert_eq!(verb(&last, Verb::Ask), Some(true));
    }
}
