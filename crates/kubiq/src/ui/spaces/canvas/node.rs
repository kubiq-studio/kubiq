//! One node of a canvas, in the look of a card on the Teams board.

use crate::theme::{self, Family, Role};
use crate::ui::kit::blocks::{self, Look};
use crate::ui::kit::mono;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Bounds, Div, IntoElement, ParentElement, PathBuilder, Pixels, Point, Rgba,
    SharedString, Styled, Window, canvas, div, fill, point, px, relative, size,
};
use gpui_component::Sizable as _;
use kubiq_spaces::canvas::{Badge, Node, Shape, Tone, View};
use kubiq_spaces::canvas_layout::{self as geo, Rect, SURFACE_FRAME, SURFACE_HEAD};

use crate::ui::spaces::tone;

/// How a node reads in this frame.
#[derive(Clone, Copy, Default)]
pub struct State {
    pub selected: bool,
    pub carried: bool,
    pub hovered: bool,
    /// `0..1` through the pulse of a busy dot.
    pub pulse: f32,
}

/// What a node costs to lay out, against a card with two short lines.
pub fn weight(n: &Node) -> usize {
    let words = n.title.len() + n.subtitle.len() + n.text.len();
    1 + words / 500 + n.badges.len() / 4
}

/// The start of a text that is sure to fill `lines` lines of `width` canvas units. What comes after
/// it is not seen, and the text system would still shape it.
fn start(text: &str, width: f32, lines: f32) -> SharedString {
    // The narrowest letter of the two fonts is wider than one unit.
    let most = (width.max(0.0) * lines) as usize + 16;
    if text.len() <= most {
        return text.to_string().into();
    }
    let end = text.char_indices().nth(most).map_or(text.len(), |c| c.0);
    text[..end].to_string().into()
}

fn type_size(role: Role, zoom: f32) -> Pixels {
    theme::font(Family::Chrome, role) * zoom
}

pub fn edge_colour(node: &Node) -> Rgba {
    tone::ink_or(node.tone, theme::text_faint())
}

/// A node placed in the frame. `surface` is what the node holds, drawn when the zoom allows it.
pub fn node(
    n: &Node,
    r: &Rect,
    view: &View,
    state: State,
    surface: Option<AnyElement>,
) -> AnyElement {
    let zoom = view.zoom;
    let (x, y) = geo::to_frame(view, (r.x, r.y));
    let place = div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(r.w * zoom))
        .h(px(r.h * zoom));
    if n.surface.is_some() {
        return holder(place, n, r, zoom, state, surface).into_any_element();
    }
    match n.shape {
        Shape::Card => place
            .when(state.carried, |this| this.shadow_lg())
            .child(card(n, r, zoom, state)),
        Shape::Text => place.child(plain(n, r, zoom, state)),
        _ => place
            .child(outline(n, zoom, state))
            .child(centred(n, r, zoom, state)),
    }
    .into_any_element()
}

fn look(n: &Node, state: State) -> Look {
    Look::new(edge_colour(n))
        .selected(state.selected)
        .carried(state.carried)
}

fn card(n: &Node, r: &Rect, zoom: f32, state: State) -> AnyElement {
    let id = SharedString::from(format!("node-{}", n.id));
    let mut body = blocks::block(id, (0.0, 0.0, r.w, r.h), look(n, state), zoom)
        .when(n.filled && !state.selected && !state.carried, |this| {
            this.bg(tone::soft(n.tone))
        })
        .child(heading(n, r, zoom, state));
    let mut left = r.h - 20.0 - line(Role::Body);
    if !n.subtitle.is_empty() {
        left -= line(Role::Micro) + 6.0;
        body = body.child(
            mono(start(&n.subtitle, r.w, 1.0), theme::text_muted())
                .text_size(type_size(Role::Micro, zoom))
                .line_height(relative(1.4))
                .flex_none()
                .truncate(),
        );
    }
    let foot = match n.badges.is_empty() {
        true => 0.0,
        false => 18.0 + 6.0,
    };
    body = body.children(paragraph(n, r.w, left - foot, zoom, false));
    if !n.badges.is_empty() {
        body = body
            .child(div().flex_1().min_h(px(0.)))
            .child(badges(&n.badges, zoom));
    }
    body.children(progress(n, zoom)).into_any_element()
}

/// The height of one line of a role, in canvas units.
fn line(role: Role) -> f32 {
    f32::from(theme::font(Family::Chrome, role)) * 1.4
}

