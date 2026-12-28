//! A canvas in its frame: ground, groups, edges, nodes, and what the pointer is doing on top.

use crate::theme::{self, Family, Role};
use crate::ui::kit::{canvas as kit, icon_button, mono};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Bounds, Entity, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Rgba,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill,
    point, px, size,
};
use gpui_component::{Icon, IconName, Sizable as _};
use kubiq_spaces::canvas::{Group, Side, Tone};
use kubiq_spaces::canvas_layout::{self as geo, Item, Rect};
use kubiq_spaces::limits::{NODES_IN_DETAIL, SURFACES_IN_DETAIL};

use super::node::{self, State};
use super::{MINIMAP, Picture, edges, map_view, minimap_world};
use crate::ui::spaces::element::{flat, framed};
use crate::ui::spaces::surface::{Chain, no_room, note, placed};
use crate::ui::spaces::tone;
use crate::ui::spaces::view::SpaceView;

/// The canvas `id`, filling its parent.
pub fn draw(space: &Entity<SpaceView>, id: &str, chain: Chain) -> AnyElement {
    let (space, id) = (space.clone(), SharedString::from(id.to_string()));
    framed(move |bounds, window, cx| {
        let frame = rect_of(bounds);
        let taken = space.update(cx, |s, cx| {
            let c = s.canvas_mut(&id)?;
            if let Some(over) = c.over() {
                return Some(Err(over));
            }
            let taken = (c.picture(frame), c.focus.clone(), c.minimap_rect());
            let report = c.report();
            if let Some(event) = report {
                s.tell_canvas(&id, event, cx);
            }
            Some(Ok(taken))
        });
        let (picture, focus, minimap) = match taken {
            Some(Ok(taken)) => taken,
            Some(Err(over)) => return note(&over.to_string(), IconName::TriangleAlert),
            None => return div().into_any_element(),
        };
        let seconds = space.read(cx).seconds(cx);
        let seen = seen(&picture, &frame);
        let nodes = picture.scene.nodes.iter();
        let count = nodes.filter(|r| r.intersects(&seen)).count();
        if !space.read(cx).fits(count.min(NODES_IN_DETAIL)) {
            return no_room(&space, &id, cx);
        }
        let content = content(&space, &picture, &frame, seconds, &chain, window, cx);
        let moving = content.1;
        if moving {
            space.update(cx, |s, cx| s.animate(cx));
        }
        let focused = focus.is_focused(window);
        div()
            .id(SharedString::from(format!("canvas-{id}-{}", chain.len())))
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(theme::app_bg())
            .track_focus(&focus)
            .key_context("SpaceCanvas")
            .when(picture.panning, |this| this.cursor_grabbing())
            .map(|this| pointer(this, &space, &id))
            .when(picture.doc.options.grid, |this| {
                let pan = geo::to_frame(&picture.view, (0.0, 0.0));
                this.child(flat(kit::pan_grid(
                    theme::graph_dot_pitch(),
                    picture.view.zoom,
                    pan,
                    Default::default(),
                )))
            })
            .children(content.0)
            .child(tracker(&space, &id))
            .children(minimap.map(|at| map(&picture, &frame, at)))
            .when(
                picture.doc.options.controls
                    && !picture.doc.options.locked
                    && frame.w > 260.0
                    && frame.h > 120.0,
                |this| this.child(controls(&space, &id, &picture)),
            )
            .when(
                picture.doc.nodes.is_empty() && picture.doc.groups.is_empty(),
                |this| {
                    this.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_size(theme::font(Family::Chrome, Role::Body))
                                    .text_color(theme::text_faint())
                                    .child("Nothing on the canvas."),
                            ),
                    )
                },
            )
            .when(focused, |this| {
                // The keyboard is here: a hairline, as on a pane.
                this.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(1.))
                        .bg(theme::border_focus()),
                )
            })
            .into_any_element()
    })
    .into_any_element()
}

