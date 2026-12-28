//! The tool strip: a row of chrome controls that degrades when its row runs short.
//!
//! **What fits stays. What does not fit moves into a More panel at the strip's end.** The strip
//! measures the width it got on the previous frame and the width of each control it drew, and
//! [`fit`] splits the controls into the shown run and the hidden run. Controls drop from the end
//! of the strip, so the order of what stays never changes. A pinned control drops last, only when
//! the strip has no room even for the pinned controls.
//!
//! Each control says what it becomes in the panel:
//!
//! - **A button** becomes a row: its icon, its label, its action.
//! - **A split button** stays one unit. On the strip the button and its chevron stay together. In
//!   the panel it is one row: a click on the row runs the button, and the chevron at the row's
//!   right end opens the same menu the strip's chevron opens.
//! - **Any other control** (a picker, a zoom stepper, a check box) moves into the panel whole, as
//!   a row with its label at the left and the control itself at the right. The panel stays open
//!   while the user works the control.
//! - **A separator** is a group boundary or decoration. On the strip a separator shows only
//!   between two shown controls, so no separator ever dangles at an edge or beside the More
//!   button. In the panel a group boundary becomes a horizontal rule between two hidden groups.
//!   Decoration is dropped.
//!
//! The strip takes its natural width as its flex basis and shrinks from there, so two strips on
//! opposite sides of one bar share the shortfall and never overlap.
//!
//! The kit knows nothing about the workbench: the actions are plain callbacks, and the state the
//! strip keeps between frames (the measured widths and, by default, whether its panel is open) is
//! its own, keyed by window and strip id.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Div, ElementId, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, RenderOnce, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, anchored, canvas, deferred, div, point, px,
};
use gpui_component::{Icon, IconName, Sizable as _, Size};

use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::menu::MENU_LAYER;
use crate::ui::kit::{Action, icon_button, icon_button_if};

/// A click handler the strip can call from two places: the control on the strip and its row in
/// the panel.
pub type ClickAction = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// How a strip decorates one element it builds itself — a `ui_id` mark, a live dot.
type Decorate = Box<dyn FnOnce(Stateful<Div>) -> Stateful<Div>>;

/// What opens the More panel at a point, in window coordinates.
type OpenAt = Rc<dyn Fn((f32, f32), &mut Window, &mut App)>;

/// The width of the strip's own More button when it is a square.
const MORE_SQUARE: f32 = 30.0;
/// The width of a rule: 1px and a 4px margin each side.
const RULE_WIDTH: f32 = 9.0;
/// How far two widths may differ and still count as one.
const EPSILON: f32 = 0.5;

// ── the split, as data ─────────────────────────────────────────────

/// One slot of a strip, as [`fit`] sees it: a control with its width, or a separator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Slot {
    /// A control. A pinned control is never hidden.
    Item { width: f32, pinned: bool },
    /// A separator. `group` marks a group boundary, which the panel keeps as a rule.
    Sep { width: f32, group: bool },
}

/// What [`fit`] decided: the slots drawn on the strip, the slots drawn in the panel, and whether
/// the More button shows. Both lists hold slot indices in strip order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fit {
    pub shown: Vec<usize>,
    pub hidden: Vec<usize>,
    pub more: bool,
}

/// Split `slots` for a strip `budget` wide, with `gap` between drawn slots and a More button
/// `more_width` wide. `always_more` keeps the More button for a strip whose panel holds rows of its
/// own.
///
/// Every control shows when everything fits. Otherwise the pinned controls show, and the other
/// controls show from the start of the strip until the next one does not fit. That control and
/// every unpinned control after it are hidden. When the pinned controls and the More button alone
/// do not fit, the pinned controls are hidden too, from the end. A separator shows only between two shown controls,
/// and one separator at most stands between them. The hidden list keeps the group separators that
/// fall between two hidden controls, one at most between them, and none at its ends.
pub fn fit(slots: &[Slot], budget: f32, gap: f32, more_width: f32, always_more: bool) -> Fit {
    let all: Vec<bool> = slots
        .iter()
        .map(|slot| matches!(slot, Slot::Item { .. }))
        .collect();
    if !always_more && width(slots, &all, gap, None) <= budget + EPSILON {
        return Fit {
            shown: shown(slots, &all),
            hidden: Vec::new(),
            more: false,
        };
    }

    let mut kept: Vec<bool> = slots
        .iter()
        .map(|slot| matches!(slot, Slot::Item { pinned: true, .. }))
        .collect();
    for (ix, slot) in slots.iter().enumerate() {
        if !matches!(slot, Slot::Item { pinned: false, .. }) {
            continue;
        }
        kept[ix] = true;
        if width(slots, &kept, gap, Some(more_width)) > budget + EPSILON {
            kept[ix] = false;
            break;
        }
    }
    // A strip too narrow even for its pinned controls drops them too, from the end: a pinned
    // control in the panel is reachable, one clipped at the strip's edge is not.
    for ix in (0..slots.len()).rev() {
        if width(slots, &kept, gap, Some(more_width)) <= budget + EPSILON {
            break;
        }
        if matches!(slots[ix], Slot::Item { pinned: true, .. }) {
            kept[ix] = false;
        }
    }

    let mut hidden = Vec::new();
    let mut seen = false;
    let mut pending = None;
    for (ix, slot) in slots.iter().enumerate() {
        match slot {
            Slot::Item { .. } if !kept[ix] => {
                if let Some(sep) = pending.take() {
                    hidden.push(sep);
                }
                hidden.push(ix);
                seen = true;
            }
            Slot::Item { .. } => {}
            Slot::Sep { group: true, .. } => {
                if seen && pending.is_none() {
                    pending = Some(ix);
                }
            }
            Slot::Sep { .. } => {}
        }
    }
    Fit {
        shown: shown(slots, &kept),
        hidden,
        more: true,
    }
}

