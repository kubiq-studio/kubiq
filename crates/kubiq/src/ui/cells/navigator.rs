//! The navigator of a cell document: the Markdown view's jump popover (`ui::mdview::outline`) over
//! the viewer's rows. It lists the headings and the cells in document order, a cell under the
//! heading above it, each cell with a status dot. The header's control (`N headings · M cells`)
//! opens it; a pick scrolls the list to the row and selects the cell. The entry for the section at
//! the top of the view is marked.

use std::rc::Rc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ListOffset, ListState, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use super::keys;
use super::page::{Key, nav_of, page};
use crate::app::AppState;
use crate::theme::{self, Family, Role};
use crate::ui::eid;
use crate::ui::mdview::outline::{Jump, JumpHooks};
use crate::ui::mdview::structure::Structure;
pub use crate::ui::mdview::structure::{Item, Mark, Target, Tone};

/// What a pick does beside the scroll: select the cell of the row, when the row is a cell.
pub type OnPick = Rc<dyn Fn(usize, &mut gpui::App)>;

/// The popover's host: a small entity per tab, because `JumpHooks` reaches its state through a
/// field of the entity that owns it. The window observes it and draws again when it changes.
pub struct Nav {
    jump: Jump,
    list: Option<ListState>,
    focus: Option<FocusHandle>,
    pick: Option<OnPick>,
    /// The layout `pick` was made for.
    serial: Option<u64>,
}

impl Nav {
    const HOOKS: JumpHooks<Nav> = JumpHooks {
        jump: |nav| &mut nav.jump,
        pick: |nav, target, _window, cx| {
            let Target::Block(row) = target;
            if let Some(list) = &nav.list {
                list.scroll_to(ListOffset {
                    item_ix: row,
                    offset_in_item: px(0.),
                });
            }
            if let Some(pick) = nav.pick.clone() {
                pick(row, cx);
            }
            cx.notify();
        },
        closed: |nav, window, cx| {
            if let Some(focus) = &nav.focus {
                window.focus(focus, cx);
            }
        },
    };

    pub fn is_open(&self) -> bool {
        self.jump.is_open()
    }
}

/// Opens the popover with the focus in its search field (Cmd/Ctrl-Shift-N). Nothing happens
/// before the first draw made the navigator.
pub fn open(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    if let Some(nav) = page(cx, key).nav.as_ref().map(|(n, _)| n.clone()) {
        nav.update(cx, |n, cx| Nav::HOOKS.open(n, window, cx));
    }
}

/// A document's places: its headings and its cells.
pub struct Places {
    items: Vec<Item>,
    current: Option<usize>,
}

impl Structure for Places {
    fn title(&self) -> &str {
        "headings or cells"
    }

    fn items(&self) -> &[Item] {
        &self.items
    }

    fn current(&self) -> Option<usize> {
        self.current
    }
}

impl Places {
    /// The places of a document, in row order. `current` is the last one at or above row `top`.
    pub fn new(items: Vec<Item>, top: usize) -> Places {
        let current = items
            .iter()
            .rposition(|i| matches!(i.target, Target::Block(r) if r <= top));
        Places { items, current }
    }
}

/// The tab's navigator entity, made on the first draw, and kept current with the list. `pick` is
/// asked for once for each layout (`serial`): the rows do not change between them.
pub fn nav_entity(
    key: &Key,
    serial: u64,
    pick: impl FnOnce() -> OnPick,
    cx: &mut Context<AppState>,
) -> Entity<Nav> {
    let existing = page(cx, key).nav.as_ref().map(|(n, _)| n.clone());
    let nav = match existing {
        Some(nav) => nav,
        None => {
            let nav = cx.new(|_| Nav {
                jump: Jump::default(),
                list: None,
                focus: None,
                pick: None,
                serial: None,
            });
            let watch = cx.observe(&nav, |_this, _, cx| cx.notify());
            page(cx, key).nav = Some((nav.clone(), watch));
            nav
        }
    };
    if nav.read(cx).serial == Some(serial) {
        return nav;
    }
    let tab = page(cx, key);
    let (list, focus) = (tab.list.clone(), tab.focus.clone());
    let pick = pick();
    nav.update(cx, |n, _| {
        n.list = list;
        n.focus = focus;
        n.pick = Some(pick);
        n.serial = Some(serial);
    });
    nav
}

/// The popover, while it is open. `items` is asked for only then.
pub fn overlay(
    key: &Key,
    nav: &Entity<Nav>,
    items: impl FnOnce(&mut Context<AppState>) -> Vec<Item>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if !nav.read(cx).is_open() {
        return None;
    }
    let top = page(cx, key)
        .list
        .as_ref()
        .map_or(0, |l| l.logical_scroll_top().item_ix);
    let places = Places::new(items(cx), top);
    let popover = nav.update(cx, |n, cx| Nav::HOOKS.overlay(n, Some(&places), window, cx))?;
    // The cell keys must not reach the page from the popover's field.
    Some(
        div()
            .on_action(cx.listener(|_this, _: &keys::RunAdvance, _w, _cx| {}))
            .on_action(cx.listener(|_this, _: &keys::RunInPlace, _w, _cx| {}))
            .child(popover)
            .into_any_element(),
    )
}

/// The header slot: how many headings and cells, and a press opens the navigator. Empty before the
/// first draw made the navigator.
pub fn control(key: &Key, headings: usize, cells: usize, cx: &mut Context<AppState>) -> AnyElement {
    let Some(nav) = nav_of(cx, key, cx.entity_id()) else {
        return div().into_any_element();
    };
    div()
        .id(eid("cells-nav", &key.1))
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .cursor_pointer()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .hover(|this| this.bg(theme::hover()).text_color(theme::text()))
        .child(format!(
            "{} · {}",
            counted(headings, "heading"),
            counted(cells, "cell")
        ))
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(Size::XSmall)
                .text_color(theme::text_faint()),
        )
        .tooltip(|window, cx| {
            gpui_component::tooltip::Tooltip::new("Go to a heading or a cell").build(window, cx)
        })
        .on_click(move |_, window, cx| {
            nav.update(cx, |n, cx| Nav::HOOKS.open(n, window, cx));
        })
        .into_any_element()
}

fn counted(n: usize, what: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {what}{plural}")
}
