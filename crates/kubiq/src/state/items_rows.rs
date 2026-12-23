//! The rows of a long list of work items. Only the rows on screen are drawn, so the list has its
//! rows as data, and its scroll is kept between two frames.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{ListAlignment, ListState, px};
use kubiq_proto::providers::{ItemRef, ItemView};

use crate::state::items::MyWork;

/// How far below the screen a list draws its rows.
const AHEAD: f32 = 400.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemsRow {
    /// The name of a group, and how many items it has.
    Head(&'static str, usize),
    /// What an empty group says.
    None(&'static str),
    Item(ItemRef),
    /// *Load more*. It draws nothing on the last page.
    More,
    Note(String),
    /// How many items the list has, over its first one.
    Count(String),
}

pub fn my_rows(work: &MyWork) -> Vec<ItemsRow> {
    let mut out = Vec::new();
    for (name, none, held) in [
        ("Active and mine", "Nothing active is yours.", &work.active),
        (
            "With a workspace on this machine",
            "No other item has a workspace here.",
            &work.here,
        ),
        (
            "Next",
            "Nothing proposed is yours or unassigned.",
            &work.next,
        ),
    ] {
        out.push(ItemsRow::Head(name, held.len()));
        if held.is_empty() {
            out.push(ItemsRow::None(none));
        }
        out.extend(items(held));
    }
    out.push(ItemsRow::More);
    out.push(ItemsRow::Note(
        "Done and dropped items are on the board.".into(),
    ));
    out
}

pub fn items<'a>(held: &'a [&ItemView]) -> impl Iterator<Item = ItemsRow> + 'a {
    held.iter().map(|view| ItemsRow::Item(view.re()))
}

/// The scroll of each list, by the list's name.
#[derive(Default)]
pub struct Scrolls(BTreeMap<String, Followed>);

/// The key and the rows of the last frame, and where the list is.
type Followed = ((u64, u64), Rc<Vec<ItemsRow>>, ListState);

impl Scrolls {
    /// The rows and the scroll of a list. A row that comes or goes does not move the others, so a
    /// refresh keeps the place.
    ///
    /// `make` runs only when `key` is another one than last time.
    pub fn follow(
        &mut self,
        name: &str,
        key: (u64, u64),
        make: impl FnOnce() -> Vec<ItemsRow>,
    ) -> (Rc<Vec<ItemsRow>>, ListState) {
        let Some((last, held, state)) = self.0.get_mut(name) else {
            let rows = make();
            let state = ListState::new(rows.len(), ListAlignment::Top, px(AHEAD));
            let rows = Rc::new(rows);
            self.0
                .insert(name.into(), (key, rows.clone(), state.clone()));
            return (rows, state);
        };
        if *last == key {
            return (held.clone(), state.clone());
        }
        *last = key;
        let rows = make();
        if **held != rows {
            let same = |(a, b): &(&ItemsRow, &ItemsRow)| a == b;
            let before = held.iter().zip(&rows).take_while(same).count();
            let most = held.len().min(rows.len()) - before;
            let after = held.iter().rev().zip(rows.iter().rev());
            let after = after.take(most).take_while(same).count();
            state.splice(before..held.len() - after, rows.len() - before - after);
            *held = Rc::new(rows);
        }
        (held.clone(), state.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(names: &[&str]) -> Vec<ItemsRow> {
        names
            .iter()
            .map(|name| ItemsRow::Note(name.to_string()))
            .collect()
    }

    #[test]
    fn a_row_that_comes_in_above_keeps_the_place() {
        let mut held = Scrolls::default();
        let (_, state) = held.follow("a", (1, 0), || rows(&["1", "2", "3", "4"]));
        state.scroll_to(gpui::ListOffset {
            item_ix: 2,
            offset_in_item: px(5.),
        });
        let (now, state) = held.follow("a", (2, 0), || rows(&["0", "1", "2", "3", "4"]));
        assert_eq!((now.len(), state.item_count()), (5, 5));
        let top = state.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (3, px(5.)));
        let nexts = [&["0", "4"][..], &["4", "4", "4"], &[], &["1"]];
        for (at, next) in nexts.into_iter().enumerate() {
            let (now, state) = held.follow("a", (3, at as u64), || rows(next));
            assert_eq!(state.item_count(), now.len());
        }
        held.follow("a", (3, 3), || panic!("the rows are the same"));
    }
}
