//! The navigator: the Markdown view's jump popover (`ui::mdview::outline`) over the runbook's
//! rows. It lists the headings and the code cells in document order, a cell under the heading
//! above it, each cell as `#id` with a status dot. The header's control (`N headings · M cells`)
//! opens it; a pick scrolls the list to the row and selects the cell. The entry for the section at
//! the top of the view is marked.

use gpui::{FocusHandle, ListOffset, ListState};

use super::*;
use crate::ui::mdview::outline::{Jump, JumpHooks};
use crate::ui::mdview::structure::{Item, Mark, Structure, Target, Tone};

/// The popover's host: a small entity per tab, because `JumpHooks` reaches its state through a
/// field of the entity that owns it. The window observes it and draws again when it changes.
pub(super) struct Nav {
    jump: Jump,
    key: Key,
    list: Option<ListState>,
    focus: Option<FocusHandle>,
    /// The cell drawn at each row, for a pick to select.
    cells: HashMap<usize, String>,
    /// The layout `cells` was taken from (`Layout::serial`).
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
            if let Some(cell) = nav.cells.get(&row).cloned() {
                with_tab(cx, &nav.key, |t| {
                    t.selected = Some(cell);
                    t.result = None;
                });
            }
            cx.notify();
        },
        closed: |nav, window, cx| {
            if let Some(focus) = &nav.focus {
                window.focus(focus, cx);
            }
        },
    };

    pub(super) fn is_open(&self) -> bool {
        self.jump.is_open()
    }
}

/// Opens the popover with the focus in its search field (Cmd/Ctrl-Shift-N). Nothing happens
/// before the first draw made the navigator.
pub(super) fn open(key: &Key, window: &mut Window, cx: &mut Context<AppState>) {
    if let Some(nav) = md_tab(cx, key).nav.as_ref().map(|(n, _)| n.clone()) {
        nav.update(cx, |n, cx| Nav::HOOKS.open(n, window, cx));
    }
}