/// The slots drawn on the strip when the controls marked in `kept` are drawn: those controls and
/// the first separator of each run between two of them.
fn shown(slots: &[Slot], kept: &[bool]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut seen = false;
    let mut pending = None;
    for (ix, slot) in slots.iter().enumerate() {
        match slot {
            Slot::Item { .. } if kept[ix] => {
                if seen && let Some(sep) = pending.take() {
                    out.push(sep);
                }
                pending = None;
                out.push(ix);
                seen = true;
            }
            Slot::Item { .. } => {}
            Slot::Sep { .. } => {
                if seen && pending.is_none() {
                    pending = Some(ix);
                }
            }
        }
    }
    out
}

/// How wide the strip draws the controls marked in `kept`, with a More button `more` wide.
fn width(slots: &[Slot], kept: &[bool], gap: f32, more: Option<f32>) -> f32 {
    let drawn = shown(slots, kept);
    let mut total: f32 = drawn
        .iter()
        .map(|&ix| match slots[ix] {
            Slot::Item { width, .. } | Slot::Sep { width, .. } => width,
        })
        .sum();
    let mut count = drawn.len();
    if let Some(more) = more {
        total += more;
        count += 1;
    }
    total + gap * count.saturating_sub(1) as f32
}

// ── rows ───────────────────────────────────────────────────────────

/// One row of the More panel: an icon, a label and the click behind it.
#[derive(Clone)]
pub struct StripRow {
    label: SharedString,
    icon: Option<Icon>,
    active: bool,
    enabled: bool,
    separator: bool,
    action: Option<ClickAction>,
    /// The chevron at the row's right end: its tooltip and its click.
    menu: Option<(SharedString, ClickAction)>,
}

impl StripRow {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            active: false,
            enabled: true,
            separator: false,
            action: None,
            menu: None,
        }
    }

    /// A rule between two groups of rows.
    pub fn separator() -> Self {
        Self {
            separator: true,
            enabled: false,
            ..Self::new("")
        }
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Draw the icon in the accent: the control is on (a toggle that is set, a panel that is open).
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Draw the row faint and take no click.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.action = Some(Rc::new(f));
        self
    }

    pub fn action(mut self, f: ClickAction) -> Self {
        self.action = Some(f);
        self
    }

    /// A chevron at the row's right end that opens a menu of its own.
    pub fn menu(mut self, tip: impl Into<SharedString>, f: ClickAction) -> Self {
        self.menu = Some((tip.into(), f));
        self
    }
}

// ── items ──────────────────────────────────────────────────────────

/// A split button's chevron: its id, tooltip, open state and click.
struct SplitMenu {
    id: ElementId,
    tip: SharedString,
    open: bool,
    on_click: ClickAction,
    decorate: Option<Decorate>,
}

enum Kind {
    Button {
        id: ElementId,
        /// Boxed: an icon is large, and the enum would carry its size in every variant.
        icon: Box<Icon>,
        tip: SharedString,
        label: Option<SharedString>,
        active: bool,
        enabled: bool,
        on_click: ClickAction,
        decorate: Option<Decorate>,
        menu: Option<SplitMenu>,
    },
    Element {
        element: AnyElement,
        overflow: Overflow,
    },
    Sep {
        line: bool,
        width: f32,
        group: bool,
    },
}

