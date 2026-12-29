//! One dropdown mechanism, used by every menu in the window.
//!
//! The trigger renders in place and the list is painted through `deferred`, so it sits above the
//! rest of the shell and is dismissed by a click anywhere outside it. Which menu is open is the
//! caller's state, not the picker's — exactly one may be down at a time.
//!
//! **An open list owns the mouse and the list keys.** A clear layer under the list takes every
//! click outside it, so that click only closes the list. The arrow keys move a cursor row, Enter
//! picks it, and ⌘⏎ closes a multi-select. See [`MenuKeys`].

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Div, ElementId, Entity, FocusHandle, Focusable, FontWeight,
    InteractiveElement, IntoElement, KeyBinding, MouseButton, ParentElement, Pixels, Point,
    RenderOnce, Rgba, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, anchored, deferred, div, point, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{Action, IndexedAction, elided, field, section_label};

/// Where a dropdown is painted: above the shell, below a modal.
pub const MENU_LAYER: usize = 1;

/// Where a dropdown inside a modal is painted, over the modal's own overlay.
///
/// Public for a hand-built panel that hangs off a control inside a modal: it has to be painted at
/// the same rung as [`Picker::above_modal`] puts one, or it opens underneath the panel holding it.
pub const MODAL_MENU_LAYER: usize = 3;

/// Anchor for a menu that must open upward, clear of the window's bottom edge.
pub const MENU_ANCHOR_UP: Anchor = Anchor::BottomLeft;

/// The context an open list answers its keys in, on the panel that holds the search field.
const CONTEXT: &str = "KitMenu";
const FIELD_CONTEXT: &str = "KitMenu > Input";

gpui::actions!(
    kubiq_kit_menu,
    [MenuUp, MenuDown, MenuEnter, MenuDone, MenuDismiss]
);

