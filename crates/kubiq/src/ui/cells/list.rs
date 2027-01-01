//! The body of a cell document: its rows in a virtualised list (`gpui::list`), the scrollbar, the
//! minimap and the find bar around it.
//!
//! **Built once, drawn on demand.** A viewer lays its rows out once per change; each frame builds
//! only the rows on screen and an overdraw band, and every other row keeps the height the list
//! measured for it.

use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ListAlignment, ListOffset,
    ListState, ParentElement as _, Styled as _, Window, div, list, px,
};

use super::page::{Key, Page, backdrop, page};
use super::{find, minimap};
use crate::app::AppState;
use crate::ui::{eid, kit};

/// Pixels built past each edge of the viewport, so a scroll does not show a row appear.
const OVERDRAW: f32 = 300.;

/// The layouts built so far: each gets the next number as its serial, which is what a cache built
/// on its rows (the find's hits, the minimap's heights) is keyed by.
static SERIAL: AtomicU64 = AtomicU64::new(0);

pub fn serial() -> u64 {
    SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// The tab's list state; the list measures the rows it draws and keeps their heights.
pub fn list_state(tab: &mut Page) -> ListState {
    tab.list
        .get_or_insert_with(|| ListState::new(0, ListAlignment::Top, px(OVERDRAW)))
        .clone()
}

/// The rows of `new` that differ from `old`, as `ListState::splice` takes them: the range of old
/// rows to replace and how many new rows stand there. `None` when every row is the same.
pub fn changed(old: &[u64], new: &[u64]) -> Option<(Range<usize>, usize)> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[head..]
        .iter()
        .rev()
        .zip(new[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let range = head..old.len() - tail;
    let count = new.len() - head - tail;
    (!range.is_empty() || count > 0).then_some((range, count))
}

/// Brings the list from the rows `old` to the rows `new`, each row known by its signature: only
/// the rows that moved are spliced, so the others keep their measured height and the list keeps
/// the reader's place across rows added above it.
pub fn splice(state: &ListState, old: Option<&[u64]>, new: &[u64]) {
    match old.filter(|o| o.len() == state.item_count()) {
        Some(old) => {
            if let Some((range, count)) = changed(old, new) {
                state.splice(range, count);
            }
        }
        // No layout the list's rows were counted from: replace them all.
        None => state.reset(new.len()),
    }
}

/// A row that keeps its identity while its content changes: what it is, and what it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowKey {
    pub id: u64,
    pub content: u64,
}

/// [`splice`] for rows that keep their identity. Rows that came, went or moved are spliced; a row
/// whose content changed is measured again in its place. The row at the top of the view stays
/// there, whatever changed above or below it.
pub fn splice_keyed(state: &ListState, old: Option<&[RowKey]>, new: &[RowKey]) {
    let Some(old) = old.filter(|o| o.len() == state.item_count()) else {
        state.reset(new.len());
        return;
    };
    let ids = |rows: &[RowKey]| rows.iter().map(|r| r.id).collect::<Vec<_>>();
    let top = state.logical_scroll_top();
    let mut rest = new.len();
    let mut head = new.len();
    if let Some((range, count)) = changed(&ids(old), &ids(new)) {
        head = range.start;
        rest = new.len() - (range.start + count);
        state.splice(range.clone(), count);
        // The splice took the row the reader is on: follow it to where it stands now.
        if range.contains(&top.item_ix)
            && let Some(at) = new.iter().position(|r| r.id == old[top.item_ix].id)
        {
            state.scroll_to(ListOffset {
                item_ix: at,
                offset_in_item: top.offset_in_item,
            });
        }
    }
    let same_head = old.iter().zip(new).enumerate().take(head);
    let tail = rest.min(new.len() - head);
    let same_tail = (0..tail).map(|n| {
        let (o, w) = (old.len() - 1 - n, new.len() - 1 - n);
        (w, (&old[o], &new[w]))
    });
    for (ix, (o, n)) in same_head.chain(same_tail) {
        if o.content != n.content {
            state.remeasure_items(ix..ix + 1);
        }
    }
}

/// What the minimap shows of a layout: `stamp` covers the state `tones` reads.
pub struct Tones<F> {
    pub stamp: u64,
    pub tones: F,
}

/// The body around the list. `row` draws the row the list asks for, lazily, after the tab's own
/// draw has ended; `None` is a row with nothing to show. The gaps are padding: a root element's
/// margin is invisible to `gpui::list`.
pub fn body<F: FnOnce() -> Vec<gpui::Rgba>>(
    key: &Key,
    file_key: &str,
    serial: u64,
    tones: Tones<F>,
    row: impl Fn(&mut AppState, usize, &mut Window, &mut Context<AppState>) -> Option<AnyElement>
    + 'static,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (state, mini) = {
        let tab = page(cx, key);
        (list_state(tab), tab.mini.clone())
    };
    let find_bar = find::find_bar(key, cx);
    let strip = minimap::shown(file_key, cx).then(|| {
        let tones = minimap::tones_for(&mini, serial, tones.stamp, tones.tones);
        minimap::strip(key, mini.clone(), state.clone(), tones, cx)
    });
    let bar = kit::scrollbar(
        eid("cells-body-bar", &key.1),
        &minimap::bar(&mini, serial, &state),
    );
    let under = backdrop(key, cx);
    let (view, rows, row) = (cx.entity(), state.item_count(), Rc::new(row));
    let column = div()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .relative()
        .flex()
        .flex_col()
        .child(
            list(state, move |ix, window, cx| {
                let drawn = view.update(cx, |this, cx| row(this, ix, window, cx));
                let Some(drawn) = drawn else {
                    return div().into_any_element();
                };
                div()
                    .w_full()
                    .px_3()
                    .when(ix == 0, |d| d.pt_2())
                    .map(|d| if ix + 1 == rows { d.pb_2() } else { d.pb_1p5() })
                    .child(drawn)
                    .into_any_element()
            })
            .flex_1()
            .min_h(px(0.)),
        )
        .child(under)
        .child(bar)
        .children(find_bar);
    div()
        .id(eid("cells-body", &key.1))
        .flex_1()
        .min_h(px(0.))
        .relative()
        .flex()
        .flex_row()
        .child(column)
        .children(strip)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(rows: &[(u64, u64)]) -> Vec<RowKey> {
        rows.iter()
            .map(|(id, content)| RowKey {
                id: *id,
                content: *content,
            })
            .collect()
    }

    #[test]
    fn only_the_rows_that_moved_are_spliced() {
        assert_eq!(changed(&[1, 2, 3], &[1, 2, 3]), None);
        assert_eq!(changed(&[1, 2, 3], &[1, 9, 2, 3]), Some((1..1, 1)));
        assert_eq!(changed(&[1, 2, 3], &[2, 1, 3]), Some((0..2, 2)));
    }

    #[test]
    fn the_row_the_reader_is_on_stays_at_the_top() {
        let state = ListState::new(4, ListAlignment::Top, px(0.));
        let old = rows(&[(1, 0), (2, 0), (3, 0), (4, 0)]);
        let at = |item_ix| ListOffset {
            item_ix,
            offset_in_item: px(7.),
        };
        state.scroll_to(at(2));
        // A row above it and a row below it changed: the place stays.
        let next = rows(&[(1, 1), (2, 0), (3, 0), (4, 1)]);
        splice_keyed(&state, Some(&old), &next);
        assert_eq!(state.logical_scroll_top().item_ix, 2);
        assert_eq!(state.logical_scroll_top().offset_in_item, px(7.));
        // Two rows inserted above it.
        let more = rows(&[(8, 0), (9, 0), (1, 1), (2, 0), (3, 0), (4, 1)]);
        splice_keyed(&state, Some(&next), &more);
        assert_eq!(state.logical_scroll_top().item_ix, 4);
        // The row itself moves down: the view follows it.
        let moved = rows(&[(8, 0), (9, 0), (1, 1), (2, 0), (4, 1), (3, 0)]);
        splice_keyed(&state, Some(&more), &moved);
        assert_eq!(state.logical_scroll_top().item_ix, 5);
        assert_eq!(state.logical_scroll_top().offset_in_item, px(7.));
    }

    #[test]
    fn a_list_with_other_rows_is_counted_again() {
        let state = ListState::new(9, ListAlignment::Top, px(0.));
        splice_keyed(&state, Some(&rows(&[(1, 0)])), &rows(&[(1, 0), (2, 0)]));
        assert_eq!(state.item_count(), 2);
    }
}