/// What a custom control becomes in the More panel.
enum Overflow {
    /// The control itself, in a row beside this label.
    Inline(SharedString),
    /// Menu rows of the caller's.
    Rows(Vec<StripRow>),
}

/// One slot of a [`ToolStrip`].
pub struct StripItem {
    key: SharedString,
    width: f32,
    pinned: bool,
    kind: Kind,
}

impl StripItem {
    /// An icon button: `icon_button` on the strip, a row in the panel. `tip` is the tooltip and,
    /// unless [`Self::label`] says otherwise, the row's label.
    pub fn button(
        id: &'static str,
        icon: impl Into<Icon>,
        tip: impl Into<SharedString>,
        active: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            key: id.into(),
            width: MORE_SQUARE,
            pinned: false,
            kind: Kind::Button {
                id: id.into(),
                icon: Box::new(icon.into()),
                tip: tip.into(),
                label: None,
                active,
                enabled: true,
                on_click: Rc::new(on_click),
                decorate: None,
                menu: None,
            },
        }
    }

    /// A control the strip does not build: a picker, a stepper, a check box, a custom button.
    /// `width` is the estimate used until the strip has measured it. By default the control moves
    /// into the panel whole, with no label; [`Self::inline`] names it and [`Self::rows`] replaces
    /// it with menu rows.
    pub fn element(key: impl Into<SharedString>, width: f32, element: impl IntoElement) -> Self {
        Self {
            key: key.into(),
            width,
            pinned: false,
            kind: Kind::Element {
                element: element.into_any_element(),
                overflow: Overflow::Inline(SharedString::default()),
            },
        }
    }

    /// A 1px rule between two groups. A group boundary unless [`Self::decorative`].
    pub fn rule() -> Self {
        Self {
            key: SharedString::default(),
            width: RULE_WIDTH,
            pinned: false,
            kind: Kind::Sep {
                line: true,
                width: RULE_WIDTH,
                group: true,
            },
        }
    }

    /// Whitespace between two groups. A group boundary unless [`Self::decorative`].
    pub fn gap(width: f32) -> Self {
        Self {
            key: SharedString::default(),
            width,
            pinned: false,
            kind: Kind::Sep {
                line: false,
                width,
                group: true,
            },
        }
    }

    /// A separator that only decorates: the panel drops it.
    pub fn decorative(mut self) -> Self {
        if let Kind::Sep { group, .. } = &mut self.kind {
            *group = false;
        }
        self
    }

    /// Keep this control on the strip while the strip has room for the pinned controls at all.
    pub fn pin(mut self) -> Self {
        self.pinned = true;
        self
    }

    /// The row's label, where the tooltip is too long to be one.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        if let Kind::Button { label, .. } = &mut self.kind {
            *label = Some(text.into());
        }
        self
    }

    /// Draw the button disabled: no hover, no click, a faint row in the panel.
    pub fn enabled(mut self, yes: bool) -> Self {
        if let Kind::Button { enabled, .. } = &mut self.kind {
            *enabled = yes;
        }
        self
    }

    /// Decorate the button the strip builds (a `ui_id` mark, a live dot).
    pub fn decorate(mut self, f: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static) -> Self {
        if let Kind::Button { decorate, .. } = &mut self.kind {
            *decorate = Some(Box::new(f));
        }
        self
    }

    /// Make the button a split button: a narrow chevron flush against it that opens a menu.
    pub fn menu(
        mut self,
        id: &'static str,
        tip: impl Into<SharedString>,
        open: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        if let Kind::Button { menu, .. } = &mut self.kind {
            *menu = Some(SplitMenu {
                id: id.into(),
                tip: tip.into(),
                open,
                on_click: Rc::new(on_click),
                decorate: None,
            });
            self.width = MORE_SQUARE + theme::split_chevron_width();
        }
        self
    }

    /// Decorate the split button's chevron.
    pub fn decorate_menu(
        mut self,
        f: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static,
    ) -> Self {
        if let Kind::Button {
            menu: Some(menu), ..
        } = &mut self.kind
        {
            menu.decorate = Some(Box::new(f));
        }
        self
    }

    /// Name a custom control in its panel row.
    pub fn inline(mut self, label: impl Into<SharedString>) -> Self {
        if let Kind::Element { overflow, .. } = &mut self.kind {
            *overflow = Overflow::Inline(label.into());
        }
        self
    }

    /// Replace a custom control with these rows in the panel.
    pub fn rows(mut self, rows: Vec<StripRow>) -> Self {
        if let Kind::Element { overflow, .. } = &mut self.kind {
            *overflow = Overflow::Rows(rows);
        }
        self
    }

    fn slot(&self, widths: &HashMap<SharedString, f32>) -> Slot {
        match self.kind {
            Kind::Sep { width, group, .. } => Slot::Sep { width, group },
            _ => Slot::Item {
                width: widths.get(&self.key).copied().unwrap_or(self.width),
                pinned: self.pinned,
            },
        }
    }
}