/// The keys of an open list. Each is bound twice, for the reason `ui::navigator::key_bindings`
/// gives: the caret is in a field that the component library already bound these keys for.
pub fn key_bindings() -> Vec<KeyBinding> {
    fn both<A: gpui::Action + Clone>(key: &'static str, action: A) -> [KeyBinding; 2] {
        [
            KeyBinding::new(key, action.clone(), Some(CONTEXT)),
            KeyBinding::new(key, action, Some(FIELD_CONTEXT)),
        ]
    }

    [
        both("up", MenuUp),
        both("down", MenuDown),
        both("enter", MenuEnter),
        both("cmd-enter", MenuDone),
        both("ctrl-enter", MenuDone),
        both("escape", MenuDismiss),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Where an arrow key moves the cursor: the next row that can be picked. `live` says that for each
/// drawn row, so a heading, a separator and a disabled row are passed over. The cursor stops at
/// each end of the list.
pub fn step_cursor(live: &[bool], at: Option<usize>, down: bool) -> Option<usize> {
    let can = |ix: &usize| live[*ix];
    let next = match (at, down) {
        (None, _) => (0..live.len()).find(can),
        (Some(at), true) => (at + 1..live.len()).find(can),
        (Some(at), false) => (0..at.min(live.len())).rev().find(can),
    };
    next.or(at)
}

/// What an open list holds between two frames: the row the arrow keys are on, the focus and the
/// scroll position. It lives as long as the list is down, so each opening starts fresh.
struct MenuKeys {
    /// The cursor, as a place among the drawn rows.
    at: Option<usize>,
    /// The query the cursor was placed for. A new query places it again.
    query: Option<String>,
    /// The ticked rows a multi-select draws first, and the length and query they were read for.
    /// Held, so a row does not move from under the cursor when it is ticked.
    pinned: Option<(usize, String, Vec<usize>)>,
    /// The focus of a list with no search field.
    own: FocusHandle,
    /// What the list gave the keyboard to: `own`, or the search field.
    target: Option<FocusHandle>,
    scroll: ScrollHandle,
    _release: Subscription,
}

impl MenuKeys {
    /// The state of the open list `id`. The first call gives the list the keyboard. When the list
    /// closes, the keyboard goes back to what had it, unless something else took it.
    fn of(
        id: &ElementId,
        search: Option<&Entity<InputState>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let key = ElementId::Name(format!("{id:?}-keys").into());
        let keys = window.use_keyed_state(key, cx, |window, cx| {
            let before = window.focused(cx);
            Self {
                at: None,
                query: None,
                pinned: None,
                own: cx.focus_handle(),
                target: None,
                scroll: ScrollHandle::new(),
                _release: cx.on_release_in(window, move |this: &mut Self, window, cx| {
                    let held = this.target.as_ref().is_some_and(|at| at.is_focused(window));
                    if let Some(before) = before.filter(|_| held) {
                        window.focus(&before, cx);
                    }
                }),
            }
        });
        let target = match search {
            Some(search) => search.read(cx).focus_handle(cx),
            None => keys.read(cx).own.clone(),
        };
        if keys.read(cx).target.as_ref() != Some(&target) {
            keys.update(cx, |keys, _| keys.target = Some(target.clone()));
            // This runs while the frame is drawn. The focus moves after it.
            window.defer(cx, move |window, cx| window.focus(&target, cx));
        }
        keys
    }

    /// Put the cursor on a row that can be picked. An open list starts at `selected`. A typed
    /// query starts at its first match.
    fn settle(&mut self, query: &str, live: &[bool], selected: Option<usize>) {
        let can = |ix: &usize| live.get(*ix) == Some(&true);
        let fresh = self.query.as_deref() != Some(query);
        if !fresh && self.at.as_ref().is_some_and(can) {
            return;
        }
        self.query = Some(query.to_string());
        self.at = selected
            .filter(|at| query.is_empty() && can(at))
            .or_else(|| (0..live.len()).find(can));
        if let Some(at) = self.at {
            self.scroll.scroll_to_item(at);
        }
    }

    /// The ticked rows to draw first: the ones that were ticked when the list opened, or when the
    /// query or the length of the list last changed.
    fn pinned(&mut self, len: usize, query: &str, selected: &[usize]) -> Vec<usize> {
        match &self.pinned {
            Some((l, q, pinned)) if *l == len && q == query => pinned.clone(),
            _ => {
                self.pinned = Some((len, query.to_string(), selected.to_vec()));
                selected.to_vec()
            }
        }
    }
}

/// How the trigger is drawn. The titlebar's pickers read as plain text; the composer's read as
/// chips, because they sit on a busier surface.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickerStyle {
    Plain,
    Chip,
    /// The shape [`crate::ui::kit::field`] gives a text input: a filled box on its own left edge,
    /// the value on the left and the chevron pinned to the right.
    ///
    /// For a picker in a form, where the plain trigger reads as a line of text rather than as
    /// something to click. It takes the width it is given, so a column of them lines up.
    Field,
}

#[derive(IntoElement)]
pub struct Picker {
    id: ElementId,
    icon: Option<IconName>,
    label: SharedString,
    items: Vec<SharedString>,
    /// Rows drawn but not pickable — a conversation already attached to another chat tab, say.
    /// Never a reason to drop a row from `items`: a row that vanishes reads as gone, not taken.
    disabled: Vec<usize>,
    /// Rows drawn as a hairline instead of text — a heading's own group line. Still occupies its
    /// index in `items`, the same rule `ContextItem::separator()` follows, so a caller building a
    /// list of decorations and real rows together need not renumber either.
    separators: Vec<usize>,
    /// Rows drawn muted, by index into `items` — a completed or abandoned mission on the board
    /// toolbar's mission filter, still pickable, unlike `disabled`.
    dim: Vec<usize>,
    /// A status colour per row, parallel to `items`. `None` at an index is a row with no dot of
    /// its own — [`MultiPicker::dots`]'s single-select counterpart, `Option`-valued because a
    /// single-choice list often mixes rows that carry one (a mission's phase) with rows that do
    /// not (an "All ..." row).
    dots: Vec<Option<Rgba>>,
    /// An icon before the label per row, parallel to `items` — see [`Self::marks`].
    marks: Vec<Option<super::KubiqIcon>>,
    /// A faint secondary text per row, parallel to `items` — see [`Self::details`].
    details: Vec<Option<SharedString>>,
    /// Hover text per row, keyed by the row's label — see [`Self::row_tooltips`].
    row_tooltips: Vec<(SharedString, SharedString)>,
    selected: Option<usize>,
    open: bool,
    anchor: Anchor,
    style: PickerStyle,
    /// The fill of the trigger, where the style's own is the surface it sits on.
    ground: Option<Rgba>,
    on_toggle: Option<Action>,
    on_pick: Option<IndexedAction>,
    on_dismiss: Option<Action>,
    /// A filter field drawn at the top of the panel: the buffer, and whether it holds focus.
    /// `None` is every picker that has not opted in — see [`Self::search`].
    search: Option<(Entity<InputState>, bool)>,
    /// Draw the picker's own search field whatever the list's length — see [`Self::searchable`].
    always_search: bool,
    /// What the trigger says on hover. The one way a picker drawn with no label says what its
    /// list is about — see [`Self::tooltip`].
    tooltip: Option<SharedString>,
    layer: usize,
}

impl Picker {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            label: label.into(),
            items: Vec::new(),
            disabled: Vec::new(),
            separators: Vec::new(),
            dim: Vec::new(),
            dots: Vec::new(),
            marks: Vec::new(),
            details: Vec::new(),
            row_tooltips: Vec::new(),
            selected: None,
            open: false,
            anchor: Anchor::TopLeft,
            style: PickerStyle::Plain,
            ground: None,
            on_toggle: None,
            on_pick: None,
            on_dismiss: None,
            search: None,
            always_search: false,
            tooltip: None,
            layer: MENU_LAYER,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn items<S: AsRef<str>>(mut self, items: impl IntoIterator<Item = S>) -> Self {
        self.items = items
            .into_iter()
            .map(|s| SharedString::from(s.as_ref().to_string()))
            .collect();
        self
    }

    pub fn selected(mut self, index: usize) -> Self {
        self.selected = Some(index);
        self
    }

    /// Mark rows drawn but not pickable, by index into `items`. The selected row stays pickable
    /// even if it is also passed here — a picker's own current value is never the one row it
    /// disables.
    pub fn disabled(mut self, indices: impl IntoIterator<Item = usize>) -> Self {
        self.disabled = indices.into_iter().collect();
        self
    }

    /// Mark rows drawn as a hairline instead of text, by index into `items` — a group heading's
    /// own separator, in the same list as the rows it groups. What `item` holds at that index is
    /// never read for it.
    pub fn separators(mut self, indices: impl IntoIterator<Item = usize>) -> Self {
        self.separators = indices.into_iter().collect();
        self
    }

    /// Mark rows drawn muted, by index into `items` — a mission past its work, still pickable,
    /// unlike [`Self::disabled`].
    pub fn dim(mut self, indices: impl IntoIterator<Item = usize>) -> Self {
        self.dim = indices.into_iter().collect();
        self
    }

    /// A status colour per row, in `items` order. `None` at an index draws that row with no dot.
    pub fn dots(mut self, dots: impl IntoIterator<Item = Option<Rgba>>) -> Self {
        self.dots = dots.into_iter().collect();
        self
    }

    /// An icon before the label, in `items` order, for a row that is no value like the others.
    pub fn marks(mut self, marks: impl IntoIterator<Item = Option<super::KubiqIcon>>) -> Self {
        self.marks = marks.into_iter().collect();
        self
    }

    /// A faint secondary text per row, in `items` order, drawn on the same line after the row's
    /// own text and truncated first when the row is short of room — an agent's identity after its
    /// title. `None` (or a short list) draws that row with the text alone.
    pub fn details<S: Into<SharedString>>(
        mut self,
        details: impl IntoIterator<Item = Option<S>>,
    ) -> Self {
        self.details = details.into_iter().map(|d| d.map(Into::into)).collect();
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Where the list hangs from the trigger. `BottomLeft` opens upward, which is what the
    /// composer needs.
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    pub fn style(mut self, style: PickerStyle) -> Self {
        self.style = style;
        self
    }

    /// Fill the trigger with another token, for a picker on a surface of its own colour.
    pub fn ground(mut self, ground: Rgba) -> Self {
        self.ground = Some(ground);
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// Hover text for the rows whose label is the key — why a disabled row cannot be picked.
    /// Keyed by label rather than index because a searched list renumbers its rows.
    pub fn row_tooltips<L: Into<SharedString>, T: Into<SharedString>>(
        mut self,
        tooltips: impl IntoIterator<Item = (L, T)>,
    ) -> Self {
        self.row_tooltips = tooltips
            .into_iter()
            .map(|(label, text)| (label.into(), text.into()))
            .collect();
        self
    }

    /// Draw a filter field at the top of the panel. The caller has already filtered `items`;
    /// this only draws the field and reports the focus ring — the same split `project_menu`'s
    /// hand-rolled search uses.
    /// What the trigger says on hover.
    ///
    /// For the picker drawn as a bare chevron: with no label there is nothing on the control
    /// saying which question it asks, and the hover is where that goes rather than a word of text
    /// repeating what the row beside it already says.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn search(mut self, state: &Entity<InputState>, focused: bool) -> Self {
        self.search = Some((state.clone(), focused));
        self
    }

    /// Always draw a search field, however short the list. The picker keeps the query and does
    /// the filtering itself, so the caller passes the whole list. The choice of a list that can
    /// grow (hosts, kinds, sign-in methods) is a searchable picker, not a row of buttons.
    pub fn searchable(mut self) -> Self {
        self.always_search = true;
        self
    }

    /// Raise the list over a modal.
    ///
    /// A dropdown is painted at [`MENU_LAYER`], which is above the shell and **below** the layer
    /// [`crate::ui::kit::modal`] paints at — so a picker inside a modal would open underneath the
    /// panel holding it, which reads as a control that does nothing. A picker in a modal says so.
    pub fn above_modal(mut self) -> Self {
        self.layer = MODAL_MENU_LAYER;
        self
    }
}

impl RenderOnce for Picker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Picker {
            id,
            icon,
            label,
            items,
            disabled,
            separators,
            dim,
            dots,
            marks,
            details,
            row_tooltips,
            selected,
            open,
            anchor,
            style,
            ground,
            on_toggle,
            on_pick,
            on_dismiss,
            search,
            always_search,
            tooltip,
            layer,
        } = self;

        let panel_id = ElementId::Name(format!("{id:?}-menu").into());

        // A long list with no search of the caller's gets one of the picker's own, which then
        // also does the filtering: the caller has filtered nothing.
        let own_search = if open && search.is_none() {
            auto_search(&id, items.len(), always_search, window, cx)
        } else {
            None
        };
        let query = own_search
            .as_ref()
            .map(|(state, _)| state.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let search = search.or(own_search);

        // The value gives way rather than pushing the chevron off the end: a field-shaped trigger
        // is one line high, and a long model id is what would otherwise widen the whole column.
        let value = match style {
            PickerStyle::Field => div().flex_1().min_w(px(0.)).truncate().child(label),
            // A plain trigger sits in a strip beside controls that must stay visible: its label
            // gives way with an ellipsis.
            PickerStyle::Plain => div().min_w(px(0.)).truncate().child(label),
            _ => div().child(label),
        };
        let mut trigger = trigger_shell(id, style, icon, on_toggle)
            .child(value)
            .child(chevron());
        if let Some(ground) = ground {
            trigger = trigger.bg(ground);
        }

        if let Some(text) = tooltip {
            trigger = trigger.tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
            });
        }

        if open {
            let keys = MenuKeys::of(&panel_id, search.as_ref().map(|(s, _)| s), window, cx);
            let rows: Vec<PanelRow> = items
                .into_iter()
                .enumerate()
                .filter(|(_, label)| query.is_empty() || label.to_lowercase().contains(&query))
                .map(|(ix, label)| PanelRow {
                    index: ix,
                    caption: None,
                    // A picker's own current value is never the row it disables, whatever the
                    // caller passed — the one row a picker cannot let you leave unpicked is the
                    // one already picked.
                    selected: selected == Some(ix),
                    disabled: selected != Some(ix) && disabled.contains(&ix),
                    separator: separators.contains(&ix),
                    dim: dim.contains(&ix),
                    dot: dots.get(ix).copied().flatten(),
                    mark: marks.get(ix).copied().flatten(),
                    tooltip: row_tooltips
                        .iter()
                        .find(|(row, _)| *row == label)
                        .map(|(_, text)| text.clone()),
                    detail: details.get(ix).cloned().flatten(),
                    label,
                })
                .collect();
            trigger = trigger.child(menu_panel(
                panel_id, anchor, rows, on_pick, None, on_dismiss, search, layer, false, keys,
                window, cx,
            ));
        }

        trigger
    }
}

