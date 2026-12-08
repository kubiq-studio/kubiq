//! Prose sections, drawn by the Markdown view's own renderer, and the per-tab Markdown view state.

use super::*;

/// The Markdown view's per-tab state the prose sections share: each section's text selection and
/// block toolbar settings, the zoom dialog, the body's width, its list and its rows, a link's
/// pending jump. View state of `ui::mdview` and `gpui` types, so it lives here rather than in
/// `state/runbook.rs`.
#[derive(Default)]
pub(super) struct MdTab {
    pub(super) selections: HashMap<usize, Selection>,
    pub(super) ui: HashMap<usize, HashMap<usize, BlockUi>>,
    pub(super) zoom: Option<Zoom>,
    pub(super) width: Rc<std::cell::Cell<f32>>,
    /// The body's virtualised list: its scroll and each row's measured height.
    pub(super) list: Option<gpui::ListState>,
    /// The body's rows, for the parse and the editor they were built for.
    pub(super) layout: Option<Rc<Layout>>,
    pub(super) jump: Option<String>,
    /// The find bar and its hits.
    pub(super) find: FindState,
    /// The navigator's host entity, and the window's watch on it.
    pub(super) nav: Option<(Entity<Nav>, gpui::Subscription)>,
    /// The running indicator: which running cell its next click goes to, and whether its
    /// one-second redraw is pending.
    pub(super) running_at: usize,
    pub(super) ticking: bool,
    /// The minimap's state.
    pub(super) mini: Rc<std::cell::RefCell<Mini>>,
}

#[derive(Default)]
/// Keyed by the runbook and the window (its `AppState` entity): each window keeps its own scroll,
/// row heights, find and navigator over the same runbook.
pub(super) struct MdTabs(pub(super) HashMap<(Key, gpui::EntityId), MdTab>);

impl gpui::Global for MdTabs {}

pub(super) fn md_tab<'a>(cx: &'a mut Context<AppState>, key: &Key) -> &'a mut MdTab {
    let window = cx.entity_id();
    cx.default_global::<MdTabs>()
        .0
        .entry((key.clone(), window))
        .or_default()
}

/// The page's metrics, as the Markdown view measures them, for a column as wide as the runbook's
/// body and with no page margins of its own: the body pads, a section only sets type.
pub(super) fn md_page(
    app: &AppState,
    key: &Key,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Metrics {
    let viewport = window.viewport_size();
    let width = match md_tab(cx, key).width.get() {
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
            // In this runbook: a cell id or a heading's slug.
            Some(target) => {
                md_tab(cx, &k).jump = Some(target.to_string());
                cx.notify();
            }
            None => this.follow_link(&k.1, &dest, cx),
        });
    }))
}

/// A prose section parsed by the Markdown engine, its heading slugs recorded as anchors at `row`.
/// Once per parse of the buffer: the body asks for its diagrams each frame.
pub(super) fn prose_doc(
    piece: &str,
    anchors: &mut HashMap<String, usize>,
    row: usize,
) -> Rc<Document> {
    let doc = kubiq_md::parse(piece);
    for block in &doc.blocks {
        if let kubiq_md::BlockKind::Heading { slug, .. } = &block.kind {
            anchors.entry(slug.clone()).or_insert(row);
        }
    }
    Rc::new(doc)
}