/// The wrapped text of a node, cut to the lines that fit in `room` canvas units.
fn paragraph(n: &Node, width: f32, room: f32, zoom: f32, middle: bool) -> Option<Div> {
    let lines = ((room - 6.0) / line(Role::Label)).floor();
    (!n.text.is_empty() && lines >= 1.0).then(|| {
        div()
            .flex_none()
            .w_full()
            .text_size(type_size(Role::Label, zoom))
            .line_height(relative(1.4))
            .text_color(theme::text_muted())
            .when(middle, |this| this.text_center())
            .line_clamp(lines as usize)
            .text_ellipsis()
            .child(start(&n.text, width, lines))
    })
}

/// The dot, the icon and the title.
fn heading(n: &Node, r: &Rect, zoom: f32, state: State) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(7.0 * zoom))
        .children(dot(n, zoom, state.pulse))
        .children(glyph(n, zoom))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(type_size(Role::Body, zoom))
                .line_height(relative(1.4))
                .text_color(theme::text())
                .truncate()
                .child(start(&n.title, r.w, 1.0)),
        )
}

fn glyph(n: &Node, zoom: f32) -> Option<impl IntoElement> {
    let icon = tone::icon(n.icon.as_deref()?)?;
    Some(
        icon.with_size(theme::icon_md() * zoom)
            .flex_none()
            .text_color(tone::ink_or(n.tone, theme::text_muted())),
    )
}

/// The status dot of the kit at the zoom of the board. A busy one breathes.
pub fn dot(n: &Node, zoom: f32, pulse: f32) -> Option<Div> {
    let colour = tone::ink_or(n.status?, theme::text_muted());
    let swell = match n.busy {
        true => 0.5 + 0.5 * (pulse * std::f32::consts::TAU).cos(),
        false => 1.0,
    };
    let core = 7.0 * zoom;
    Some(
        div()
            .size(px(13.0 * zoom))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(theme::fade(colour, 0.10 + 0.22 * swell))
            .child(
                div()
                    .size(px(core))
                    .rounded_full()
                    .bg(theme::fade(colour, 0.45 + 0.55 * swell)),
            ),
    )
}

pub fn badges(list: &[Badge], zoom: f32) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0 * zoom))
        .h(px(18.0 * zoom))
        .overflow_hidden()
        .children(list.iter().map(|b| {
            mono(b.text.clone(), tone::ink_or(b.tone, theme::text_muted()))
                .flex_none()
                .whitespace_nowrap()
                .h(px(17.0 * zoom))
                .flex()
                .items_center()
                .px(px(5.0 * zoom))
                .bg(tone::soft(b.tone))
                .text_size(type_size(Role::Micro, zoom))
        }))
}

/// The bar on the bottom edge.
fn progress(n: &Node, zoom: f32) -> Option<Div> {
    let value = n.progress?.clamp(0.0, 1.0);
    let ink = tone::ink_or(n.tone, theme::accent());
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(px((3.0 * zoom).max(1.5)))
            .bg(theme::fade(theme::text_faint(), 0.25))
            .child(div().h_full().w(relative(value)).bg(ink)),
    )
}

/// The words of a shape, in its middle.
fn centred(n: &Node, r: &Rect, zoom: f32, state: State) -> AnyElement {
    // The part of the box that the outline leaves for text.
    let (side, top) = match n.shape {
        Shape::Diamond => (0.17, 0.2),
        Shape::Ellipse => (0.14, 0.12),
        Shape::Hexagon => (0.14, 0.05),
        Shape::Cylinder => (0.06, 0.2),
        _ => (0.0, 0.0),
    };
    let note = n.shape == Shape::Note;
    let room = r.h * (1.0 - top * if n.shape == Shape::Cylinder { 1.0 } else { 2.0 });
    let mut used = line(Role::Body) + 12.0;
    if !n.subtitle.is_empty() {
        used += line(Role::Micro);
    }
    if !n.badges.is_empty() {
        used += 22.0;
    }
    // The title takes a second line when nothing else needs the room.
    let two = !note && n.text.is_empty() && room - used >= line(Role::Body) * 0.8;
    div()
        .absolute()
        .inset_0()
        .px(px((r.w * side + 8.0) * zoom))
        .pt(px((r.h * top + 4.0) * zoom))
        .pb(px((if n.shape == Shape::Cylinder {
            4.0
        } else {
            r.h * top + 4.0
        }) * zoom))
        .flex()
        .flex_col()
        .gap(px(2.0 * zoom))
        .overflow_hidden()
        .map(|this| match note {
            true => this.pt(px(10.0 * zoom)).px(px(12.0 * zoom)),
            false => this.items_center().justify_center(),
        })
        .when(
            !n.title.is_empty() || n.icon.is_some() || n.status.is_some(),
            |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .max_w_full()
                        .items_center()
                        .gap(px(6.0 * zoom))
                        .children(dot(n, zoom, state.pulse))
                        .children(glyph(n, zoom))
                        .child(
                            div()
                                .min_w(px(0.))
                                .text_size(type_size(Role::Body, zoom))
                                .line_height(relative(1.4))
                                .text_color(theme::text())
                                .map(|this| match two {
                                    true => this.text_center().line_clamp(2).text_ellipsis(),
                                    false => this.truncate(),
                                })
                                .child(start(&n.title, r.w, 2.0)),
                        ),
                )
            },
        )
        .when(!n.subtitle.is_empty(), |this| {
            this.child(
                mono(start(&n.subtitle, r.w, 1.0), theme::text_muted())
                    .max_w_full()
                    .text_size(type_size(Role::Micro, zoom))
                    .line_height(relative(1.4))
                    .flex_none()
                    .truncate(),
            )
        })
        .children(paragraph(n, r.w, room - used, zoom, !note))
        .when(!n.badges.is_empty(), |this| {
            this.child(badges(&n.badges, zoom))
        })
        .children(
            (n.shape != Shape::Ellipse && n.shape != Shape::Diamond)
                .then(|| progress(n, zoom))
                .flatten(),
        )
        .into_any_element()
}