/// The runbook's places: its headings and its cells.
struct Places {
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

/// A cell's dot: its step's (or check's) state as a colour, a ring for a state that shares its
/// colour with a commoner one.
fn mark(cell: &kubiq_runbook::model::Cell, snap: Option<&kubiq_proto::runbook::Snapshot>) -> Mark {
    let filled = |tone| Mark {
        tone,
        hollow: false,
    };
    let ring = |tone| Mark { tone, hollow: true };
    if cell.prelude {
        return ring(Tone::Accent);
    }
    let Some(snap) = snap else {
        return filled(Tone::Idle);
    };
    if let Some(step) = snap.states.step(&cell.id) {
        return match step.state {
            StepState::Waiting | StepState::Ready => filled(Tone::Idle),
            StepState::Running | StepState::Checking => filled(Tone::Running),
            StepState::Done => filled(Tone::Done),
            StepState::Overridden => ring(Tone::Done),
            StepState::Failed | StepState::TimedOut | StepState::Cancelled => filled(Tone::Failed),
            StepState::Invalid => ring(Tone::Failed),
            StepState::Stale => filled(Tone::Stale),
            StepState::Interrupted => ring(Tone::Stale),
            StepState::Skipped => filled(Tone::Muted),
        };
    }
    let check = snap
        .states
        .steps
        .iter()
        .flat_map(|s| s.checks.iter())
        .find(|c| c.cell == cell.id);
    match check.map(|c| c.state) {
        Some(CheckState::Passed) => filled(Tone::Done),
        Some(CheckState::Failed) => filled(Tone::Failed),
        Some(CheckState::Running) => filled(Tone::Running),
        Some(CheckState::Pending) => filled(Tone::Stale),
        Some(CheckState::Waiting) | None => filled(Tone::Idle),
    }
}

/// The places of `layout`, in row order: a heading at its level, a cell one level under the
/// heading above it.
fn places(
    layout: &Layout,
    book: &Runbook,
    snap: Option<&kubiq_proto::runbook::Snapshot>,
    top: usize,
) -> Places {
    let mut items = Vec::new();
    let mut heading = layout.headings.iter().peekable();
    let mut level = 0u8;
    for (row, item) in layout.rows.iter().enumerate() {
        while let Some((_, l, text)) = heading.next_if(|(r, _, _)| *r == row) {
            level = *l;
            items.push(Item {
                target: Target::Block(row),
                depth: l.saturating_sub(1),
                label: text.clone(),
                mark: None,
            });
        }
        if let Row::Cell { cell, .. } = item
            && let Some(cell) = book.cells.get(*cell)
        {
            items.push(Item {
                target: Target::Block(row),
                depth: level,
                label: if cell.prelude {
                    format!("#{} · prelude", cell.id)
                } else {
                    format!("#{}", cell.id)
                },
                mark: Some(mark(cell, snap)),
            });
        }
    }
    let current = items
        .iter()
        .rposition(|i| matches!(i.target, Target::Block(r) if r <= top));
    Places { items, current }
}

/// The tab's navigator entity, made on the first draw, and kept current with the list.
pub(super) fn nav_entity(
    key: &Key,
    layout: &Layout,
    book: &Runbook,
    cx: &mut Context<AppState>,
) -> Entity<Nav> {
    let existing = md_tab(cx, key).nav.as_ref().map(|(n, _)| n.clone());
    let nav = match existing {
        Some(nav) => nav,
        None => {
            let nav = cx.new(|_| Nav {
                jump: Jump::default(),
                key: key.clone(),
                list: None,
                focus: None,
                cells: HashMap::new(),
                serial: None,
            });
            let watch = cx.observe(&nav, |_this, _, cx| cx.notify());
            md_tab(cx, key).nav = Some((nav.clone(), watch));
            nav
        }
    };
    // Taken once for each layout: the list, the focus and the rows do not change between them.
    if nav.read(cx).serial == Some(layout.serial) {
        return nav;
    }
    let list = md_tab(cx, key).list.clone();
    let focus = runbooks(cx).tabs.get(key).and_then(|t| t.focus.clone());
    let cells: HashMap<usize, String> = layout
        .rows
        .iter()
        .enumerate()
        .filter_map(|(row, r)| match r {
            Row::Cell { cell, .. } => book.cells.get(*cell).map(|c| (row, c.id.clone())),
            _ => None,
        })
        .collect();
    let serial = layout.serial;
    nav.update(cx, |n, _| {
        n.list = list;
        n.focus = focus;
        n.cells = cells;
        n.serial = Some(serial);
    });
    nav
}

/// The popover, while it is open.
pub(super) fn overlay(
    key: &Key,
    nav: &Entity<Nav>,
    layout: &Layout,
    book: &Runbook,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if !nav.read(cx).is_open() {
        return None;
    }
    let snap = runbooks(cx).tabs.get(key).and_then(|t| t.snapshot.clone());
    let top = md_tab(cx, key)
        .list
        .as_ref()
        .map_or(0, |l| l.logical_scroll_top().item_ix);
    let places = places(layout, book, snap.as_deref(), top);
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

/// The header slot: how many headings and cells, and a press opens the navigator. Not drawn in
/// Source, where the rows are not on screen.
pub(super) fn control(
    app: &AppState,
    file: &crate::state::editor::OpenFile,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(project) = app.project(cx) else {
        return div().into_any_element();
    };
    if file.layout == ViewLayout::Source {
        return div().into_any_element();
    }
    let key: Key = (project, file.path.clone());
    let window = cx.entity_id();
    let Some((nav, counts)) = cx.try_global::<MdTabs>().and_then(|tabs| {
        let tab = tabs.0.get(&(key.clone(), window))?;
        let layout = tab.layout.as_ref()?;
        let cells = layout
            .rows
            .iter()
            .filter(|r| matches!(r, Row::Cell { .. }))
            .count();
        Some((tab.nav.as_ref()?.0.clone(), (layout.headings.len(), cells)))
    }) else {
        return div().into_any_element();
    };
    div()
        .id(eid("rb-nav", &key.1))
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
        .child(format!("{} headings · {} cells", counts.0, counts.1))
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