/// The trigger every dropdown in the window is drawn on: the box, its hover, its style and the
/// click that opens the list. What goes *inside* it — a value, a comma-separated summary — is the
/// caller's, appended after this returns.
fn trigger_shell(
    id: ElementId,
    style: PickerStyle,
    icon: Option<IconName>,
    on_toggle: Option<Action>,
) -> Stateful<Div> {
    let mut trigger = div()
        .id(id)
        .relative()
        .h(px(26.))
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::text())
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()));

    match style {
        PickerStyle::Chip => {
            trigger = trigger
                .px_2()
                .bg(theme::surface())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::border());
        }
        PickerStyle::Field => {
            trigger = trigger
                .h(px(28.))
                .w_full()
                .px_2()
                .justify_between()
                .bg(theme::surface())
                .border_l(px(theme::accent_edge()))
                .border_color(theme::border());
        }
        PickerStyle::Plain => trigger = trigger.px_2().flex_shrink(1.).min_w(px(0.)),
    }

    if let Some(icon) = icon {
        trigger = trigger.child(
            Icon::new(icon)
                .with_size(Size::XSmall)
                .text_color(theme::text_muted()),
        );
    }

    if let Some(toggle) = on_toggle {
        // Opening rather than toggling: the panel's own outside-click dismissal would
        // otherwise race this click into reopening a menu the user meant to close.
        trigger = trigger.on_click(move |_, window, cx| toggle(window, cx));
    }

    trigger
}

fn chevron() -> Icon {
    Icon::new(IconName::ChevronDown)
        .with_size(Size::XSmall)
        .text_color(theme::text_faint())
}

/// One row a dropdown draws, already resolved: the index the caller knows it by, what it says,
/// and how it is dressed.
///
/// **The index is the row's place in the caller's `items`, not its place on screen.** A
/// [`MultiPicker`] draws its selected rows first, and this is what keeps `on_pick` answering in
/// the numbering the caller handed in.
struct PanelRow {
    index: usize,
    /// The heading of a group, over the group's first row.
    caption: Option<SharedString>,
    label: SharedString,
    selected: bool,
    disabled: bool,
    separator: bool,
    /// Drawn muted, but still clickable — unlike `disabled`, which also refuses the click. A
    /// finished mission on the board toolbar's mission filter.
    dim: bool,
    /// A filled dot before the label, for a list whose values carry a status colour of their own
    /// — the states filter, where the colour is half of what the row says. The same 7px dot
    /// [`crate::ui::kit::toggle_pill`] wears, so a filter moved off a pill row into a menu reads
    /// the same way.
    dot: Option<Rgba>,
    /// An icon of the row's own, before the label.
    mark: Option<super::KubiqIcon>,
    /// Faint secondary text after the label, truncated before it.
    detail: Option<SharedString>,
    /// What hovering the row says — why a disabled row cannot be picked, most of all.
    tooltip: Option<SharedString>,
}