// ── state ──────────────────────────────────────────────────────────

/// What a strip remembers between frames.
#[derive(Default)]
struct StripState {
    /// The width the strip got on the last frame. `None` until it has been drawn once.
    budget: Option<f32>,
    /// The width each control was drawn at, by key.
    widths: HashMap<SharedString, f32>,
    /// Where the More button was drawn.
    more: Option<Bounds<Pixels>>,
    /// Where the panel is open, when the strip owns that state.
    open: Option<(f32, f32)>,
    /// Whether the strip owns that state. A strip whose caller owns it is never closed here.
    owned: bool,
    /// Whether the strip is aligned to its bar's right edge, so its panel opens leftward.
    end: bool,
}

type Shared = Rc<RefCell<StripState>>;

thread_local! {
    /// Per window and per strip id, so two windows never share a measurement.
    static STRIPS: RefCell<HashMap<(gpui::WindowId, SharedString), Shared>> =
        RefCell::new(HashMap::new());
}

/// Close the More panel of every strip in `window` that owns its own open state. Answers whether
/// one was open. Escape calls it (`AppState::cancel_dialog`), after the menus and before the
/// dialogs, because a More panel is a menu the window's state does not know about.
pub fn dismiss_open(window: &mut Window) -> bool {
    let id = window.window_handle().window_id();
    let closed = STRIPS.with(|strips| {
        let mut closed = false;
        for ((win, _), state) in strips.borrow().iter() {
            let mut state = state.borrow_mut();
            if *win == id && state.owned && state.open.take().is_some() {
                closed = true;
            }
        }
        closed
    });
    if closed {
        window.refresh();
    }
    closed
}

/// Open the More panel of the strip `id` in `window`, under its More button, as a click on the
/// button does. Answers `false` when the strip has no More button drawn or does not own its open
/// state. For the headless capture, which has no pointer.
pub fn open_more(window: &mut Window, id: &str) -> bool {
    let key = (
        window.window_handle().window_id(),
        SharedString::from(id.to_string()),
    );
    let opened = STRIPS.with(|strips| {
        let strips = strips.borrow();
        let Some(state) = strips.get(&key) else {
            return false;
        };
        let mut state = state.borrow_mut();
        let Some(b) = state.more.filter(|_| state.owned) else {
            return false;
        };
        let x = if state.end { b.right() } else { b.left() };
        state.open = Some((f32::from(x), f32::from(b.bottom())));
        true
    });
    if opened {
        window.refresh();
    }
    opened
}

fn state_for(window: &Window, id: &SharedString) -> Shared {
    STRIPS.with(|strips| {
        strips
            .borrow_mut()
            .entry((window.window_handle().window_id(), id.clone()))
            .or_default()
            .clone()
    })
}