pub fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect::new(
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

/// The press, the wheel and the keys. They start on the frame, so its bounds are what they test.
fn pointer(
    frame: gpui::Stateful<gpui::Div>,
    space: &Entity<SpaceView>,
    id: &SharedString,
) -> gpui::Stateful<gpui::Div> {
    let on = |f: fn(&mut SpaceView, &str, &MouseDownEvent, &mut gpui::Context<SpaceView>)| {
        let (space, id) = (space.clone(), id.clone());
        move |e: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            space.update(cx, |s, cx| f(s, &id, e, cx))
        }
    };
    let down =
        |s: &mut SpaceView, id: &str, e: &MouseDownEvent, cx: &mut gpui::Context<SpaceView>| {
            s.on_canvas(id, cx, |c| {
                let p = c.local(f32::from(e.position.x), f32::from(e.position.y));
                c.down(p, e.button, e.modifiers, e.click_count)
            });
        };
    let (wheel, pinch, key, key_up) = (
        (space.clone(), id.clone()),
        (space.clone(), id.clone()),
        (space.clone(), id.clone()),
        (space.clone(), id.clone()),
    );
    frame
        .on_mouse_down(MouseButton::Left, on(down))
        .on_mouse_down(MouseButton::Middle, on(down))
        .on_scroll(move |e: &ScrollEvent, window, cx| {
            let d = e.delta.pixel_delta(window.line_height());
            let (space, id) = &wheel;
            let zooms = e.modifiers.secondary(cx) || e.modifiers.control;
            let took = space.update(cx, |s, cx| {
                let mut took = false;
                s.on_canvas(id, cx, |c| {
                    let p = c.local(f32::from(e.position.x), f32::from(e.position.y));
                    if zooms || !c.over_surface(p) {
                        took = c.wheel(p, (f32::from(d.x), f32::from(d.y)), e.modifiers);
                    }
                    Vec::new()
                });
                took
            });
            if took {
                cx.stop_propagation();
            }
        })
        .on_pinch(move |e: &gpui::PinchEvent, _, cx| {
            let (space, id) = &pinch;
            space.update(cx, |s, cx| {
                s.on_canvas(id, cx, |c| {
                    let p = c.local(f32::from(e.position.x), f32::from(e.position.y));
                    c.zoom(e.delta.exp(), p);
                    Vec::new()
                })
            });
            cx.stop_propagation();
        })
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            let (space, id) = &key;
            let took = space.update(cx, |s, cx| {
                // A key typed into a field inside a node bubbles up to here. It is the field's.
                if !s.canvas_mut(id).is_some_and(|c| c.focus.is_focused(window)) {
                    return false;
                }
                // A command of the space comes first. Escape still lets go of what is in the air.
                let holds = s.canvas_mut(id).is_some_and(|c| c.gesturing());
                if !(holds && e.keystroke.key == "escape") && s.command_key(&e.keystroke, cx) {
                    return true;
                }
                let mut took = false;
                s.on_canvas(id, cx, |c| {
                    let out = c.key(&e.keystroke);
                    took = out.is_some();
                    out.unwrap_or_default()
                });
                took
            });
            if took {
                cx.stop_propagation();
            }
        })
        .on_key_up(move |e: &KeyUpEvent, _, cx| {
            let (space, id) = &key_up;
            space.update(cx, |s, cx| {
                s.on_canvas(id, cx, |c| {
                    c.key_up(&e.keystroke);
                    Vec::new()
                })
            });
        })
}