/// A row's text and its optional faint detail on one line. The label keeps its width; the detail
/// takes what is left and truncates first.
fn label_cell(label: SharedString, detail: Option<SharedString>) -> Div {
    let cell = div().flex_1().min_w(px(0.));
    match detail.filter(|d| !d.is_empty()) {
        None => cell.child(label),
        Some(detail) => cell
            .flex()
            .gap_2()
            .overflow_hidden()
            .child(div().flex_none().whitespace_nowrap().child(label))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_color(theme::text_faint())
                    .child(detail),
            ),
    }
}

#[allow(clippy::too_many_arguments)]
fn menu_panel(
    id: ElementId,
    anchor: Anchor,
    rows: Vec<PanelRow>,
    on_pick: Option<IndexedAction>,
    on_select: Option<(SharedString, IndexedAction)>,
    on_dismiss: Option<Action>,
    search: Option<(Entity<InputState>, bool)>,
    layer: usize,
    multi: bool,
    keys: Entity<MenuKeys>,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let query = search
        .as_ref()
        .map(|(state, _)| state.read(cx).value().to_string())
        .unwrap_or_default();
    let live: Vec<bool> = rows.iter().map(|r| !r.separator && !r.disabled).collect();
    let indices: Vec<usize> = rows.iter().map(|r| r.index).collect();
    // A multi-select has many ticked rows, so its cursor starts at the top.
    let selected = rows.iter().position(|r| r.selected).filter(|_| !multi);
    let cursor = keys.update(cx, |keys, _| {
        keys.settle(&query, &live, selected);
        keys.at
    });

    // The caller has already filtered its items — an empty result is said, once, rather than left
    // as a panel with nothing in it.
    let rows: Vec<AnyElement> = if rows.is_empty() {
        vec![
            div()
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_faint())
                .child("No matches")
                .into_any_element(),
        ]
    } else {
        rows.into_iter()
            .enumerate()
            .map(|(at, item)| {
                let ix = item.index;
                let caption = item.caption;
                if item.separator {
                    return div()
                        .id(("menu-separator", ix))
                        .my_1()
                        .h(px(1.))
                        .flex_none()
                        .bg(theme::border())
                        .into_any_element();
                }
                let is_selected = item.selected;
                let is_disabled = item.disabled;
                let is_dim = item.dim;
                let pick = on_pick.clone();
                let mut row = div()
                    .id(("menu-row", ix))
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .text_color(if is_disabled || (is_dim && !is_selected) {
                        theme::text_faint()
                    } else if is_selected {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .child(div().w(px(12.)).flex().flex_none().justify_center().child(
                        if is_selected {
                            Icon::new(IconName::Check)
                                .with_size(Size::XSmall)
                                .text_color(theme::accent())
                                .into_any_element()
                        } else {
                            div().into_any_element()
                        },
                    ))
                    .children(
                        item.dot
                            .map(|colour| div().size(px(7.)).flex_none().rounded_full().bg(colour)),
                    )
                    .children(item.mark.map(|icon| {
                        Icon::new(icon)
                            .with_size(Size::XSmall)
                            .flex_none()
                            .text_color(theme::accent())
                    }))
                    .child(label_cell(item.label, item.detail));
                if let Some(text) = item.tooltip {
                    row = row.tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(text.clone()).build(window, cx)
                    });
                }
                if !is_disabled {
                    row = cursor_row(row, at, cursor, &keys)
                        .debug_selector(move || format!("menu-row-{ix}"))
                        .on_click(move |_, window, cx| {
                            if let Some(pick) = pick.clone() {
                                pick(ix, window, cx);
                            }
                        });
                    // A second target, beside the toggle: points the screen at this one row
                    // rather than narrowing the set. `stop_propagation` keeps the click off the
                    // row's own `on_pick`, which would otherwise also fire underneath it.
                    if let Some((tooltip, select)) = on_select.clone() {
                        row = row.child(
                            div()
                                .id(("menu-row-select", ix))
                                .size(px(20.))
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|this| this.bg(theme::hover()))
                                .child(
                                    Icon::new(IconName::ArrowRight)
                                        .with_size(Size::XSmall)
                                        .text_color(theme::text_faint()),
                                )
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    select(ix, window, cx);
                                })
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(tooltip.clone())
                                        .build(window, cx)
                                }),
                        );
                    }
                }
                let Some(caption) = caption else {
                    return row.into_any_element();
                };
                div()
                    .flex()
                    .flex_col()
                    .child(if caption.is_empty() {
                        div().my_1().h(px(1.)).flex_none().bg(theme::border())
                    } else {
                        div().px_2().pt_2().pb_1().child(section_label(&caption))
                    })
                    .child(row)
                    .into_any_element()
            })
            .collect()
    };

    let search_field = search.map(|(state, focused)| {
        field(theme::accent(), focused)
            .h(px(28.))
            .px_2()
            .flex_none()
            .gap_2()
            .border_b_1()
            .border_color(theme::border())
            .child(
                Icon::new(IconName::Search)
                    .with_size(Size::XSmall)
                    .text_color(theme::text_faint()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(theme::font(Family::Chrome, Role::Body))
                    .child(Input::new(&state).appearance(false)),
            )
    });

    let pick: Option<IndexedAction> = on_pick.map(|pick| {
        Rc::new(move |at: usize, window: &mut Window, cx: &mut App| {
            if let Some(index) = indices.get(at) {
                pick(*index, window, cx);
            }
        }) as IndexedAction
    });
    let frame = ListFrame {
        anchor,
        layer,
        multi,
        width: None,
        max_h: MENU_MAX_H,
    };
    list_panel(
        id,
        frame,
        search_field.map(IntoElement::into_any_element),
        rows,
        live,
        pick,
        on_dismiss,
        keys,
        window,
        cx,
    )
}

/// A row that can be picked, lit when the cursor is on it. The pointer moves the same cursor as
/// the arrow keys, so one row is lit.
fn cursor_row(
    row: Stateful<Div>,
    at: usize,
    cursor: Option<usize>,
    keys: &Entity<MenuKeys>,
) -> Stateful<Div> {
    let place = move |keys: &Entity<MenuKeys>, cx: &mut App| {
        if keys.read(cx).at != Some(at) {
            keys.update(cx, |keys, cx| {
                keys.at = Some(at);
                cx.notify();
            });
        }
    };
    let (moved, pressed) = (keys.clone(), keys.clone());
    row.cursor_pointer()
        .when(cursor == Some(at), |this| {
            this.bg(theme::hover()).text_color(theme::text())
        })
        // Not `on_hover`: that also fires when a row appears or scrolls under a still pointer, and
        // would take the cursor away from the arrow keys.
        .on_mouse_move(move |_, _, cx| place(&moved, cx))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| place(&pressed, cx))
}