/// A canvas over its parent that reports the parent's bounds once laid out.
fn measure(report: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static) -> impl IntoElement {
    canvas(
        move |bounds, window: &mut Window, cx: &mut App| report(bounds, window, cx),
        |_, _, _: &mut Window, _: &mut App| {},
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .size_full()
}

/// Who owns the panel's open state, when the caller does.
struct Owner {
    at: Option<(f32, f32)>,
    on_open: OpenAt,
    on_dismiss: Action,
}

// ── the strip ──────────────────────────────────────────────────────

/// A row of chrome controls that moves what does not fit into a More panel. See the module
/// documentation for the rules.
#[derive(IntoElement)]
pub struct ToolStrip {
    id: SharedString,
    items: Vec<StripItem>,
    end: bool,
    gap: f32,
    flush: bool,
    chevron: bool,
    shrink: f32,
    tail: Vec<StripRow>,
    owner: Option<Owner>,
    decorate: Option<Decorate>,
    decorate_more: Option<Decorate>,
}

impl ToolStrip {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            items: Vec::new(),
            end: false,
            gap: 4.0,
            flush: false,
            chevron: false,
            shrink: 1.0,
            tail: Vec::new(),
            owner: None,
            decorate: None,
            decorate_more: None,
        }
    }

    pub fn item(mut self, item: StripItem) -> Self {
        self.items.push(item);
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = StripItem>) -> Self {
        self.items.extend(items);
        self
    }

    /// Align the controls to the strip's right edge, for a strip at the right of its bar. The
    /// panel then opens leftward from the More button.
    pub fn end(mut self) -> Self {
        self.end = true;
        self
    }

    /// The space between two drawn controls, in pixels. 4 by default.
    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Chrome-row buttons: every button the strip builds takes the row's full height.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Draw the More button as a split chevron, flush against the last control on the strip. For
    /// a strip whose last control is pinned and whose More holds that control's own menu.
    pub fn more_as_chevron(mut self) -> Self {
        self.chevron = true;
        self
    }

    /// How much this strip gives up, against the other shrinking things in its bar. 1 by default.
    pub fn shrink(mut self, weight: f32) -> Self {
        self.shrink = weight;
        self
    }

    /// Rows the panel always holds, after the hidden controls. With a tail the More button always
    /// shows. A tail row whose label repeats a hidden control's row is drawn once.
    pub fn tail(mut self, rows: Vec<StripRow>) -> Self {
        self.tail = rows;
        self
    }

    /// Hand the panel's open state to the caller: `at` is where it is open, `on_open` is told
    /// where to open it, `on_dismiss` closes it. Without this the strip keeps the state itself.
    pub fn open_state(
        mut self,
        at: Option<(f32, f32)>,
        on_open: impl Fn((f32, f32), &mut Window, &mut App) + 'static,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.owner = Some(Owner {
            at,
            on_open: Rc::new(on_open),
            on_dismiss: Rc::new(on_dismiss),
        });
        self
    }

    /// Decorate the strip's root (a `ui_id` mark).
    pub fn decorate(mut self, f: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static) -> Self {
        self.decorate = Some(Box::new(f));
        self
    }

    /// Decorate the More button (a `ui_id` mark).
    pub fn decorate_more(
        mut self,
        f: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static,
    ) -> Self {
        self.decorate_more = Some(Box::new(f));
        self
    }
}

impl RenderOnce for ToolStrip {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let state = state_for(window, &self.id);
        {
            let mut state = state.borrow_mut();
            state.owned = self.owner.is_none();
            state.end = self.end;
        }
        let more_width = if self.chevron {
            theme::split_chevron_width()
        } else {
            MORE_SQUARE
        };
        let always_more = !self.tail.is_empty();
        let (slots, budget) = {
            let state = state.borrow();
            let slots: Vec<Slot> = self
                .items
                .iter()
                .map(|item| item.slot(&state.widths))
                .collect();
            (slots, state.budget.unwrap_or(f32::INFINITY))
        };
        let split = fit(&slots, budget, self.gap, more_width, always_more);
        let all: Vec<bool> = slots
            .iter()
            .map(|slot| matches!(slot, Slot::Item { .. }))
            .collect();
        let natural = width(&slots, &all, self.gap, always_more.then_some(more_width));
        let (drawn, gap) = (split.clone(), self.gap);
        let keys: Vec<SharedString> = self.items.iter().map(|item| item.key.clone()).collect();

        // A strip with nothing hidden draws no More button, so it has no place to open from.
        if !split.more {
            state.borrow_mut().more = None;
        }
        // Where the panel is open, and how to open and close it.
        let open_at = match &self.owner {
            Some(owner) => owner.at,
            None => {
                if !split.more {
                    state.borrow_mut().open = None;
                }
                state.borrow().open
            }
        };
        let (on_open, on_dismiss): (OpenAt, Action) = match self.owner {
            Some(owner) => (owner.on_open, owner.on_dismiss),
            None => {
                let opener = state.clone();
                let closer = state.clone();
                (
                    Rc::new(move |at, window: &mut Window, _: &mut App| {
                        opener.borrow_mut().open = Some(at);
                        window.refresh();
                    }),
                    Rc::new(move |window: &mut Window, _: &mut App| {
                        closer.borrow_mut().open = None;
                        window.refresh();
                    }),
                )
            }
        };

        // Every control is built once: on the strip, or in the panel.
        let mut shown: Vec<AnyElement> = Vec::new();
        let mut panel: Vec<AnyElement> = Vec::new();
        let mut panel_labels: Vec<SharedString> = Vec::new();
        let mut items: Vec<Option<StripItem>> = self.items.into_iter().map(Some).collect();

        for &ix in &split.shown {
            let Some(item) = items[ix].take() else {
                continue;
            };
            shown.push(strip_element(item, self.flush, &state));
        }
        let mut row_ix = 0usize;
        for &ix in &split.hidden {
            let Some(item) = items[ix].take() else {
                continue;
            };
            for (row, label) in panel_element(item, &self.id, &mut row_ix, on_dismiss.clone()) {
                panel.push(row);
                if let Some(label) = label {
                    panel_labels.push(label);
                }
            }
        }
        let tail: Vec<StripRow> = self
            .tail
            .into_iter()
            .filter(|row| row.separator || !panel_labels.contains(&row.label))
            .collect();
        let tail_has_rows = tail.iter().any(|row| !row.separator);
        if tail_has_rows {
            if !panel.is_empty() {
                panel.push(panel_rule(&self.id, &mut row_ix));
            }
            for row in tail {
                panel.push(panel_row(row, &self.id, &mut row_ix, on_dismiss.clone()));
            }
        }

