//! `Timeline`: what happened, on a line with a mark for each entry.
//!
//! With a height or with `fill` it scrolls by itself and draws only what is on screen. With neither
//! it is as high as its entries, and draws the first or the last hundred of them.

use std::cell::RefCell;
use std::rc::Rc;

use crate::state::a2ui::data;
use crate::state::a2ui::transient::Memo;
use crate::theme::{self, Role};
use crate::ui::a2ui::registry::{Emit, ExtCtx};
use crate::ui::a2ui::tone::tone;
use crate::ui::eid2;
use crate::ui::kit::status_dot;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, FollowMode, InteractiveElement, IntoElement, ListAlignment, ListState,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, div, list, px,
};
use serde_json::{Value, json};

use super::DRAWN;
use super::parts::{
    clip, context, field, fixed, font, icon, id, left_out, line, rail, row, small, title, wrapped,
};

/// The entries as the surface has them, and the characters of the longest time.
struct Entries {
    given: Vec<Value>,
    time: usize,
}

impl Entries {
    fn read(given: &Value) -> Self {
        let given = given.as_array().cloned().unwrap_or_default();
        let time = given
            .iter()
            .map(|entry| field(entry, "time").chars().count())
            .max()
            .unwrap_or(0)
            .min(11);
        Self { given, time }
    }
}

/// Where the list is scrolled to, and the entries that it was made for.
#[derive(Default)]
struct Place(RefCell<Option<(ListState, Rc<Entries>, bool)>>);

impl Place {
    /// The state of the list for these entries. What a reader looks at stays where it is.
    fn at(&self, entries: &Rc<Entries>, follow: bool) -> ListState {
        let mut held = self.0.borrow_mut();
        let mode = || match follow {
            true => FollowMode::Tail,
            false => FollowMode::Normal,
        };
        let Some((state, before, followed)) = held.as_mut() else {
            let state = ListState::new(entries.given.len(), ListAlignment::Top, px(200.));
            state.set_follow_mode(mode());
            *held = Some((state.clone(), entries.clone(), follow));
            return state;
        };
        if !Rc::ptr_eq(before, entries) {
            let (old, new) = (&before.given, &entries.given);
            let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
            let top = state.logical_scroll_top();
            state.splice(same..old.len(), new.len() - same);
            if !state.is_following_tail() {
                state.scroll_to(top);
            }
            *before = entries.clone();
        }
        if *followed != follow {
            state.set_follow_mode(mode());
            *followed = follow;
        }
        state.clone()
    }
}

pub fn draw(ext: &ExtCtx) -> AnyElement {
    let given = ext.value("items");
    let entries = ext.remembered::<Memo<Entries>>().get_from(
        ext.ctx.revision,
        |held| data::same_list(&held.given, &given),
        || Entries::read(&given),
    );
    let count = entries.given.len();
    let follow = ext.flag("follow");
    let key = SharedString::from(ext.key.to_string());
    let press = ext.event("onSelect");
    let bounded = ext.height().is_some() || ext.fills();
    let root = div()
        .flex()
        .flex_col()
        .when(ext.across, |this| this.w_full())
        .min_w(px(0.))
        .max_w_full()
        .overflow_hidden()
        .map(|this| match ext.height() {
            Some(height) => this.h(px(height)).flex_none(),
            None if ext.fills() => this.flex_1().min_h(px(0.)),
            None => this,
        });
    if count == 0 {
        return root
            .child(small("no entries", theme::text_faint(), Role::Meta).p_2())
            .into_any_element();
    }
    if bounded {
        let state = ext.remembered::<Place>().at(&entries, follow);
        let rows = move |index: usize, _: &mut gpui::Window, _: &mut gpui::App| {
            entry(&key, &entries, index, index + 1 == count, &press)
        };
        return root
            .relative()
            // Room for the bar, so it covers no end of a line.
            .pr_3p5()
            .child(
                list(state.clone(), rows)
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .py_2(),
            )
            .child(crate::ui::kit::list_scrollbar(ext.eid("bar"), &state))
            .into_any_element();
    }
    let over = count.saturating_sub(DRAWN);
    let shown = match follow {
        true => over..count,
        false => 0..count - over,
    };
    let (before, after) = match follow {
        true => (over, 0),
        false => (0, over),
    };
    let last = shown.end;
    root.children(left_out(before, "earlier entries").map(|this| this.px_2().pb_2()))
        .children(shown.map(|index| entry(&key, &entries, index, index + 1 == last, &press)))
        .children(left_out(after, "more entries").map(|this| this.px_2()))
        .into_any_element()
}

fn entry(
    key: &SharedString,
    entries: &Entries,
    index: usize,
    last: bool,
    press: &Option<Emit>,
) -> AnyElement {
    let item = entries.given.get(index).unwrap_or(&Value::Null);
    let named = field(item, "tone");
    let ink = match named.as_str() {
        "" | "default" => theme::text_muted(),
        named => tone(named).ink,
    };
    let mark = match icon(&field(item, "icon"), ink) {
        Some(icon) => icon.into_any_element(),
        None => status_dot(ink, theme::fade(ink, 0.2)).into_any_element(),
    };
    let text = clip(field(item, "text").trim_end(), 600);
    let is_fixed = item.get("mono").and_then(Value::as_bool) == Some(true);
    let time = line(&field(item, "time"));
    // Wide enough for the longest time in the fixed font, whose letters are 0.62 of its size.
    let wide = entries.time as f32 * f32::from(font(Role::Micro)) * 0.62 + 2.0;
    div()
        .id(eid2("space-entry", key, index))
        .flex()
        .w_full()
        .min_w(px(0.))
        .gap_2()
        .px_2()
        .when_some(press.clone(), |this, press| {
            let extra = context([
                ("id", json!(id(item, index))),
                ("index", json!(index)),
                ("item", item.clone()),
            ]);
            this.cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .on_click(move |_, window, cx| press(extra.clone(), window, cx))
        })
        .children((entries.time > 0).then(|| {
            fixed(time, theme::text_faint(), Role::Micro)
                .flex_none()
                .w(px(wide))
                .line_height(row())
        }))
        .child(rail(mark, (!last).then(theme::border)))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .when(!last, |this| this.pb_2p5())
                .child(wrapped(title(item), theme::text(), Role::Body, 2).line_height(row()))
                .children((!text.is_empty()).then(|| {
                    wrapped(text, theme::text_muted(), Role::Meta, 4)
                        .when(is_fixed, |this| this.font_family(theme::MONO_FONT))
                })),
        )
        .into_any_element()
}