/// How an open list is placed and sized.
struct ListFrame {
    anchor: Anchor,
    layer: usize,
    /// Enter leaves the list down, and ⌘⏎ closes it.
    multi: bool,
    /// A fixed width, for rows that carry a sentence. `None` is as wide as the rows.
    width: Option<f32>,
    max_h: f32,
}

/// The panel of every open list: it owns the mouse and the list keys, whatever its rows look like.
/// `live` says which rows can be picked, and `on_pick` takes a place among the drawn rows.
#[allow(clippy::too_many_arguments)]
fn list_panel(
    id: ElementId,
    frame: ListFrame,
    search_field: Option<AnyElement>,
    rows: Vec<AnyElement>,
    live: Vec<bool>,
    on_pick: Option<IndexedAction>,
    on_dismiss: Option<Action>,
    keys: Entity<MenuKeys>,
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let ListFrame {
        anchor,
        layer,
        multi,
        width,
        max_h,
    } = frame;
    let has_field = search_field.is_some();
    let (scroll, own) = {
        let keys = keys.read(cx);
        (keys.scroll.clone(), keys.own.clone())
    };

    // The list hangs from an edge of its trigger. An absolute child with no place of its own is
    // centred by the trigger's own alignment, so the list would cover the trigger. This box has no
    // size and stands on the corner that the list grows from.
    let up = matches!(anchor, Anchor::BottomLeft | Anchor::BottomRight);
    let from_end = matches!(anchor, Anchor::TopRight | Anchor::BottomRight);
    let corner = div()
        .absolute()
        .size_0()
        .map(|this| if up { this.top_0() } else { this.bottom_0() })
        .map(|this| match from_end {
            true => this.right_0(),
            false => this.left_0(),
        });
    let step = |down: bool| {
        let (keys, live) = (keys.clone(), live.clone());
        move |cx: &mut App| {
            keys.update(cx, |keys, cx| {
                keys.at = step_cursor(&live, keys.at, down);
                if let Some(at) = keys.at {
                    keys.scroll.scroll_to_item(at);
                }
                cx.notify();
            })
        }
    };
    let (up_key, down_key) = (step(false), step(true));
    let press: Action = {
        let keys = keys.clone();
        Rc::new(move |window, cx| {
            if let (Some(at), Some(pick)) = (keys.read(cx).at, &on_pick) {
                pick(at, window, cx);
            }
        })
    };
    // ⌘⏎ ends a multi-select. A single choice has nothing to end, so there it picks as Enter does.
    let done = match multi {
        true => on_dismiss.clone(),
        false => Some(press.clone()),
    };
    let escape = on_dismiss.clone();
    // Under the list, over everything else, and clear: a click outside the list lands here, so it
    // closes the list and does nothing to the surface it was over. The list's own
    // `on_mouse_down_out` is a capture-phase handler, so it still sees that click.
    let shield = anchored().position(point(px(0.), px(0.))).child(
        div()
            .w(window.viewport_size().width)
            .h(window.viewport_size().height)
            .occlude()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation()),
    );
    super::overlay::raise();
    corner.child(
        deferred(
            div().child(shield).child(
                anchored()
                    .anchor(anchor)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .id(id)
                            .key_context(CONTEXT)
                            // With a search field the keyboard is there, and a click in the list must
                            // not take it away.
                            .when(!has_field, |this| this.track_focus(&own))
                            .on_action(move |_: &MenuUp, _, cx| up_key(cx))
                            .on_action(move |_: &MenuDown, _, cx| down_key(cx))
                            .on_action(move |_: &MenuEnter, window, cx| press(window, cx))
                            .on_action(move |_: &MenuDone, window, cx| {
                                if let Some(done) = &done {
                                    done(window, cx);
                                }
                            })
                            .on_action(move |_: &MenuDismiss, window, cx| match &escape {
                                Some(dismiss) => dismiss(window, cx),
                                None => cx.propagate(),
                            })
                            .min_w(px(180.))
                            .when_some(width, |this, width| this.w(px(width)))
                            .p_1()
                            .flex()
                            .flex_col()
                            .bg(theme::surface_raised())
                            .border_l(px(theme::accent_edge()))
                            .border_color(theme::accent())
                            .shadow_lg()
                            .font_weight(FontWeight::NORMAL)
                            .occlude()
                            .children(search_field)
                            // The search field stays in place while the rows scroll.
                            .child(crate::ui::kit::scroll_area_with(
                                &scroll,
                                div()
                                    .id("menu-rows")
                                    .max_h(px(max_h))
                                    .overflow_y_scroll()
                                    .children(rows),
                            ))
                            // The list is painted above whatever it hangs from — a modal's own body
                            // included, per `ui/kit/overlay.rs` — so a click on a row sits at the same
                            // screen point as a control underneath. Stopping it here is what keeps it
                            // from also landing on that control, the way a dock resize strip already
                            // consumes its own mouse-down. Every button, and the release too.
                            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down_out(move |_, window, cx| {
                                if let Some(dismiss) = on_dismiss.clone() {
                                    dismiss(window, cx);
                                }
                            }),
                    ),
            ),
        )
        .priority(layer),
    )
}

/// One row of a [`Checklist`].
pub struct ChecklistRow {
    row: Stateful<Div>,
    on_toggle: Option<Action>,
}

impl ChecklistRow {
    /// A row that a click or Enter toggles. The checklist adds the click and the cursor.
    pub fn new(row: Stateful<Div>, on_toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            row,
            on_toggle: Some(Rc::new(on_toggle)),
        }
    }

    /// A row that takes no click and that the cursor passes over: a heading, or a locked tick.
    pub fn inert(row: Stateful<Div>) -> Self {
        Self {
            row,
            on_toggle: None,
        }
    }
}

/// An open multi-select list whose rows the caller draws, for rows that need more than one line.
/// It has the mouse and the keys of a [`MultiPicker`]. It has no trigger: the caller puts it in the
/// button that opens it, and that button must be `relative`.
#[derive(IntoElement)]
pub struct Checklist {
    id: ElementId,
    rows: Vec<ChecklistRow>,
    frame: ListFrame,
    on_dismiss: Action,
}