/// The moves and the release, listened to on the window: a drag that leaves the frame goes on.
fn tracker(space: &Entity<SpaceView>, id: &SharedString) -> AnyElement {
    let (space, id) = (space.clone(), id.clone());
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            let (s, i) = (space.clone(), id.clone());
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                let over = hitbox.is_hovered(window);
                s.update(cx, |s, cx| {
                    let Some(c) = s.canvas_mut(&i) else { return };
                    if !over && !c.gesturing() {
                        return;
                    }
                    let p = c.local(f32::from(e.position.x), f32::from(e.position.y));
                    if c.moved(p) {
                        cx.notify();
                    }
                });
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                space.update(cx, |s, cx| {
                    if !s.canvas_mut(&id).is_some_and(|c| c.gesturing()) {
                        return;
                    }
                    s.on_canvas(&id, cx, |c| {
                        let p = c.local(f32::from(e.position.x), f32::from(e.position.y));
                        c.up(p)
                    });
                });
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

/// The part of the board that is in view.
fn seen(p: &Picture, frame: &Rect) -> Rect {
    let zoom = p.view.zoom;
    Rect::new(p.view.x, p.view.y, frame.w / zoom, frame.h / zoom)
}

/// Everything on the board, back to front, and whether any of it moves by itself.
fn content(
    space: &Entity<SpaceView>,
    p: &Picture,
    frame: &Rect,
    seconds: f32,
    chain: &Chain,
    window: &mut Window,
    cx: &mut App,
) -> (Vec<AnyElement>, bool) {
    let zoom = p.view.zoom;
    let seen = seen(p, frame);
    let still = cx.reduce_motion();
    let mut out = Vec::new();

    let mut groups: Vec<usize> = (0..p.doc.groups.len())
        .filter(|i| p.scene.groups[*i].intersects(&seen))
        .collect();
    groups.sort_by_key(|i| p.scene.depth[*i]);
    for i in groups {
        let g = &p.doc.groups[i];
        out.push(group(
            g,
            &p.scene.groups[i],
            p,
            frame,
            p.drop_group == Some(i),
            p.selected.contains(&g.id),
        ));
    }

    let (lines, mut moving) = edges::lines(p, &seen, if still { 0.0 } else { seconds });
    out.push(lines);
    out.extend(edges::labels(p, &seen));

    let visible: Vec<usize> = (0..p.doc.nodes.len())
        .filter(|i| p.scene.nodes[*i].intersects(&seen))
        .collect();
    let holds = |i: &usize| p.doc.nodes[*i].surface.is_some();
    // With too many surfaces in view, a node that holds one is drawn as any other node.
    let surfaces = visible.iter().filter(|i| holds(i)).count() <= SURFACES_IN_DETAIL;
    let holds = |i: &usize| surfaces && holds(i);
    let plain = visible.iter().filter(|i| !holds(i));
    let detailed = zoom >= p.doc.options.detail_from
        && plain.map(|i| node::weight(&p.doc.nodes[*i])).sum::<usize>() <= NODES_IN_DETAIL;
    if !detailed {
        let marks: Vec<_> = visible
            .iter()
            .filter(|i| !holds(i))
            .map(|i| (*i, p.selected.contains(&p.doc.nodes[*i].id)))
            .collect();
        let (doc, scene, view) = (p.doc.clone(), p.scene.clone(), p.view);
        out.push(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let one = |i: usize, selected: bool, window: &mut Window| {
                        let r = &scene.nodes[i];
                        let (x, y) = geo::to_frame(&view, (r.x, r.y));
                        let at = Bounds::new(
                            bounds.origin + point(px(x), px(y)),
                            size(px(r.w * view.zoom), px(r.h * view.zoom)),
                        );
                        node::mark(&doc.nodes[i], at, selected, view.zoom, window);
                    };
                    // Marks of quads alone keep their order in one layer, and there each costs
                    // what a quad costs. A mark with a path needs an order of its own.
                    for run in marks.chunk_by(|a, b| {
                        node::square(&doc.nodes[a.0]) && node::square(&doc.nodes[b.0])
                    }) {
                        match run {
                            [(i, selected)] => one(*i, *selected, window),
                            _ => crate::ui::engine::paint_layer(window, bounds, |window| {
                                for (i, selected) in run {
                                    one(*i, *selected, window);
                                }
                            }),
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
        );
    }

    let meter = space.read(cx).meter.clone();
    let mut carried = Vec::new();
    for i in visible {
        let n = &p.doc.nodes[i];
        if !detailed && !holds(&i) {
            continue;
        }
        let state = State {
            selected: p.selected.contains(&n.id),
            carried: p.carried.contains(&i),
            hovered: p.hover == Some(Item::Node(i)) && !p.in_body,
            pulse: if still { 0.0 } else { (seconds / 1.6).fract() },
        };
        moving |= n.busy && n.status.is_some();
        let surface = n
            .surface
            .as_ref()
            .filter(|_| surfaces && zoom >= p.doc.options.surface_from)
            .map(|surface| {
                placed(space, &meter, surface, &chain.scaled(zoom), true)
                    .scale(zoom)
                    .into_any_element()
            });
        let element = node::node(n, &p.scene.nodes[i], &p.view, state, surface);
        match state.carried {
            true => carried.push(element),
            false => out.push(element),
        }
    }

    if let Some(mark) = &p.drop_mark {
        out.push(insertion(mark, p));
    }
    out.extend(carried);
    out.extend(overlay(p));
    let _ = window;
    (out, moving && !still)
}

/// A group: a dashed fence, or a solid lane with a title row.
fn group(g: &Group, r: &Rect, p: &Picture, frame: &Rect, lit: bool, selected: bool) -> AnyElement {
    let zoom = p.view.zoom;
    let detailed = zoom >= p.doc.options.detail_from;
    let (x, y) = geo::to_frame(&p.view, (r.x, r.y));
    let (w, h) = (r.w * zoom, r.h * zoom);
    let colour = match lit || selected {
        true => theme::accent(),
        false => tone::ink_or(g.tone, theme::text_faint()),
    };
    // A fence is read from far away before anything in it is, so its title stops shrinking.
    let title_size = (theme::font(Family::Chrome, Role::Meta) * zoom).max(px(9.0));
    let title = |ink: Rgba| {
        div()
            .flex()
            .min_w(px(0.))
            .items_center()
            .gap(px(6.0 * zoom.max(0.6)))
            .children(g.icon.as_deref().and_then(tone::icon).map(|i| {
                i.with_size(theme::icon_md() * zoom.max(0.7))
                    .flex_none()
                    .text_color(tone::ink_or(g.tone, theme::text_muted()))
            }))
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(title_size)
                    .text_color(ink)
                    .child(g.title.clone()),
            )
    };
    // From far away there is no room for a title in the box, so it stands on it.
    let above = (!detailed && !g.title.is_empty() && w > 30.0).then(|| {
        div()
            .absolute()
            .left_0()
            .top(px(-15.))
            .w(px(w))
            .child(title(match g.tone {
                Tone::Default | Tone::Muted => theme::text_muted(),
                tone => tone::ink(tone),
            }))
    });
    let inside = above.is_none() && !g.title.is_empty() && w > 24.0;
    if g.solid {
        let subtitle = !g.subtitle.is_empty() && detailed;
        return div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .flex()
            .flex_col()
            // One step under the ground of a card, so the cards stand out from their lane.
            .bg(theme::pane_bg())
            .border_t(px(theme::accent_edge()))
            .border_color(tone::ink_or(g.tone, theme::text_faint()))
            .when(lit || selected, |this| this.border_color(theme::accent()))
            // The ground of a lane is close to that of the board, so a hairline closes its shape.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .border_1()
                    .border_t_0()
                    .border_color(theme::border()),
            )
            .when(lit, |this| {
                this.child(div().absolute().inset_0().bg(theme::accent_soft()))
            })
            .children(selected.then(ring))
            .children(above)
            .when(inside, |this| {
                this.child(
                    div()
                        .h(px(geo::head(g) * zoom))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .px(px(g.pad * zoom))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0 * zoom))
                                .child(title(theme::text()))
                                .when(!g.badges.is_empty() && detailed, |this| {
                                    this.child(node::badges(&g.badges, zoom))
                                }),
                        )
                        .when(subtitle, |this| {
                            this.child(
                                mono(g.subtitle.clone(), theme::text_faint())
                                    .truncate()
                                    .text_size(theme::font(Family::Chrome, Role::Micro) * zoom),
                            )
                        }),
                )
            })
            .into_any_element();
    }
    let soft = match (lit, g.tone) {
        (true, _) => theme::accent_soft(),
        (_, Tone::Default) => theme::transparent(),
        (_, tone) => theme::fade(tone::ink(tone), 0.04),
    };
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w))
        .h(px(h))
        .bg(soft)
        .child(match selected {
            true => ring().into_any_element(),
            false => {
                let fence = fence_in(&Rect::new(x, y, w, h), frame);
                let fence = (fence.x - x, fence.y - y, fence.w, fence.h);
                kit::dashed_box(fence, theme::fade(colour, 0.9), lit).into_any_element()
            }
        })
        .children(above)
        .when(inside, |this| {
            this.child(
                div()
                    .absolute()
                    .left(px(8.0 * zoom))
                    .top(px(4.0 * zoom))
                    .max_w(px(w - 16.0 * zoom))
                    .flex()
                    .items_center()
                    .gap(px(8.0 * zoom))
                    .px(px(5.0 * zoom))
                    .h(px((18.0 * zoom).max(12.0)))
                    .child(title(match g.tone {
                        Tone::Default => theme::text_muted(),
                        tone => tone::ink(tone),
                    }))
                    .when(detailed, |this| {
                        this.when(!g.subtitle.is_empty(), |this| {
                            this.child(
                                gives_way(mono(g.subtitle.clone(), theme::text_faint()))
                                    .truncate()
                                    .text_size(theme::font(Family::Chrome, Role::Micro) * zoom),
                            )
                        })
                        .when(!g.badges.is_empty(), |this| {
                            this.child(node::badges(&g.badges, zoom))
                        })
                    }),
            )
        })
        .into_any_element()
}

