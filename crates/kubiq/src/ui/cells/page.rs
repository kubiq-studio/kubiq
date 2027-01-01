//! What one tab of a cell document keeps of its view, in one window: its virtualised list, the
//! Markdown sections' selections and toolbars, the find bar, the navigator, the minimap. Both
//! viewers keep the same record, so they scroll, search and jump the same way.
//!
//! It holds view state of `ui::mdview` and `gpui` types, so it lives here and not in `state/`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ListState,
    ParentElement as _, SharedString, Stateful, Styled as _, Window, div,
};
use kubiq_md::Document;
use kubiq_proto::ids::ProjectId;

use super::find::{self, FindState};
use super::minimap::{self, Mini};
use super::navigator::Nav;
use crate::app::AppState;
use crate::ui::mdview::{
    self,
    blocks::Metrics,
    selection::Selection,
    zoom::{Action as MdAction, BlockUi, ToolHandler, Zoom},
};

/// A cell document: its project and its project-relative path.
pub type Key = (ProjectId, String);

/// A section of the document (a row's Markdown, a cell). The viewer names it: the runbook by its
/// block, the notebook by a hash of the cell's id.
pub type Section = u64;

#[derive(Default)]
pub struct Page {
    pub selections: HashMap<Section, Selection>,
    pub ui: HashMap<Section, HashMap<usize, BlockUi>>,
    pub zoom: Option<Zoom>,
    pub width: Rc<Cell<f32>>,
    /// The body's virtualised list: its scroll and each row's measured height.
    pub list: Option<ListState>,
    /// A link's or an indicator's pending jump: a cell id or a heading's slug.
    pub jump: Option<String>,
    /// The find bar and its hits.
    pub find: FindState,
    /// The navigator's host entity, and the window's watch on it.
    pub nav: Option<(Entity<Nav>, gpui::Subscription)>,
    /// The running indicator: which running cell its next click goes to, and whether its
    /// one-second redraw is pending.
    pub running_at: usize,
    pub ticking: bool,
    pub mini: Rc<RefCell<Mini>>,
    /// The list's focus, which the find bar and the navigator give back when they close.
    pub focus: Option<gpui::FocusHandle>,
}

/// Keyed by the document and the window (its `AppState` entity): each window keeps its own scroll,
/// row heights, find and navigator over the same document.
#[derive(Default)]
struct Pages(HashMap<(Key, gpui::EntityId), Page>);

impl gpui::Global for Pages {}

pub fn page<'a>(cx: &'a mut Context<AppState>, key: &Key) -> &'a mut Page {
    let window = cx.entity_id();
    cx.default_global::<Pages>()
        .0
        .entry((key.clone(), window))
        .or_default()
}

/// The navigator of `key` in `window`, once its first draw made one.
pub(super) fn nav_of(cx: &gpui::App, key: &Key, window: gpui::EntityId) -> Option<Entity<Nav>> {
    cx.try_global::<Pages>()?
        .0
        .get(&(key.clone(), window))?
        .nav
        .as_ref()
        .map(|(nav, _)| nav.clone())
}