impl Checklist {
    pub fn new(
        id: impl Into<ElementId>,
        rows: Vec<ChecklistRow>,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            rows,
            frame: ListFrame {
                anchor: Anchor::TopLeft,
                layer: MENU_LAYER,
                multi: true,
                width: None,
                max_h: MENU_MAX_H,
            },
            on_dismiss: Rc::new(on_dismiss),
        }
    }

    /// Where the list hangs from the button, as [`Picker::anchor`].
    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.frame.anchor = anchor;
        self
    }

    /// A fixed width, and the height the rows scroll at.
    pub fn size(mut self, width: f32, max_h: f32) -> Self {
        self.frame.width = Some(width);
        self.frame.max_h = max_h;
        self
    }

    /// Raise the list over a modal, as [`Picker::above_modal`].
    pub fn above_modal(mut self) -> Self {
        self.frame.layer = MODAL_MENU_LAYER;
        self
    }
}

impl RenderOnce for Checklist {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let keys = MenuKeys::of(&self.id, None, window, cx);
        let live: Vec<bool> = self.rows.iter().map(|r| r.on_toggle.is_some()).collect();
        let cursor = keys.update(cx, |keys, _| {
            keys.settle("", &live, None);
            keys.at
        });
        let toggles: Vec<Option<Action>> = self.rows.iter().map(|r| r.on_toggle.clone()).collect();
        let rows = self
            .rows
            .into_iter()
            .enumerate()
            .map(|(at, ChecklistRow { row, on_toggle })| match on_toggle {
                None => row.into_any_element(),
                Some(toggle) => cursor_row(row, at, cursor, &keys)
                    .debug_selector(move || format!("check-row-{at}"))
                    .on_click(move |_, window, cx| toggle(window, cx))
                    .into_any_element(),
            })
            .collect();
        let pick: IndexedAction = Rc::new(move |at, window, cx| {
            if let Some(Some(toggle)) = toggles.get(at) {
                toggle(window, cx);
            }
        });
        list_panel(
            self.id,
            self.frame,
            None,
            rows,
            live,
            Some(pick),
            Some(self.on_dismiss),
            keys,
            window,
            cx,
        )
    }
}

/// The tallest a dropdown's list of rows gets, about twelve of them. A longer list scrolls, so it
/// never runs off the window.
const MENU_MAX_H: f32 = 340.0;

/// How wide a closed [`MultiPicker`] lets its summary grow before eliding it, at `ui_scale = 1.0`.
///
/// A chip on a toolbar has no width of its own — it is as wide as what it says — so a control
/// whose label is "every value you ticked" needs a ceiling, or four choices push the rest of the
/// row off the screen. `PickerStyle::Field` ignores it and fills its column instead.
pub const MULTI_WIDTH: f32 = 170.0;

/// The [`Picker`]'s multi-select sibling: the same trigger, the same list, the same `MenuId`
/// discipline — but a row **toggles** instead of answering, and the menu stays down until it is
/// dismissed.
///
/// Closed, it says what is ticked: the values comma-separated, elided to [`MULTI_WIDTH`] with the
/// whole list on the hover (`kit::elided`), or the placeholder when nothing is. The selection goes
/// **in** as well as out — `selected` is a set of indices into `items`, so a filter hands it what
/// is currently narrowing the screen and a form hands it what the record already holds, and the
/// control is the same either way.
///
/// It owns no state. `on_pick(index)` is called with the caller's own index and the caller decides
/// what ticking means; nothing here closes the menu.
#[derive(IntoElement)]
pub struct MultiPicker {
    id: ElementId,
    icon: Option<IconName>,
    /// What a closed trigger says with nothing ticked. For a filter that is what an empty
    /// selection *shows* — "all states" — rather than the word "none".
    placeholder: SharedString,
    items: Vec<SharedString>,
    /// Indices into `items`, in any order: what is already ticked.
    selected: Vec<usize>,
    /// A status colour per row, parallel to `items`. Empty for a list whose values have none.
    dots: Vec<Rgba>,
    captions: Vec<(usize, SharedString)>,
    open: bool,
    anchor: Anchor,
    style: PickerStyle,
    on_toggle: Option<Action>,
    on_pick: Option<IndexedAction>,
    /// A second click target per row, beside the one that toggles it — for a set-valued list whose
    /// rows are also individually worth landing on, where toggling a filter and pointing the
    /// screen at one row are two different questions. `None` is the ordinary multi-select, every
    /// row answering only `on_pick`.
    on_select: Option<(SharedString, IndexedAction)>,
    on_dismiss: Option<Action>,
    search: Option<(Entity<InputState>, bool)>,
    searchable: bool,
    summary: Option<SharedString>,
    layer: usize,
}

impl MultiPicker {
    pub fn new(id: impl Into<ElementId>, placeholder: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon: None,
            placeholder: placeholder.into(),
            items: Vec::new(),
            selected: Vec::new(),
            dots: Vec::new(),
            captions: Vec::new(),
            open: false,
            anchor: Anchor::TopLeft,
            style: PickerStyle::Chip,
            on_toggle: None,
            on_pick: None,
            on_select: None,
            on_dismiss: None,
            search: None,
            searchable: false,
            summary: None,
            layer: MENU_LAYER,
        }
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Always draw a search field, as with [`Picker::searchable`]. The picker filters the list.
    pub fn searchable(mut self) -> Self {
        self.searchable = true;
        self
    }

    /// What the closed trigger says in place of the ticked values. For a caller that draws them
    /// itself, as removable tags under the control.
    pub fn summary(mut self, text: impl Into<SharedString>) -> Self {
        self.summary = Some(text.into());
        self
    }

    pub fn items<S: AsRef<str>>(mut self, items: impl IntoIterator<Item = S>) -> Self {
        self.items = items
            .into_iter()
            .map(|s| SharedString::from(s.as_ref().to_string()))
            .collect();
        self
    }

    /// What is already ticked, by index into `items`. The preselection *is* the value: nothing
    /// here remembers a pick, so a caller that does not pass its current set back on the next
    /// frame has an empty control.
    pub fn selected(mut self, indices: impl IntoIterator<Item = usize>) -> Self {
        self.selected = indices.into_iter().collect();
        self
    }

    /// Group the rows under headings: each one with the index of its first item. An empty heading
    /// is a line. The groups are the
    /// order then, so the ticked rows are not pinned to the top.
    pub fn captions<S: Into<SharedString>>(
        mut self,
        captions: impl IntoIterator<Item = (usize, S)>,
    ) -> Self {
        self.captions = captions
            .into_iter()
            .map(|(at, caption)| (at, caption.into()))
            .collect();
        self
    }