/// The part of a very large fence that has to be drawn: its sides outside the frame come near, where
/// nobody sees them. A dash is a shape of its own, so a fence of a million pixels is too many.
fn fence_in(fence: &Rect, frame: &Rect) -> Rect {
    const LARGE: f32 = 8000.0;
    if fence.w + fence.h < LARGE {
        return *fence;
    }
    let near = Rect::new(0.0, 0.0, frame.w, frame.h).inflate(50.0);
    let (x, y) = (fence.x.max(near.x), fence.y.max(near.y));
    Rect::new(
        x,
        y,
        (fence.right().min(near.right()) - x).max(0.0),
        (fence.bottom().min(near.bottom()) - y).max(0.0),
    )
}

/// The mark of a selected group. A dashed line in another colour is easy to miss.
fn ring() -> gpui::Div {
    div()
        .absolute()
        .inset_0()
        .border_2()
        .border_color(theme::accent())
}

/// Text that loses its width before what stands beside it loses any.
fn gives_way(mut text: gpui::Div) -> gpui::Div {
    text.style().flex_shrink = Some(1000.0);
    text.min_w(px(0.))
}

/// The place where a carried card would go in: a line with a square at each end.
fn insertion(mark: &Rect, p: &Picture) -> AnyElement {
    let zoom = p.view.zoom;
    let (x, y) = geo::to_frame(&p.view, (mark.x, mark.y));
    let (w, h) = (mark.w * zoom, mark.h * zoom);
    let thick = 2.0;
    let cap = |x: f32, y: f32| {
        div()
            .absolute()
            .left(px(x - 3.0))
            .top(px(y - 3.0))
            .size(px(6.))
            .bg(theme::accent())
    };
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .child(
            div()
                .absolute()
                .left(px(if w > 0.0 { 0.0 } else { -thick / 2.0 }))
                .top(px(if w > 0.0 { -thick / 2.0 } else { 0.0 }))
                .w(px(w.max(thick)))
                .h(px(h.max(thick)))
                .bg(theme::accent()),
        )
        .child(cap(0.0, 0.0))
        .child(cap(w, h))
        .into_any_element()
}