/// Text on the ground, with no box.
fn plain(n: &Node, r: &Rect, zoom: f32, state: State) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(2.0 * zoom))
        .overflow_hidden()
        .when(state.selected || state.hovered, |this| {
            this.border_1().border_color(match state.selected {
                true => theme::accent(),
                false => theme::border(),
            })
        })
        .when(!n.title.is_empty(), |this| {
            this.child(heading(n, r, zoom, state).text_color(tone::ink_or(n.tone, theme::text())))
        })
        .children(paragraph(
            n,
            r.w,
            r.h - if n.title.is_empty() {
                0.0
            } else {
                line(Role::Body)
            },
            zoom,
            false,
        ))
        .into_any_element()
}

/// The box that holds another surface: a title row that drags it, and the surface under it.
fn holder(
    place: Div,
    n: &Node,
    r: &Rect,
    zoom: f32,
    state: State,
    surface: Option<AnyElement>,
) -> Div {
    let line = match (state.selected || state.carried, state.hovered) {
        (true, _) => theme::accent(),
        (_, true) => theme::border_focus(),
        _ => theme::border(),
    };
    let head = div()
        .h(px(SURFACE_HEAD * zoom))
        .flex_none()
        .px(px(10.0 * zoom))
        .flex()
        .items_center()
        .gap(px(7.0 * zoom))
        .bg(match state.selected {
            true => theme::accent_soft(),
            false => theme::surface(),
        })
        .border_b_1()
        .border_color(theme::border())
        .cursor_grab()
        .children(dot(n, zoom, state.pulse))
        .children(glyph(n, zoom))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(type_size(Role::Body, zoom))
                .text_color(theme::text())
                .truncate()
                .child(start(&n.title, r.w, 1.0)),
        )
        .when(!n.subtitle.is_empty(), |this| {
            this.child(
                mono(start(&n.subtitle, r.w, 1.0), theme::text_faint())
                    .flex_none()
                    .text_size(type_size(Role::Micro, zoom)),
            )
        })
        .when(!n.badges.is_empty(), |this| {
            this.child(badges(&n.badges, zoom))
        });
    place
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme::pane_bg())
        .border_1()
        .border_color(line)
        .border_l(px(theme::accent_edge()))
        .when(state.carried, |this| this.shadow_lg())
        .child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .bottom_0()
                .w(px(theme::accent_edge()))
                .bg(edge_colour(n)),
        )
        .child(head)
        .child(match surface {
            Some(surface) => div()
                .flex_1()
                .min_h(px(0.))
                .mx(px(SURFACE_FRAME * zoom))
                .mb(px(SURFACE_FRAME * zoom))
                .overflow_hidden()
                .child(surface),
            // Too small to use: say what is here, at a size that can be read.
            None => div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .children((r.w * zoom > 60.0 && r.h * zoom > 44.0).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .max_w_full()
                        .px_2()
                        .children(n.icon.as_deref().and_then(tone::icon).map(|i| {
                            i.with_size(theme::icon_md())
                                .flex_none()
                                .text_color(theme::text_faint())
                        }))
                        .child(
                            div()
                                .min_w(px(0.))
                                .truncate()
                                .text_size(theme::font(Family::Chrome, Role::Meta))
                                .text_color(theme::text_muted())
                                .child(n.title.clone()),
                        )
                })),
        })
}