/// The page's metrics, as the Markdown view measures them, for a column as wide as the document's
/// body and with no page margins of its own: the body pads, a section only sets type.
pub fn metrics(
    app: &AppState,
    key: &Key,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Metrics {
    let viewport = window.viewport_size();
    let width = match page(cx, key).width.get() {
        w if w > 0.0 => w,
        _ => f32::from(viewport.width) * 0.6,
    };
    let mut m = Metrics::measure(
        window,
        &app.md_view_config(),
        width,
        f32::from(viewport.height),
        0.0,
    );
    m.inset = 0.0;
    m.margin = 0.0;
    m.tail = 0.0;
    m.breakout = width.max(m.column);
    let (entity, k) = (cx.entity(), key.clone());
    m.with_link_handler(Rc::new(move |dest: &SharedString, _window, cx| {
        let (dest, k) = (dest.to_string(), k.clone());
        entity.update(cx, |this, cx| match dest.strip_prefix('#') {
            // In this document: a cell id or a heading's slug.
            Some(target) => {
                page(cx, &k).jump = Some(target.to_string());
                cx.notify();
            }
            None => this.follow_link(&k.1, &dest, cx),
        });
    }))
}

/// One Markdown section, drawn block by block by the Markdown view (`mdview::blocks::row`): tables,
/// code with its toolbar, mermaid, images, lists, links, the text selection and the zoom.
pub fn section(
    key: &Key,
    i: Section,
    doc: Rc<Document>,
    metrics: &Metrics,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let (selection, ui) = {
        let tab = page(cx, key);
        let fresh = !tab.selections.contains_key(&i);
        let selection = tab.selections.entry(i).or_default().clone();
        if fresh {
            let weak = entity.downgrade();
            selection.set_notify(Rc::new(move |cx| {
                weak.update(cx, |_, cx| cx.notify()).ok();
            }));
        }
        (selection, tab.ui.get(&i).cloned().unwrap_or_default())
    };
    let tools: ToolHandler = {
        let (k, doc) = (key.clone(), doc.clone());
        Rc::new(move |at, action, _window, cx| {
            let (k, doc) = (k.clone(), doc.clone());
            entity.update(cx, |_this, cx| {
                let tab = page(cx, &k);
                match action {
                    MdAction::Expand => {
                        let ui = tab.ui.get(&i).cloned().unwrap_or_default();
                        tab.zoom = Zoom::find(&doc, at, &ui);
                    }
                    MdAction::Source => {
                        let b = tab.ui.entry(i).or_default().entry(at).or_default();
                        b.source = !b.source;
                    }
                    MdAction::Width => {
                        let b = tab.ui.entry(i).or_default().entry(at).or_default();
                        b.width = b.width.next();
                    }
                }
                cx.notify();
            });
        })
    };
    let m = metrics
        .clone()
        .with_selection(selection)
        .with_tools(tools, Rc::new(ui));
    // The find's hits in this section, highlighted as the Markdown view does.
    let find = find::prose_find(key, i, cx);
    div()
        .w_full()
        .flex()
        .flex_col()
        .children(
            (0..doc.blocks.len()).map(|ix| mdview::blocks::row(&doc, ix, &m, find.as_ref(), None)),
        )
        .into_any_element()
}

/// Under the body: records its width for the next frame's measure, and follows a text-selection
/// drag on the window, as the Markdown view does — a drag leaves the block it started in.
pub fn backdrop(key: &Key, cx: &mut Context<AppState>) -> AnyElement {
    let (width, selections) = {
        let tab = page(cx, key);
        (
            tab.width.clone(),
            tab.selections.values().cloned().collect::<Vec<_>>(),
        )
    };
    let drag = selections;
    gpui::canvas(
        move |bounds, window, cx| {
            let w = f32::from(bounds.size.width);
            if (width.get() - w).abs() > 0.5 {
                width.set(w);
                // Past the draw: a refresh asked for during prepaint is dropped.
                window.defer(cx, |window, _| window.refresh());
            }
        },
        move |_, _, window, _| {
            let moving = drag.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Capture {
                    for s in &moving {
                        if event.pressed_button == Some(gpui::MouseButton::Left) {
                            s.drag(event.position, cx);
                        } else {
                            s.release();
                        }
                    }
                }
            });
            let up = drag.clone();
            window.on_mouse_event(move |_: &gpui::MouseUpEvent, phase, _, _| {
                if phase == gpui::DispatchPhase::Capture {
                    for s in &up {
                        s.release();
                    }
                }
            });
        },
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// The Markdown view's zoom dialog on a section's block, when one is open.
pub fn zoom(
    key: &Key,
    metrics: &Metrics,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let open = page(cx, key).zoom.clone()?;
    let width = f32::from(window.viewport_size().width) * 0.94 - 40.0;
    let body = mdview::blocks::zoom_body(&open, metrics, width);
    let all = open.plain();
    let (entity, k) = (cx.entity(), key.clone());
    Some(mdview::zoom::overlay(
        &open,
        body,
        move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(all.clone())),
        move |_, cx| {
            let k = k.clone();
            entity.update(cx, |_this, cx| {
                page(cx, &k).zoom = None;
                cx.notify();
            });
        },
        window,
    ))
}

/// The gestures every cell document's root answers the same way: the minimap's drag, the prose's
/// text selections (a press drops them before the block under the pointer starts its own, ⌘C
/// copies one), ⌘F, and Escape on the zoom and on the find bar.
pub fn gestures(
    root: Stateful<gpui::Div>,
    key: &Key,
    cx: &mut Context<AppState>,
) -> Stateful<gpui::Div> {
    minimap::track(root, key, cx)
        .on_action({
            let k = key.clone();
            cx.listener(move |_this, _: &super::keys::FindInCells, window, cx| {
                find::open_find(&k, window, cx)
            })
        })
        .capture_any_mouse_down({
            let k = key.clone();
            cx.listener(move |_this, _, _w, cx| {
                // Every selection is cleared, so no short-circuit here.
                let mut cleared = false;
                for selection in page(cx, &k).selections.values() {
                    cleared |= selection.clear();
                }
                if cleared {
                    cx.notify();
                }
            })
        })
        .on_key_down({
            let k = key.clone();
            cx.listener(move |_this, event: &gpui::KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                let secondary = event.keystroke.modifiers.secondary(cx);
                let tab = page(cx, &k);
                if key == "escape" && tab.zoom.is_some() {
                    tab.zoom = None;
                    cx.stop_propagation();
                    cx.notify();
                } else if key == "escape" && tab.find.open {
                    find::close_find(&k, window, cx);
                    cx.stop_propagation();
                } else if key == "c" && secondary {
                    let selections: Vec<Selection> = tab.selections.values().cloned().collect();
                    if selections.iter().any(|s| s.copy(cx)) {
                        cx.stop_propagation();
                    }
                }
            })
        })
}