    /// A status colour per row, in `items` order.
    pub fn dots(mut self, dots: impl IntoIterator<Item = Rgba>) -> Self {
        self.dots = dots.into_iter().collect();
        self
    }

    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    pub fn anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = anchor;
        self
    }

    pub fn style(mut self, style: PickerStyle) -> Self {
        self.style = style;
        self
    }

    pub fn on_toggle(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_toggle = Some(Rc::new(handler));
        self
    }

    /// Called with the index of the row that was clicked, in the caller's `items` numbering —
    /// never the row's position on screen, which the selected-first order moves.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }

    /// A trailing icon on each row, beside the toggle, that points the screen at that one row
    /// instead of narrowing the set — `tooltip` names what it does, since the icon carries no
    /// label of its own. Called with the index of the row picked, in the caller's `items`
    /// numbering, exactly as [`Self::on_pick`] is.
    pub fn on_select(
        mut self,
        tooltip: impl Into<SharedString>,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_select = Some((tooltip.into(), Rc::new(handler)));
        self
    }

    pub fn on_dismiss(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(handler));
        self
    }

    /// Draw a filter field at the top of the panel. As with [`Picker::search`] the caller has
    /// already narrowed `items`; the field is drawn here and the query is read back off the
    /// buffer to decide whether the ticked rows are pinned to the top.
    pub fn search(mut self, state: &Entity<InputState>, focused: bool) -> Self {
        self.search = Some((state.clone(), focused));
        self
    }

    /// Raise the list over a modal — [`Picker::above_modal`]'s reason, unchanged.
    pub fn above_modal(mut self) -> Self {
        self.layer = MODAL_MENU_LAYER;
        self
    }
}

/// What a closed multi-select says: the ticked values in `items` order, comma-separated, or the
/// placeholder when nothing is ticked.
///
/// `items` order rather than the order they were ticked in — a label that reshuffles as you tick
/// is a label nobody can read twice. Indices that name no row are dropped: the caller's selection
/// and its list are two values and a frame can arrive holding an old one.
pub fn multi_label(
    items: &[SharedString],
    selected: &[usize],
    placeholder: &SharedString,
) -> SharedString {
    let picked: Vec<&str> = items
        .iter()
        .enumerate()
        .filter(|(ix, _)| selected.contains(ix))
        .map(|(_, label)| label.as_ref())
        .collect();
    if picked.is_empty() {
        return placeholder.clone();
    }
    SharedString::from(picked.join(", "))
}

/// A list longer than this gets a search field without being asked.
pub const AUTO_SEARCH_ABOVE: usize = 8;

/// The picker's own search field, for a list of `len` rows over [`AUTO_SEARCH_ABOVE`]. Its state
/// lives as long as the list is open, keyed on the picker's id.
fn auto_search(
    id: &ElementId,
    len: usize,
    always: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Entity<InputState>, bool)> {
    if !always && len <= AUTO_SEARCH_ABOVE {
        return None;
    }
    let state = window.use_keyed_state(
        ElementId::Name(format!("{id:?}-auto-search").into()),
        cx,
        |window, cx| InputState::new(window, cx).placeholder("Search"),
    );
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    Some((state, focused))
}

/// The order a multi-select draws its rows in: indices into the caller's `items`.
///
/// **Unfiltered, the ticked rows come first** — in `items` order, then everything left in `items`
/// order — because a list whose selection is scattered down it takes reading to answer "what did I
/// choose".
///
/// **Under a query, nothing is pinned.** The list is the search result in the search's own order:
/// a ticked row lifted above better matches reads as a match that it is not, and the user typed to
/// find something. `None` is a list with no search field at all, which has no query to be empty
/// and keeps the order the caller chose — a short fixed list whose rows jump as they are ticked is
/// harder to use, not easier.
pub fn multi_order(len: usize, selected: &[usize], query: Option<&str>) -> Vec<usize> {
    if query != Some("") {
        return (0..len).collect();
    }
    let (ticked, rest): (Vec<usize>, Vec<usize>) = (0..len).partition(|ix| selected.contains(ix));
    ticked.into_iter().chain(rest).collect()
}

impl RenderOnce for MultiPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let MultiPicker {
            id,
            icon,
            placeholder,
            items,
            selected,
            dots,
            captions,
            open,
            anchor,
            style,
            on_toggle,
            on_pick,
            on_select,
            on_dismiss,
            search,
            searchable,
            summary,
            layer,
        } = self;

        let panel_id = ElementId::Name(format!("{id:?}-menu").into());
        let label_id = ElementId::Name(format!("{id:?}-label").into());
        let own_search = if open && search.is_none() {
            auto_search(&id, items.len(), searchable, window, cx)
        } else {
            None
        };
        let own_query = own_search
            .as_ref()
            .map(|(state, _)| state.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let search = search.or(own_search);
        let label = summary.unwrap_or_else(|| multi_label(&items, &selected, &placeholder));

        // The summary elides rather than wraps, and carries itself on the hover — which is the
        // whole list of what is ticked, said in full, exactly where a truncated one stops saying
        // it.
        let mut value = elided(
            label_id,
            label,
            theme::text(),
            theme::font(Family::Chrome, Role::Body),
        );
        if style != PickerStyle::Field {
            value = value.max_w(px(theme::scaled(MULTI_WIDTH)));
        }

        let mut trigger = trigger_shell(id, style, icon, on_toggle)
            .child(value)
            .child(chevron());

        if open {
            // The query is read off the field rather than passed in: the caller has already
            // filtered `items` with it, so asking for it twice is one more thing to get wrong.
            let query = search
                .as_ref()
                .map(|(state, _)| state.read(cx).value().to_string());
            let query = query.as_deref().filter(|_| captions.is_empty());
            let keys = MenuKeys::of(&panel_id, search.as_ref().map(|(s, _)| s), window, cx);
            let pinned = keys.update(cx, |keys, _| {
                keys.pinned(items.len(), query.unwrap_or_default(), &selected)
            });
            let group = |ix: usize| captions.iter().rev().find(|(at, _)| *at <= ix);
            let mut last = None;
            let rows: Vec<PanelRow> = multi_order(items.len(), &pinned, query)
                .into_iter()
                .filter(|ix| own_query.is_empty() || items[*ix].to_lowercase().contains(&own_query))
                .map(|ix| {
                    let group = group(ix);
                    let first = group.is_some() && group != std::mem::replace(&mut last, group);
                    (
                        ix,
                        group.filter(|_| first).map(|(_, caption)| caption.clone()),
                    )
                })
                .map(|(ix, caption)| PanelRow {
                    index: ix,
                    caption,
                    label: items[ix].clone(),
                    selected: selected.contains(&ix),
                    disabled: false,
                    separator: false,
                    dim: false,
                    dot: dots.get(ix).copied(),
                    mark: None,
                    detail: None,
                    tooltip: None,
                })
                .collect();
            trigger = trigger.child(menu_panel(
                panel_id, anchor, rows, on_pick, on_select, on_dismiss, search, layer, true, keys,
                window, cx,
            ));
        }

        trigger
    }
}