/// One prose section, drawn block by block by the Markdown view (`mdview::blocks::row`): tables,
/// code with its toolbar, mermaid, images, lists, links, the text selection and the zoom.
pub(super) fn md_section(
    key: &Key,
    i: usize,
    doc: Rc<Document>,
    page: &Metrics,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let (selection, ui) = {
        let tab = md_tab(cx, key);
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
                let tab = md_tab(cx, &k);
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
    let m = page
        .clone()
        .with_selection(selection)
        .with_tools(tools, Rc::new(ui));
    // The find's hits in this section, highlighted as the Markdown view does.
    let find = prose_find(key, i, cx);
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
pub(super) fn page_canvas(
    width: Rc<std::cell::Cell<f32>>,
    selections: Vec<Selection>,
) -> AnyElement {
    let drag = selections.clone();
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

/// The Markdown view's zoom dialog on a prose block, when one is open.
pub(super) fn md_zoom(
    key: &Key,
    page: &Metrics,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let open = md_tab(cx, key).zoom.clone()?;
    let width = f32::from(window.viewport_size().width) * 0.94 - 40.0;
    let body = mdview::blocks::zoom_body(&open, page, width);
    let all = open.plain();
    let (entity, k) = (cx.entity(), key.clone());
    Some(mdview::zoom::overlay(
        &open,
        body,
        move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(all.clone())),
        move |_, cx| {
            let k = k.clone();
            entity.update(cx, |_this, cx| {
                md_tab(cx, &k).zoom = None;
                cx.notify();
            });
        },
        window,
    ))
}

/// A `#id` that jumps to the cell it names.
pub(super) fn jump_label(
    key: &Key,
    id: gpui::ElementId,
    target: &str,
    text: String,
    colour: gpui::Rgba,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (entity, k, t) = (cx.entity(), key.clone(), target.to_string());
    div()
        .id(id)
        .flex_none()
        .text_color(colour)
        .cursor_pointer()
        .hover(|s| s.underline())
        .child(text)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let (k, t) = (k.clone(), t.clone());
            handler(&entity, move |_this, _w, cx| {
                md_tab(cx, &k).jump = Some(t.clone());
                cx.notify();
            })(window, cx)
        })
        .into_any_element()
}

/// The group every section's toolbar is shown by: hovering anywhere on the section shows it.
pub(super) const SECTION: &str = "rb-section";

/// A prose block (or an example fence) drawn as markdown, with the section toolbar at its right:
/// Edit and `⋯`, shown while the pointer is on the section or its menu is open. Edit swaps the
/// block for an editor of its text.
pub(super) fn prose_row(
    key: &Key,
    i: usize,
    doc: Rc<Document>,
    page: &Metrics,
    can_edit: bool,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rendered = md_section(key, i, doc, page, cx);
    if !can_edit {
        return rendered;
    }
    let section = Section::Prose(i);
    let menu_open = runbooks(cx)
        .tabs
        .get(key)
        .is_some_and(|t| t.menu.as_ref().is_some_and(|(s, _)| *s == section));
    let (k, b) = (key.clone(), buffer.clone());
    let edit = button(
        eid2("rb-prose-edit", &key.1, i),
        kit::KubiqIcon::ActionEdit,
        "Edit this section",
        true,
        cx,
        move |_this, window, cx| open_block_edit(&k, &b, i, window, cx),
    );
    let more = more_button(key, section, eid2("rb-prose-more", &key.1, i), cx);
    div()
        .id(eid2("rb-prose", &key.1, i))
        .group(SECTION)
        .w_full()
        .pl_2()
        .flex()
        .items_start()
        .gap_1()
        .border_l_2()
        .border_color(theme::pane_bg())
        .hover(|s| s.border_color(theme::border()))
        .child(div().flex_1().min_w(px(0.)).child(rendered))
        .child(
            div()
                .flex()
                .flex_none()
                .when(!menu_open, |d| {
                    d.opacity(0.).group_hover(SECTION, |s| s.opacity(1.))
                })
                .child(edit)
                .child(more),
        )
        .into_any_element()
}

/// `+ Markdown` and `+ Code` for a document with no section yet.
pub(super) fn first_section(
    key: &Key,
    buffer: &Entity<EditorState>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let add = |what: &'static str, code: bool, cx: &mut Context<AppState>| {
        let (entity, k, b) = (cx.entity(), key.clone(), buffer.clone());
        kit::ghost_button(
            eid2("rb-add", &key.1, what),
            Some(IconName::Plus),
            what,
            move |_, window, cx| {
                let (k, b) = (k.clone(), b.clone());
                handler(&entity, move |_this, window, cx| {
                    open_new(&k, &b, None, code, window, cx)
                })(window, cx)
            },
        )
        .into_any_element()
    };
    let md = add("Markdown", false, cx);
    let code = add("Code", true, cx);
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(md)
        .child(code)
        .into_any_element()
}