/// The outline of a shape, painted, because a box model has no diamonds.
fn outline(n: &Node, zoom: f32, state: State) -> AnyElement {
    let shape = n.shape;
    let filled = n.filled || shape == Shape::Note;
    let tone = match (shape, n.tone) {
        (Shape::Note, Tone::Default) => Tone::Warning,
        (_, tone) => tone,
    };
    let stroke = match (state.selected || state.carried, state.hovered) {
        (true, _) => theme::accent(),
        (_, true) if n.tone == Tone::Default => theme::text_faint(),
        _ if shape == Shape::Note => theme::fade(tone::ink(tone), 0.5),
        _ => tone::ink_or(n.tone, theme::text_faint()),
    };
    let soft = match (state.selected, filled) {
        (true, _) => Some(theme::accent_soft()),
        (_, true) => Some(tone::soft(tone)),
        _ => None,
    };
    let width = if state.selected || state.carried {
        2.0
    } else {
        1.25
    };
    let ground = theme::pane_bg();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for colour in [Some(ground), soft].into_iter().flatten() {
                trace(shape, bounds, zoom, PathBuilder::fill(), colour, window);
            }
            trace(
                shape,
                bounds,
                zoom,
                PathBuilder::stroke(px(width)),
                stroke,
                window,
            );
            details(shape, bounds, zoom, width, stroke, window);
        },
    )
    .absolute()
    .inset_0()
    .size_full()
    .into_any_element()
}

fn at(b: Bounds<Pixels>, x: f32, y: f32) -> Point<Pixels> {
    b.origin + point(b.size.width * x, b.size.height * y)
}

fn fold(b: Bounds<Pixels>, zoom: f32) -> Pixels {
    px(14.0 * zoom)
        .min(b.size.width * 0.3)
        .min(b.size.height * 0.4)
}

fn lid(b: Bounds<Pixels>) -> Pixels {
    (b.size.height * 0.1).min(b.size.width * 0.14)
}