        // The More button, and the panel it opens.
        let more = split.more.then(|| {
            let open = open_at.is_some();
            let bounds = state.clone();
            let end = self.end;
            let close = on_dismiss.clone();
            let click = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                // A second click on More closes the panel it opened.
                if open {
                    close(window, cx);
                    return;
                }
                let at = bounds.borrow().more.map(|b| {
                    let x = if end { b.right() } else { b.left() };
                    (f32::from(x), f32::from(b.bottom()))
                });
                if let Some(at) = at {
                    on_open(at, window, cx);
                }
            };
            let mut button = if self.chevron {
                split_chevron((self.id.clone(), 0usize), open, "More", click)
            } else {
                icon_button(
                    (self.id.clone(), 0usize),
                    IconName::Ellipsis,
                    "More",
                    open,
                    click,
                )
            };
            if self.flush || self.chevron {
                button = button.h_full();
            }
            let report = state.clone();
            // Where the button is matters only at the next click: no new frame is asked for.
            button = button.relative().child(measure(move |b, _, _| {
                report.borrow_mut().more = Some(b);
            }));
            if let Some(decorate) = self.decorate_more {
                button = decorate(button);
            }
            button.into_any_element()
        });
        if let Some(more) = more {
            // A chevron hangs off the last control, flush, as the strip's own split button.
            if self.chevron
                && let Some(last) = shown.pop()
            {
                shown.push(
                    div()
                        .h_full()
                        .flex()
                        .flex_none()
                        .items_center()
                        .child(last)
                        .child(more)
                        .into_any_element(),
                );
            } else {
                shown.push(more);
            }
        }

        let panel = (split.more && !panel.is_empty())
            .then_some(open_at)
            .flatten()
            .map(|at| {
                let dismiss = on_dismiss.clone();
                let button = state.clone();
                super::overlay::raise();
                deferred(
                    anchored()
                        .position(point(px(at.0), px(at.1)))
                        .anchor(if self.end {
                            Anchor::TopRight
                        } else {
                            Anchor::TopLeft
                        })
                        .snap_to_window_with_margin(px(8.))
                        .child(
                            div()
                                .id((self.id.clone(), 1usize))
                                .min_w(px(200.))
                                .p_1()
                                .flex()
                                .flex_col()
                                .bg(theme::surface_raised())
                                .border_l(px(theme::accent_edge()))
                                .border_color(theme::accent())
                                .shadow_lg()
                                .occlude()
                                .children(panel)
                                // Painted over whatever raised it: a click here must not also
                                // land on a control underneath.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                // A press on the More button is left to its click, which
                                // closes the panel. Closing here too would let that click
                                // open it again.
                                .on_mouse_down_out(move |event, window, cx| {
                                    let on_more = button
                                        .borrow()
                                        .more
                                        .is_some_and(|b| b.contains(&event.position));
                                    if !on_more {
                                        dismiss(window, cx);
                                    }
                                }),
                        ),
                )
                .priority(MENU_LAYER)
            });

        let report = state.clone();
        let mut root = div()
            .id(self.id.clone())
            .relative()
            .h_full()
            .flex()
            .items_center()
            // Never narrower than its More button: a strip squeezed below that would clip the one
            // way to what it hides.
            .min_w(px(if slots.is_empty() { 0. } else { more_width }))
            .overflow_hidden()
            .flex_basis(px(natural))
            .flex_shrink(self.shrink)
            .gap(px(self.gap))
            .children(shown)
            // After the controls, so their widths are this frame's. A new frame is worth its cost
            // only when it draws other controls or asks for another width.
            .child(measure(move |bounds, window, cx| {
                let budget = f32::from(bounds.size.width);
                let mut state = report.borrow_mut();
                state.budget = Some(budget);
                let slots: Vec<Slot> = slots
                    .iter()
                    .zip(&keys)
                    .map(|(slot, key)| match (*slot, state.widths.get(key)) {
                        (Slot::Item { pinned, .. }, Some(&width)) => Slot::Item { width, pinned },
                        (slot, _) => slot,
                    })
                    .collect();
                let now = width(&slots, &all, gap, always_more.then_some(more_width));
                if fit(&slots, budget, gap, more_width, always_more) != drawn
                    || (now - natural).abs() > EPSILON
                {
                    super::settle(window, cx);
                }
            }))
            .children(panel);
        if self.end {
            root = root.justify_end();
        }
        if let Some(decorate) = self.decorate {
            root = decorate(root);
        }
        root
    }
}