/// Ports, handles, the live line and the marquee: always at one size on screen.
fn overlay(p: &Picture) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let editable = !p.doc.options.readonly;
    let spot = |at: geo::Pt, side: f32, fill: Rgba, line: Rgba| {
        let (x, y) = geo::to_frame(&p.view, at);
        div()
            .absolute()
            .left(px(x - side / 2.0))
            .top(px(y - side / 2.0))
            .size(px(side))
            .bg(fill)
            .border_1()
            .border_color(line)
    };
    if let Some((path, over)) = &p.live {
        if let Some(r) = over {
            let (x, y) = geo::to_frame(&p.view, (r.x, r.y));
            out.push(
                div()
                    .absolute()
                    .left(px(x - 3.0))
                    .top(px(y - 3.0))
                    .w(px(r.w * p.view.zoom + 6.0))
                    .h(px(r.h * p.view.zoom + 6.0))
                    .bg(theme::accent_soft())
                    .border_2()
                    .border_color(theme::accent())
                    .into_any_element(),
            );
        }
        out.push(edges::live(path, p.view));
        if let Some(start) = path.points.first() {
            out.push(spot(*start, 9.0, theme::accent(), theme::accent()).into_any_element());
        }
    } else if let Some(item) = p.hover
        && p.doc.options.connect
        && editable
        && !p.busy
    {
        let r = p.scene.rect(item);
        for side in [Side::Top, Side::Right, Side::Bottom, Side::Left] {
            out.push(
                spot(r.side(side), 10.0, theme::pane_bg(), theme::accent())
                    .cursor_crosshair()
                    .hover(|this| this.bg(theme::accent()))
                    .id(SharedString::from(format!("port-{side:?}")))
                    .into_any_element(),
            );
        }
    }
    if editable
        && let [id] = p.selection.as_slice()
        && let Some(Item::Node(i)) = p.scene.item(id)
        && p.doc.nodes[i].resizable
        && !p.doc.nodes[i].locked
        && p.carried.is_empty()
    {
        let r = p.scene.nodes[i];
        let handle = |at, id: &'static str| spot(at, 8.0, theme::accent(), theme::pane_bg()).id(id);
        if !p.doc.options.connect {
            out.push(
                handle((r.right(), r.centre().1), "size-x")
                    .cursor_ew_resize()
                    .into_any_element(),
            );
            out.push(
                handle((r.centre().0, r.bottom()), "size-y")
                    .cursor_ns_resize()
                    .into_any_element(),
            );
        }
        out.push(
            handle((r.right(), r.bottom()), "size-xy")
                .cursor_nwse_resize()
                .into_any_element(),
        );
    }
    if let Some(m) = &p.marquee {
        let (x, y) = geo::to_frame(&p.view, (m.x, m.y));
        out.push(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(m.w * p.view.zoom))
                .h(px(m.h * p.view.zoom))
                .bg(theme::accent_soft())
                .border_1()
                .border_color(theme::accent())
                .into_any_element(),
        );
    }
    out
}