fn trace(
    shape: Shape,
    b: Bounds<Pixels>,
    zoom: f32,
    mut path: PathBuilder,
    colour: Rgba,
    window: &mut Window,
) {
    let run = |path: &mut PathBuilder, points: &[Point<Pixels>]| {
        for (i, p) in points.iter().enumerate() {
            match i {
                0 => path.move_to(*p),
                _ => path.line_to(*p),
            }
        }
        path.close();
    };
    match shape {
        Shape::Diamond => run(
            &mut path,
            &[
                at(b, 0.5, 0.),
                at(b, 1., 0.5),
                at(b, 0.5, 1.),
                at(b, 0., 0.5),
            ],
        ),
        Shape::Hexagon => {
            let cut = f32::from(b.size.height * 0.5).min(f32::from(b.size.width) * 0.18)
                / f32::from(b.size.width).max(1.0);
            run(
                &mut path,
                &[
                    at(b, cut, 0.),
                    at(b, 1. - cut, 0.),
                    at(b, 1., 0.5),
                    at(b, 1. - cut, 1.),
                    at(b, cut, 1.),
                    at(b, 0., 0.5),
                ],
            );
        }
        Shape::Note => {
            let f = fold(b, zoom);
            run(
                &mut path,
                &[
                    at(b, 0., 0.),
                    at(b, 1., 0.) - point(f, px(0.)),
                    at(b, 1., 0.) + point(px(0.), f),
                    at(b, 1., 1.),
                    at(b, 0., 1.),
                ],
            );
        }
        Shape::Ellipse => {
            let radii = point(b.size.width / 2., b.size.height / 2.);
            path.move_to(at(b, 0., 0.5));
            path.arc_to(radii, px(0.), false, true, at(b, 1., 0.5));
            path.arc_to(radii, px(0.), false, true, at(b, 0., 0.5));
            path.close();
        }
        Shape::Cylinder => {
            let l = lid(b);
            let radii = point(b.size.width / 2., l);
            let down = point(px(0.), l);
            path.move_to(at(b, 0., 0.) + down);
            path.arc_to(radii, px(0.), false, true, at(b, 1., 0.) + down);
            path.line_to(at(b, 1., 1.) - down);
            path.arc_to(radii, px(0.), false, true, at(b, 0., 1.) - down);
            path.close();
        }
        Shape::Round => {
            let r = px(12.0 * zoom)
                .min(b.size.height / 2.)
                .min(b.size.width / 2.);
            let radii = point(r, r);
            let (x, y) = (point(r, px(0.)), point(px(0.), r));
            path.move_to(at(b, 0., 0.) + x);
            path.line_to(at(b, 1., 0.) - x);
            path.arc_to(radii, px(0.), false, true, at(b, 1., 0.) + y);
            path.line_to(at(b, 1., 1.) - y);
            path.arc_to(radii, px(0.), false, true, at(b, 1., 1.) - x);
            path.line_to(at(b, 0., 1.) + x);
            path.arc_to(radii, px(0.), false, true, at(b, 0., 1.) - y);
            path.line_to(at(b, 0., 0.) + y);
            path.arc_to(radii, px(0.), false, true, at(b, 0., 0.) + x);
            path.close();
        }
        _ => run(
            &mut path,
            &[at(b, 0., 0.), at(b, 1., 0.), at(b, 1., 1.), at(b, 0., 1.)],
        ),
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

/// The inner lines: the lid of a cylinder and the fold of a note.
fn details(
    shape: Shape,
    b: Bounds<Pixels>,
    zoom: f32,
    width: f32,
    colour: Rgba,
    window: &mut Window,
) {
    let mut path = PathBuilder::stroke(px(width));
    match shape {
        Shape::Cylinder => {
            let l = lid(b);
            path.move_to(at(b, 0., 0.) + point(px(0.), l));
            path.arc_to(
                point(b.size.width / 2., l),
                px(0.),
                false,
                false,
                at(b, 1., 0.) + point(px(0.), l),
            );
        }
        Shape::Note => {
            let f = fold(b, zoom);
            path.move_to(at(b, 1., 0.) - point(f, px(0.)));
            path.line_to(at(b, 1., 0.) + point(-f, f));
            path.line_to(at(b, 1., 0.) + point(px(0.), f));
        }
        _ => return,
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

/// Whether the mark of a node is quads alone.
pub fn square(n: &Node) -> bool {
    !matches!(
        n.shape,
        Shape::Ellipse | Shape::Diamond | Shape::Hexagon | Shape::Cylinder
    )
}

/// One node as a mark, for a board seen from far away: its shape, its colour and a bar for its
/// title. Painted straight, so a thousand of them cost a thousand quads and no layout.
pub fn mark(n: &Node, b: Bounds<Pixels>, selected: bool, zoom: f32, window: &mut Window) {
    let ink = match selected {
        true => theme::accent(),
        false => edge_colour(n),
    };
    let soft = match (selected, n.filled || n.shape == Shape::Note) {
        (true, _) => Some(theme::accent_soft()),
        (_, true) => Some(tone::soft(n.tone)),
        _ => None,
    };
    match n.shape {
        Shape::Text => {}
        Shape::Ellipse | Shape::Diamond | Shape::Hexagon | Shape::Cylinder => {
            for colour in [Some(theme::pane_bg()), soft].into_iter().flatten() {
                trace(n.shape, b, zoom, PathBuilder::fill(), colour, window);
            }
            trace(n.shape, b, zoom, PathBuilder::stroke(px(1.)), ink, window);
        }
        _ => {
            window.paint_quad(fill(b, theme::border()));
            let inner = Bounds::new(
                b.origin + point(px(0.5), px(0.5)),
                b.size - size(px(1.), px(1.)),
            );
            window.paint_quad(fill(inner, theme::pane_bg()));
            if let Some(soft) = soft {
                window.paint_quad(fill(inner, soft));
            }
            let edge = size(px(theme::accent_edge()), b.size.height);
            window.paint_quad(fill(Bounds::new(b.origin, edge), ink));
        }
    }
    let bar = |x: f32, y: f32, w: f32, h: f32, colour: Rgba, window: &mut Window| {
        window.paint_quad(fill(
            Bounds::new(at(b, x, y), size(b.size.width * w, px(h))),
            colour,
        ));
    };
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    if w < 16.0 || h < 7.0 || n.title.is_empty() {
        return;
    }
    let thick = (5.0 * zoom).clamp(1.0, 3.0);
    let long = (n.title.len() as f32 * 6.5 * zoom / w).clamp(0.12, 0.78);
    let left = match n.shape {
        Shape::Card | Shape::Note | Shape::Text => 0.09,
        _ => (1.0 - long) / 2.0,
    };
    match n.shape == Shape::Card && h > 14.0 {
        true => {
            bar(
                left,
                0.24,
                long,
                thick,
                theme::fade(theme::text_muted(), 0.75),
                window,
            );
            if !n.subtitle.is_empty() || !n.text.is_empty() {
                bar(
                    left,
                    0.52,
                    0.55,
                    thick,
                    theme::fade(theme::text_faint(), 0.4),
                    window,
                );
            }
        }
        false => bar(
            left,
            0.45,
            long,
            thick,
            theme::fade(theme::text_muted(), 0.75),
            window,
        ),
    }
}