/// `event` moved to `at`: a menu a caller opens at the click's position then opens at `at`, an
/// edge of the control, rather than wherever the pointer happened to be. Only a mouse click moves.
fn click_at(event: &ClickEvent, at: Point<Pixels>) -> ClickEvent {
    let mut event = event.clone();
    if let ClickEvent::Mouse(mouse) = &mut event {
        mouse.down.position = at;
        mouse.up.position = at;
    }
    event
}

/// Wrap a chevron's click so the menu it opens hangs from an edge of `bounds`, measured on the
/// last frame: `edge` picks the point. The menus clamp themselves to the window
/// (`snap_to_window_with_margin`), so a strip that shrank to the window's edge still opens its
/// lists inside it.
fn anchored_click(
    bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    edge: fn(Bounds<Pixels>) -> Point<Pixels>,
    f: ClickAction,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |event, window, cx| match bounds.get() {
        Some(b) => f(&click_at(event, edge(b)), window, cx),
        None => f(event, window, cx),
    }
}

/// A canvas that keeps its parent's bounds in `cell`.
fn keep_bounds(cell: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    measure(move |b, _, _| cell.set(Some(b)))
}

/// One control as the strip draws it, wrapped so the strip can measure it.
fn strip_element(item: StripItem, flush: bool, state: &Shared) -> AnyElement {
    let key = item.key.clone();
    let element = match item.kind {
        Kind::Sep { line, width, .. } => {
            return if line {
                rule().into_any_element()
            } else {
                div().w(px(width)).flex_none().into_any_element()
            };
        }
        Kind::Element { element, .. } => element,
        Kind::Button {
            id,
            icon,
            tip,
            active,
            enabled,
            on_click,
            decorate,
            menu,
            ..
        } => {
            let mut button = if enabled {
                icon_button(id, *icon, tip, active, move |e, w, cx| on_click(e, w, cx))
            } else {
                icon_button_if(id, *icon, tip, false, move |e, w, cx| on_click(e, w, cx))
            };
            if flush {
                button = button.h_full();
            }
            if let Some(decorate) = decorate {
                button = decorate(button);
            }
            match menu {
                None => button.into_any_element(),
                Some(menu) => {
                    // The chevron's list hangs under the chevron, not under the pointer.
                    let cell = Rc::new(std::cell::Cell::new(None));
                    let mut chevron = split_chevron(
                        menu.id,
                        menu.open,
                        menu.tip,
                        anchored_click(cell.clone(), |b| b.bottom_left(), menu.on_click),
                    )
                    .relative()
                    .child(keep_bounds(cell));
                    if let Some(decorate) = menu.decorate {
                        chevron = decorate(chevron);
                    }
                    split_pair().child(button).child(chevron).into_any_element()
                }
            }
        }
    };
    let report = state.clone();
    div()
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .relative()
        .child(element)
        .child(measure(move |bounds, _, _| {
            let got = f32::from(bounds.size.width);
            report.borrow_mut().widths.insert(key.clone(), got);
        }))
        .into_any_element()
}

/// One hidden slot as the panel draws it: rows, each with the label a tail row may repeat.
fn panel_element(
    item: StripItem,
    id: &SharedString,
    row_ix: &mut usize,
    dismiss: Action,
) -> Vec<(AnyElement, Option<SharedString>)> {
    match item.kind {
        Kind::Sep { .. } => vec![(panel_rule(id, row_ix), None)],
        Kind::Button {
            icon,
            tip,
            label,
            active,
            enabled,
            on_click,
            menu,
            ..
        } => {
            let label = label.unwrap_or(tip);
            let mut row = StripRow::new(label.clone())
                .icon(*icon)
                .active(active)
                .enabled(enabled)
                .action(on_click);
            if let Some(menu) = menu {
                row = row.menu(menu.tip, menu.on_click);
            }
            vec![(panel_row(row, id, row_ix, dismiss), Some(label))]
        }
        Kind::Element { element, overflow } => match overflow {
            Overflow::Inline(label) => {
                *row_ix += 1;
                let row = div()
                    .id((id.clone(), 100 + *row_ix))
                    .min_h(px(32.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_label(label)
                    .child(element);
                vec![(row.into_any_element(), None)]
            }
            Overflow::Rows(rows) => rows
                .into_iter()
                .map(|row| {
                    let label = (!row.separator).then(|| row.label.clone());
                    (panel_row(row, id, row_ix, dismiss.clone()), label)
                })
                .collect(),
        },
    }
}

/// The label slot of an inline row: the label, muted, taking the free width. With no label the
/// control sits at the row's start.
trait WhenLabel {
    fn when_label(self, label: SharedString) -> Self;
}

impl WhenLabel for Stateful<Div> {
    fn when_label(self, label: SharedString) -> Self {
        if label.is_empty() {
            return self;
        }
        self.child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_muted())
                .child(label),
        )
    }
}