/// The whole board in a corner, with the part in view.
fn map(p: &Picture, frame: &Rect, at: Rect) -> AnyElement {
    let (doc, scene, view, frame) = (p.doc.clone(), p.scene.clone(), p.view, *frame);
    let selected = p.selected.clone();
    div()
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(MINIMAP.0))
        .h(px(MINIMAP.1))
        .bg(theme::pane_bg())
        .border_1()
        .border_color(theme::border())
        .overflow_hidden()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let world = minimap_world(&scene, &view, &frame);
                    let to = map_view(&world);
                    let quad = |r: &Rect| {
                        let (x, y) = geo::to_frame(&to, (r.x, r.y));
                        Bounds::new(
                            bounds.origin + point(px(x), px(y)),
                            size(px((r.w * to.zoom).max(1.5)), px((r.h * to.zoom).max(1.5))),
                        )
                    };
                    // One layer: quads keep their order in it, and each costs only itself.
                    crate::ui::engine::paint_layer(window, bounds, |window| {
                        for (g, r) in doc.groups.iter().zip(&scene.groups) {
                            let ink = tone::ink_or(g.tone, theme::text_faint());
                            window.paint_quad(fill(quad(r), theme::fade(ink, 0.16)));
                        }
                        for (n, r) in doc.nodes.iter().zip(&scene.nodes) {
                            let ink = match selected.contains(&n.id) {
                                true => theme::accent(),
                                false => {
                                    theme::fade(tone::ink_or(n.tone, theme::text_muted()), 0.7)
                                }
                            };
                            window.paint_quad(fill(quad(r), ink));
                        }
                    });
                    let seen = Rect::new(view.x, view.y, frame.w / view.zoom, frame.h / view.zoom);
                    window.paint_quad(gpui::quad(
                        quad(&seen),
                        px(0.),
                        theme::accent_soft(),
                        px(1.),
                        theme::accent(),
                        gpui::BorderStyle::Solid,
                    ));
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Zoom out, the zoom as a number that goes back to 100%, zoom in, and fit.
fn controls(space: &Entity<SpaceView>, id: &SharedString, p: &Picture) -> AnyElement {
    let act = |f: fn(&mut super::CanvasState)| {
        let (space, id) = (space.clone(), id.clone());
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            space.update(cx, |s, cx| {
                s.on_canvas(&id, cx, |c| {
                    f(c);
                    Vec::new()
                })
            });
        }
    };
    let name = |part: &str| SharedString::from(format!("canvas-{id}-{part}"));
    div()
        .id(name("controls"))
        .absolute()
        .left(px(12.))
        .bottom(px(12.))
        .flex()
        .items_center()
        .bg(theme::surface_raised())
        .border_1()
        .border_color(theme::border())
        // The board under the bar must not hear the press.
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon_button(
            name("out"),
            IconName::Minus,
            "Zoom out",
            false,
            act(|c| c.step_zoom(false)),
        ))
        .child(
            div()
                .id(name("zoom"))
                .w(px(46.))
                .h(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|this| this.bg(theme::hover()))
                .child(
                    mono(
                        format!("{}%", (p.view.zoom * 100.0).round()),
                        theme::text_muted(),
                    )
                    .text_size(theme::font(Family::Chrome, Role::Meta)),
                )
                .tooltip(|window, cx| {
                    gpui_component::tooltip::Tooltip::new("Zoom to 100%").build(window, cx)
                })
                .on_click(act(super::CanvasState::reset_zoom)),
        )
        .child(icon_button(
            name("in"),
            IconName::Plus,
            "Zoom in",
            false,
            act(|c| c.step_zoom(true)),
        ))
        .child(div().w(px(1.)).h(px(18.)).bg(theme::border()))
        .child(icon_button(
            name("fit"),
            Icon::new(IconName::Maximize),
            "Fit the content",
            false,
            act(super::CanvasState::fit_all),
        ))
        .into_any_element()
}