/// One row in a context menu. `enabled` is what a prepared action that has nothing behind it yet
/// looks like: the wording is there, the click is not.
#[derive(Clone)]
pub struct ContextItem {
    pub label: SharedString,
    pub enabled: bool,
    /// A hairline instead of a row. It still occupies an index, because a menu's rows and the
    /// actions behind them are matched by position.
    pub separator: bool,
    /// A glyph drawn before the row's label, from either icon set. The label is drawn either
    /// way: the icon anchors a row, it never stands in for its name.
    pub icon: Option<Icon>,
    /// What the row cannot say in its label. A menu row is one short verb wide — a file path, a
    /// full account name, the reason a row is dead — is longer than the panel, so it hovers
    /// instead of widening every row to fit the one. Not a second label: a row whose *name* is in
    /// its tooltip is a row nobody reads.
    pub tooltip: Option<SharedString>,
    /// A faint secondary text after the label, truncated before it. Not a second label: the
    /// qualifier a row can do without, such as an agent's identity.
    pub detail: Option<SharedString>,
    /// The row the arrow keys are on, in a menu whose owner answers them.
    pub cursor: bool,
}

impl ContextItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            separator: false,
            icon: None,
            tooltip: None,
            detail: None,
            cursor: false,
        }
    }

    /// Draw `text` faint after the label on the same line.
    pub fn detail(mut self, text: impl Into<SharedString>) -> Self {
        self.detail = Some(text.into());
        self
    }

    /// Drawn, and does nothing: the predisposition for an action the host does not answer yet.
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    /// Give this row a glyph before its name, for a menu whose commands are easier to pick out by
    /// picture than by reading down the column.
    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Hang on this row the fact its label has no room for — the path a dump is being written to,
    /// where the row can only afford to say `Stop dumping`. Shown on hover whether or not the row
    /// is enabled: a dead row is often the one a reader most wants explained.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Draw the row as the one the arrow keys are on.
    pub fn cursor(mut self, on: bool) -> Self {
        self.cursor = on;
        self
    }

    /// The line between two groups of rows — what tells "start this" from "show me that".
    pub fn separator() -> Self {
        Self {
            label: SharedString::default(),
            enabled: false,
            separator: true,
            icon: None,
            tooltip: None,
            detail: None,
            cursor: false,
        }
    }
}

/// A menu that opens where the pointer went down, not from a trigger.
///
/// Painted through `deferred` and `anchored` so a right-click inside a dock panel covers the window
/// rather than being clipped to the panel. Dismissal is an outside click, the same as the
/// dropdown: the two behave the same way and neither uses a scrim.
pub fn context_menu(
    id: impl Into<ElementId>,
    at: Point<Pixels>,
    items: Vec<ContextItem>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    context_menu_on(1, id, at, items, on_pick, on_dismiss)
}

/// [`context_menu`], for one that a control inside a modal can open: `layer` is
/// [`MODAL_MENU_LAYER`] there, or the modal covers the menu.
pub fn context_menu_on(
    layer: usize,
    id: impl Into<ElementId>,
    at: Point<Pixels>,
    items: Vec<ContextItem>,
    on_pick: impl Fn(usize, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = id.into();
    super::overlay::raise();
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(px(8.))
            .child(context_panel(
                id,
                items,
                Some(Rc::new(on_pick)),
                Some(Rc::new(on_dismiss)),
            )),
    )
    .priority(layer)
}

/// The panel a context menu is. Exported so the style reference can draw one in place, without
/// the deferred layer a real right-click needs.
pub fn context_panel(
    id: impl Into<ElementId>,
    items: Vec<ContextItem>,
    on_pick: Option<IndexedAction>,
    on_dismiss: Option<Action>,
) -> impl IntoElement {
    let rows: Vec<_> = items
        .into_iter()
        .enumerate()
        .map(|(ix, item)| {
            if item.separator {
                return div()
                    .id(("menu-separator", ix))
                    .my_1()
                    .h(px(1.))
                    .flex_none()
                    .bg(theme::border());
            }
            let pick = on_pick.clone();
            let enabled = item.enabled;
            let mut row = div()
                .id(("menu-row", ix))
                .h(px(28.))
                .px_2()
                .flex()
                .items_center()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(if enabled {
                    theme::text()
                } else {
                    theme::text_faint()
                });
            // The glyph sits *before* the name rather than instead of it: these rows were moved
            // off an icon strip precisely so they would read as words, and a column of unlabelled
            // glyphs is that strip again with the names hidden behind a hover.
            if let Some(icon) = item.icon {
                row = row.gap_2().child(
                    icon.with_size(Size::Size(theme::icon_md()))
                        .text_color(theme::text_muted()),
                );
            }
            row = row.child(label_cell(item.label, item.detail));
            if item.cursor {
                row = row.bg(theme::hover());
            }

            // Hung on the row itself rather than on the label, so hovering anywhere across the
            // full width — including the dead part left of a short verb — answers it. The row
            // already carries an `.id`, which is what a tooltip needs.
            if let Some(tooltip) = item.tooltip {
                row = row.tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
                });
            }

            if enabled {
                row = row
                    .cursor_pointer()
                    .hover(|this| this.bg(theme::hover()).text_color(theme::text()));
                if let Some(pick) = pick {
                    row = row.on_click(move |_, window, cx| pick(ix, window, cx));
                }
            }

            row
        })
        .collect();

    div()
        .id(id)
        .min_w(px(180.))
        .p_1()
        .flex()
        .flex_col()
        .bg(theme::surface_raised())
        .border_l(px(theme::accent_edge()))
        .border_color(theme::accent())
        .shadow_lg()
        .font_weight(FontWeight::NORMAL)
        .occlude()
        .children(rows)
        // Same reason as the dropdown list in `menu_panel`: painted above whatever raised it, so
        // a click here must not also land on a control underneath.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(move |_, window, cx| {
            if let Some(dismiss) = on_dismiss.clone() {
                dismiss(window, cx);
            }
        })
}