fn panel_rule(id: &SharedString, row_ix: &mut usize) -> AnyElement {
    *row_ix += 1;
    div()
        .id((id.clone(), 100 + *row_ix))
        .my_1()
        .h(px(1.))
        .flex_none()
        .bg(theme::border())
        .into_any_element()
}

/// One menu row of the panel. A click closes the panel first, then runs the row.
fn panel_row(row: StripRow, id: &SharedString, row_ix: &mut usize, dismiss: Action) -> AnyElement {
    if row.separator {
        return panel_rule(id, row_ix);
    }
    *row_ix += 1;
    let enabled = row.enabled && row.action.is_some();
    let icon_colour = if !enabled {
        theme::text_faint()
    } else if row.active {
        theme::accent()
    } else {
        theme::text_muted()
    };
    let mut el = div()
        .id((id.clone(), 100 + *row_ix))
        .h(px(28.))
        .pl_2()
        .flex()
        .items_center()
        .gap_2()
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(if enabled {
            theme::text()
        } else {
            theme::text_faint()
        });
    el = match row.icon {
        Some(icon) => el.child(
            icon.with_size(Size::Size(theme::icon_md()))
                .text_color(icon_colour),
        ),
        None => el.child(div().size(theme::icon_md()).flex_none()),
    };
    el = el.child(
        div()
            .flex_1()
            .min_w(px(0.))
            .pr_2()
            .truncate()
            .child(row.label),
    );
    if let Some((tip, on_menu)) = row.menu {
        let dismiss = dismiss.clone();
        // The list opens beside the row, its top level with the row's, as a submenu cascades.
        // The panel closes as it opens: one menu is open at a time.
        let cell = Rc::new(std::cell::Cell::new(None));
        let on_menu = anchored_click(cell.clone(), |b| b.top_right(), on_menu);
        el = el.relative().child(keep_bounds(cell)).child(
            div()
                .id((id.clone(), 1000 + *row_ix))
                .w(px(theme::split_chevron_width()))
                .h_full()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .with_size(Size::Size(theme::icon_sm()))
                        .text_color(theme::text_muted()),
                )
                .on_click(move |event, window, cx| {
                    cx.stop_propagation();
                    dismiss(window, cx);
                    on_menu(event, window, cx);
                })
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                }),
        );
    } else {
        el = el.pr_2();
    }
    if enabled && let Some(action) = row.action {
        el = el
            .cursor_pointer()
            .hover(|this| this.bg(theme::hover()))
            .on_click(move |event, window, cx| {
                dismiss(window, cx);
                action(event, window, cx);
            });
    }
    el.into_any_element()
}

// ── split buttons ──────────────────────────────────────────────────

/// The 1px rule between two groups of chrome controls.
pub fn rule() -> Div {
    div()
        .w(px(1.))
        .h(px(18.))
        .mx_1()
        .flex_none()
        .bg(theme::border())
}

/// The container of a split button: the control and its chevron, flush, as one thing.
pub fn split_pair() -> Div {
    div().h_full().flex().flex_none().items_center()
}

/// The narrow chevron half of a split button — the way in that is smaller than the control it
/// hangs off, so the pair reads as one action with a second, quieter door beside it (`T-266`).
///
/// Not an [`icon_button`]: the kit's button is square by rule, and this one is deliberately not.
/// Every split chevron is drawn through here, so they are one shape.
pub fn split_chevron(
    id: impl Into<ElementId>,
    open: bool,
    tip: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip: SharedString = tip.into();
    let mut root = div()
        .id(id)
        .w(px(theme::split_chevron_width()))
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer();
    if open {
        root = root.bg(theme::accent_soft());
    }
    root.hover(|this| this.bg(theme::hover()))
        .child(
            Icon::new(IconName::ChevronDown)
                .with_size(Size::Size(theme::icon_sm()))
                .text_color(if open {
                    theme::accent()
                } else {
                    theme::text_muted()
                }),
        )
        .on_click(on_click)
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
        })
}
