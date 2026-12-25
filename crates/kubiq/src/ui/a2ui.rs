//! Drawing an A2UI surface with Kubiq's own kit.
//!
//! **This renders a protocol Kubiq does not own.** The component set comes from
//! `_docs/references/a2ui-catalog.md` and the parse from [`crate::state::a2ui`]; what happens here
//! is one translation, component by component, into the primitives every other screen is built out
//! of. Nothing is invented for it — a card is `kit::card`, a tick is `kit::check_box`, a colour is
//! a token — so an A2UI surface looks like the rest of the window rather than like a second
//! interface smuggled inside it.
//!
//! **The catalog carries no colour, no padding and no position**, only `justify`, `align`, a
//! per-child `weight` and a discrete `variant` per component. That is not a gap: it is what makes
//! a payload from an untrusted producer safe to draw at all, because there is nothing in one that
//! could put a literal colour on screen. Every visual decision below is Kubiq's, made once.
//!
//! **The inputs are live.** A bound property is resolved against the data model the surface
//! carries, a keystroke writes back at the pointer it named, and a button resolves its action's
//! context and hands it up. None of that reaches an agent from here — the callbacks in [`Ctx`] are
//! plain closures, so this module never learns which view is drawing or what becomes of what it
//! produces.
//!
//! **Three platform limits.** GPUI has no video and no audio element, so `Video` and `AudioPlayer`
//! are framed placeholders naming their URL. `Image` is framed too, and that one is a rule rather
//! than a limit: nothing drawn from an agent's payload may fetch (`D115`). And an icon name that no
//! set here knows is drawn as the name ([`icons`]).
//!
//! **What fills passes its height down.** A list, a tree or a table with `fill` takes the height its
//! place has, and that works only when every container above it does too. `Ctx` holds which do
//! ([`crate::state::a2ui::live::filling`]), and a host asks [`Ctx::fills`] whether to give the
//! surface a definite height or a scroller.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, EntityId, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, rems,
};
use gpui_component::input::{Input, Textarea};
use gpui_component::{Icon, IconName, Sizable as _, Size};
use serde_json::{Map, Value};

use crate::state::a2ui::live::{Area, Drag, Field, Host, Live, Range, area_rows, filling};
use crate::state::a2ui::transient::{Memo, Transient};
use crate::state::a2ui::{
    Children, Component, Dynamic, Kind, MAX_DEPTH, MAX_NODES, Parsed, Scope, Surface, TabEntry,
    scoped,
};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::eid2;
use crate::ui::kit::{
    ButtonStyle, check_box, choice_pill, field, icon_button_if, meter, mono, slab, text_button_if,
    toggle_pill,
};

pub mod chart;
pub mod controls;
pub mod display;
pub mod icons;
pub mod layout;
pub mod path;
pub mod registry;
pub mod svg;
pub mod table;
pub mod text;
pub mod tone;
pub mod tree;

pub use icons::{icon, icon_for};

/// A tab title was clicked: which `Tabs` component, and which of its entries.
///
/// `kit::IndexedAction`'s shape, plus the component id — a surface may hold several tab strips, and
/// an index alone would not say which one moved.
pub type TabAction = Rc<dyn Fn(SharedString, usize, &mut Window, &mut App)>;

/// A link in a `Text` component's Markdown was clicked. `Arc` and `Send` because that is what the
/// markdown view's own handler is.
pub type LinkAction =
    std::sync::Arc<dyn Fn(&SharedString, &gpui::ClickEvent, &mut Window, &mut App) + Send + Sync>;

/// A modal's trigger was clicked, naming the `Modal` to open or shut.
pub type ModalAction = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// A button was clicked, named by its scoped key — the id, and the template row it was drawn for.
pub type FireAction = Rc<dyn Fn(SharedString, &mut Window, &mut App)>;

/// An input changed: the **already resolved** absolute pointer, and what is now at it.
///
/// The pointer is resolved here rather than at the other end because only the renderer knows which
/// template row a control belongs to, and a scope cannot survive into a closure.
pub type WriteAction = Rc<dyn Fn(SharedString, Value, &mut Window, &mut App)>;

/// A gesture on an extension component: its scoped key, the property that holds the action, and
/// what the component adds to the action's context, such as the row that was clicked.
///
/// The view resolves it with [`Live::fire`], so an `onRow` becomes the same envelope a button's
/// `action` does.
pub type EventAction =
    Rc<dyn Fn(SharedString, SharedString, Map<String, Value>, &mut Window, &mut App)>;

/// How the host view draws a foreign surface for the `SurfaceView` component: the id of the surface,
/// and the scoped key of the component that asks, for an element id.
///
/// The host keeps the chain of what it is drawing. This module does not know what a foreign surface
/// holds, so it cannot see that one contains itself.
pub type Embed<'a> = &'a dyn Fn(&str, &str) -> AnyElement;

/// Ask the view that hosts the surface to draw again. For a change of interface state that no
/// message carries: a menu that opened, a row under the pointer.
pub type Redraw = Rc<dyn Fn(&mut Window, &mut App)>;

/// How anything that happened on a surface leaves it.
#[derive(Clone)]
pub struct Hooks {
    pub on_tab: TabAction,
    pub on_modal: ModalAction,
    pub on_action: FireAction,
    pub on_value: WriteAction,
    pub on_event: EventAction,
    pub on_link: LinkAction,
    pub redraw: Redraw,
}

impl Hooks {
    /// Callbacks that do nothing, for a picture of a surface.
    pub fn none() -> Self {
        Self {
            on_tab: Rc::new(|_, _, _, _| {}),
            on_modal: Rc::new(|_, _, _| {}),
            on_action: Rc::new(|_, _, _| {}),
            on_value: Rc::new(|_, _, _, _| {}),
            on_event: Rc::new(|_, _, _, _, _| {}),
            on_link: std::sync::Arc::new(|_, _, _, _| {}),
            redraw: Rc::new(|_, _| {}),
        }
    }
}

/// The callbacks of a surface that `view` owns through `host`. A link does nothing until the view
/// sets `on_link`: what a link may open is the policy of the window, not of a surface.
pub fn hooks<V: 'static>(host: &Host<V>, view: &Entity<V>) -> Hooks {
    let on_tab = {
        let (host, view) = (host.clone(), view.clone());
        Rc::new(
            move |id: SharedString, index: usize, _: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    if let Some(live) = host.live(this) {
                        live.tabs.insert(id.to_string(), index);
                    }
                    cx.notify();
                });
            },
        )
    };
    let on_modal = {
        let (host, view) = (host.clone(), view.clone());
        Rc::new(move |id: SharedString, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                if let Some(live) = host.live(this) {
                    live.toggle_modal(id.to_string());
                }
                cx.notify();
            });
        })
    };
    let on_value = {
        let (host, view) = (host.clone(), view.clone());
        Rc::new(
            move |path: SharedString, value: Value, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| host.write(this, &path, value, window, cx));
            },
        )
    };
    let on_event: EventAction = {
        let (host, view) = (host.clone(), view.clone());
        Rc::new(move |key, prop, extra, window, cx| {
            view.update(cx, |this, cx| {
                host.fire(this, &key, &prop, extra, window, cx)
            });
        })
    };
    let on_action = {
        let on_event = on_event.clone();
        Rc::new(
            move |key: SharedString, window: &mut Window, cx: &mut App| {
                on_event(key, "action".into(), Map::new(), window, cx)
            },
        )
    };
    let id: EntityId = view.entity_id();
    Hooks {
        on_tab,
        on_modal,
        on_action,
        on_value,
        on_event,
        redraw: Rc::new(move |_, cx| cx.notify(id)),
        ..Hooks::none()
    }
}

/// Everything drawing a surface needs that is not in the surface.
///
/// The data model and the buffers are read, and [`Hooks`] is how anything that happened leaves.
/// They are plain closures, in the kit's own shape, so nothing under `ui/a2ui` names `AppState`.
pub struct Ctx<'a> {
    pub surface: &'a Surface,
    pub model: &'a Value,
    /// One buffer per text input, by [`crate::state::a2ui::scoped`] key.
    pub fields: &'a HashMap<String, Field>,
    /// One buffer per bound `longText` field, by the same key.
    pub areas: &'a HashMap<String, Area>,
    /// One state per bound slider, by the same key.
    pub sliders: &'a HashMap<String, Drag>,
    /// What blocked the last action, by the scoped key of the input that refused it. Empty until
    /// something has actually been submitted — a form does not accuse a reader of a mistake they
    /// have not had a chance to make.
    pub invalid: &'a HashMap<String, String>,
    /// Whether any check in the surface fails right now. Computed every frame, so a button that
    /// cannot fire says so before it is pressed.
    pub blocked: bool,
    pub tabs: &'a HashMap<String, usize>,
    pub open_modal: Option<&'a str>,
    /// What the components remember between frames.
    pub transient: Transient,
    /// Moves with every change to the components or the model ([`Live::revision`]).
    pub revision: u64,
    pub hooks: Hooks,
    /// Draws the `SurfaceView` component. With none, that component is a placeholder.
    pub embed: Option<Embed<'a>>,
    /// Write the pointer of every bound input under it. For a page about bindings, not for a tool.
    pub show_bindings: bool,
    /// A picture of a surface and not a surface that a reader uses, such as a figure of an agent.
    /// A card does not answer the pointer, and no text of it loads a picture.
    pub still: bool,
    filling: Rc<HashSet<String>>,
    /// How many more components this render draws ([`MAX_NODES`]).
    left: Cell<u32>,
}

impl<'a> Ctx<'a> {
    /// The context of a live surface, or `None` while there is no surface to draw.
    pub fn new(live: &'a Live, hooks: Hooks) -> Option<Self> {
        let surface = live.surface.as_ref()?;
        let filled = live.transient.of::<Memo<HashSet<String>>>("");
        Some(Self {
            surface,
            model: &live.model,
            fields: &live.fields,
            areas: &live.areas,
            sliders: &live.sliders,
            invalid: &live.invalid,
            blocked: live.blocked(),
            tabs: &live.tabs,
            open_modal: live.modal.as_deref(),
            transient: live.transient.clone(),
            revision: live.revision(),
            hooks,
            embed: None,
            show_bindings: false,
            still: false,
            filling: filled.get(live.revision(), || filling(surface)),
            left: Cell::new(MAX_NODES),
        })
    }

    /// Let the `SurfaceView` component draw what the host view knows by id.
    pub fn embed(mut self, embed: Embed<'a>) -> Self {
        self.embed = Some(embed);
        self
    }

    /// Whether the surface wants all the height it is given. The host then draws it in a box with a
    /// definite height and no scroller, because a list in it scrolls by itself.
    pub fn fills(&self) -> bool {
        self.fills_at(&self.surface.root)
    }

    pub(crate) fn fills_at(&self, id: &str) -> bool {
        self.filling.contains(id)
    }
}

/// Draw a surface that has display components only, as a picture: nothing in it acts.
pub fn still(parsed: &Parsed) -> AnyElement {
    let (fields, invalid, tabs) = (HashMap::new(), HashMap::new(), HashMap::new());
    render(&Ctx {
        surface: &parsed.surface,
        model: &parsed.model,
        fields: &fields,
        areas: &HashMap::new(),
        sliders: &HashMap::new(),
        invalid: &invalid,
        blocked: false,
        tabs: &tabs,
        open_modal: None,
        transient: Transient::default(),
        revision: 0,
        hooks: Hooks::none(),
        embed: None,
        show_bindings: false,
        still: true,
        filling: Rc::new(filling(&parsed.surface)),
        left: Cell::new(MAX_NODES),
    })
}

/// Draw a surface, from its root down. One that [`Ctx::fills`] takes the whole of its box.
pub fn render(ctx: &Ctx) -> AnyElement {
    let root = node(ctx, &ctx.surface.root, 0, Scope::default(), ctx.fills());
    match ctx.fills() {
        true => div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .child(root)
            .into_any_element(),
        false => root,
    }
}

/// One component and everything under it.
///
/// The depth counter is the cycle guard: the adjacency list may point two components at each other,
/// and a renderer that followed that would never return.
///
/// `across` says that the place is a column that stretches its children. A container there says its
/// width, all of the place, and does not leave it to the stretch. The picture is the same. But the
/// layout measures a child with no width of its own once more, and a column inside a column doubled
/// the time at each level. It is wrong in a row, and in a column with another `align`: there a
/// child is as wide as its content.
///
/// **Each level of a surface is a level of this recursion**, and a debug build gives each builder
/// call its own room on the stack. So a function that calls back here holds no builder: it collects
/// the children, and another function builds the box around them.
pub(crate) fn node(ctx: &Ctx, id: &str, depth: u32, scope: Scope<'_>, across: bool) -> AnyElement {
    let left = ctx.left.get();
    if depth > MAX_DEPTH || left == 0 {
        return note(format!("‹too deep: {id}›"));
    }
    ctx.left.set(left - 1);
    let Some(component) = ctx.surface.get(id) else {
        return missing(id);
    };
    // Hidden means hidden. A placeholder saying something is hidden here would defeat the one
    // thing the property is for.
    if component
        .accessibility
        .as_ref()
        .is_some_and(|access| access.hidden)
    {
        return div().into_any_element();
    }

    let fills = ctx.fills_at(id);
    let label = component
        .accessibility
        .as_ref()
        .and_then(|access| access.label.as_ref())
        .filter(|label| !label.is_empty());
    if !fills && label.is_none() {
        return draw(ctx, component, depth, scope, across);
    }
    // The wrapper is a column that stretches.
    let inner = draw(ctx, component, depth, scope, true);
    chrome(inner, component, label, fills, scope, across)
}

/// What every component gets whatever its type: the height its place has, when it fills, and what it
/// says to something that is not looking at it.
///
/// A wrapper rather than a builder call, because [`AnyElement`] cannot be restyled once it is
/// erased — and only a wrapper when there is something to say, so an ordinary component pays
/// nothing.
fn chrome(
    inner: AnyElement,
    component: &Component,
    label: Option<&String>,
    fills: bool,
    scope: Scope<'_>,
    across: bool,
) -> AnyElement {
    let wrapper = div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .min_h(px(0.))
        .when(fills, |this| this.flex_1())
        .when(across, |this| this.w_full())
        .child(inner);
    match label.cloned() {
        Some(label) => wrapper
            .id(eid2("a2ui-a11y", &component.id, scope.key()))
            .tooltip(move |window, cx| {
                gpui_component::tooltip::Tooltip::new(label.clone()).build(window, cx)
            })
            .into_any_element(),
        None => wrapper.into_any_element(),
    }
}

/// The least width of a child with a `weight` in a row that wraps. Under it the child goes to the
/// next line.
const WRAP_LEAST: f32 = 180.0;

/// The `gap` of a payload, in the steps of four pixels that `container` counts in.
fn gap_units(gap: Option<f32>) -> Option<f32> {
    gap.map(|pixels| pixels.clamp(0.0, 64.0) / 4.0)
}

/// Which way a container lays its children, and whether its height is a definite one.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Flow {
    Row,
    /// A row whose children go to another line when they do not fit.
    Wrap,
    Column {
        definite: bool,
    },
}

/// A child of a flex container, with the share its `weight` asks for.
///
/// The weights of a row share its whole width, as `flex: <weight>` does. A share of the rest only
/// would give the same column of a table another width in each row. In a column with no definite
/// height there is nothing to share, so the weight says nothing there.
pub(crate) fn placed(
    ctx: &Ctx,
    id: &str,
    depth: u32,
    scope: Scope<'_>,
    flow: Flow,
    across: bool,
) -> AnyElement {
    let weight = ctx.surface.get(id).and_then(|child| child.weight);
    match weight.filter(|weight| *weight > 0.0) {
        // The share is a column that stretches.
        Some(weight) => share(node(ctx, id, depth, scope, true), weight, flow, across),
        None => node(ctx, id, depth, scope, across),
    }
}

fn share(child: AnyElement, weight: f32, flow: Flow, across: bool) -> AnyElement {
    let share = div()
        .flex()
        .flex_col()
        .when(across, |this| this.w_full())
        .min_w(px(0.))
        .flex_grow(weight)
        .flex_shrink(1.);
    match flow {
        Flow::Row => share.flex_basis(px(0.)),
        // A share of nothing fits on every line, so a child that shares a line has a least width.
        Flow::Wrap => share
            .flex_basis(px(0.))
            .min_w(px(theme::scaled(WRAP_LEAST))),
        Flow::Column { definite: true } => share.flex_basis(px(0.)).min_h(px(0.)),
        Flow::Column { definite: false } => share,
    }
    .child(child)
    .into_any_element()
}

/// One component, as itself. What holds others is here, and [`leaf`] has the rest.
fn draw(
    ctx: &Ctx,
    component: &Component,
    depth: u32,
    scope: Scope<'_>,
    across: bool,
) -> AnyElement {
    let id = component.id.as_str();
    match &component.kind {
        Kind::Row {
            children,
            justify,
            align,
            wrap,
            gap,
        } => container(
            ctx,
            depth,
            scope,
            children,
            Shape {
                flow: match wrap {
                    true => Flow::Wrap,
                    false => Flow::Row,
                },
                fills: ctx.fills_at(id),
                across,
                justify: justify.as_deref(),
                align: align.as_deref(),
                gap: gap_units(*gap).unwrap_or(2.0),
            },
        ),
        Kind::Column {
            children,
            justify,
            align,
            gap,
        } => container(
            ctx,
            depth,
            scope,
            children,
            Shape {
                flow: Flow::Column {
                    definite: ctx.fills_at(id),
                },
                fills: ctx.fills_at(id),
                across,
                justify: justify.as_deref(),
                align: align.as_deref(),
                // The parts of a tool that fills its place touch, and their own rules part them.
                gap: gap_units(*gap).unwrap_or(
                    match ctx.fills_at(id) && has_toolbar(ctx, children) {
                        true => 0.0,
                        false => 3.0,
                    },
                ),
            },
        ),
        Kind::List {
            children,
            direction,
            align,
        } => container(
            ctx,
            depth,
            scope,
            children,
            Shape {
                flow: match direction.as_deref() == Some("horizontal") {
                    true => Flow::Row,
                    false => Flow::Column { definite: false },
                },
                fills: false,
                across,
                justify: None,
                align: align.as_deref(),
                gap: 1.5,
            },
        ),
        Kind::Card { child } => {
            let child = match child {
                Some(child) => node(ctx, child, depth + 1, scope, true),
                None => note("empty card"),
            };
            card(child, ctx.still, ctx.fills_at(id), across)
        }
        Kind::Tabs { tabs } => {
            if tabs.is_empty() {
                return note("tabs with no entries");
            }
            let selected = ctx.tabs.get(id).copied().unwrap_or(0).min(tabs.len() - 1);
            let page = node(ctx, &tabs[selected].child, depth + 1, scope, true);
            tabbed(ctx, id, tabs, selected, page, scope, across)
        }
        Kind::Modal { trigger, content } => {
            let trigger = match trigger {
                Some(trigger) => node(ctx, trigger, depth + 1, scope, false),
                None => note("modal with no trigger"),
            };
            let content = (ctx.open_modal == Some(id)).then(|| match content {
                Some(content) => node(ctx, content, depth + 1, scope, true),
                None => note("modal with no content"),
            });
            disclosure(ctx, id, trigger, content, scope, across)
        }
        // A component from a catalog other than the basic one. Kubiq's own is what the registry
        // answers for; anything else draws the placeholder the protocol asks for.
        Kind::Extension { component, props } => match registry::lookup(component) {
            Some(draw) => draw(&registry::ExtCtx {
                id,
                key: &scoped(id, scope),
                props,
                ctx,
                depth,
                scope,
                across,
            }),
            None => note(format!("unsupported component: {component}")),
        },
        _ => leaf(ctx, component, scope),
    }
}

/// A component that draws no other one.
fn leaf(ctx: &Ctx, component: &Component, scope: Scope<'_>) -> AnyElement {
    let id = component.id.as_str();
    let key = scoped(id, scope);

    match &component.kind {
        Kind::Text {
            text,
            variant,
            tone,
        } => text::draw(
            ctx,
            id,
            text.as_ref(),
            variant.as_deref(),
            tone.as_ref(),
            scope,
        ),

        // Framed, and not because a decoder is missing: a surface drawn from an agent's payload
        // makes no outbound request, so there is nothing to draw but where the picture would have
        // come from. `D115`.
        Kind::Image {
            url,
            description,
            variant,
            ..
        } => {
            // `variant` still decides the box, because where a picture would have sat is layout
            // and the surface around it has to hold its shape. `fit` is read and not used: it says
            // how a picture fills its box, and there is no picture.
            let (width, height) = image_box(variant.as_deref());
            let title = description
                .as_ref()
                .map(|d| d.as_display_string(ctx.model, scope))
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "Image".to_string());
            framed(IconName::Frame, &title, &display(ctx, url.as_ref(), scope))
                .pipe_size(width, height)
        }

        Kind::Icon { name, tone, size } => {
            let ink = match display(ctx, tone.as_ref(), scope) {
                tone if tone.is_empty() => theme::text_muted(),
                tone => tone::tone(&tone).ink,
            };
            let value = name
                .as_ref()
                .map(|name| name.eval(ctx.model, scope))
                .unwrap_or(Value::Null);
            // A name, or an object carrying `svgPath`, or a binding that resolved to either.
            if let Some(d) = value.get("svgPath").and_then(Value::as_str) {
                return path::draw(eid2("a2ui-path", id, scope.key()), d, ink);
            }
            let name = value.as_str().unwrap_or_default();
            match icon(name) {
                Some(icon) => icon
                    .with_size(match size {
                        Some(size) => Size::Size(px(theme::scaled(size.clamp(8.0, 128.0)))),
                        None => Size::Small,
                    })
                    .text_color(ink)
                    .into_any_element(),
                // An unknown name is shown as the name, rather than as a glyph that means something
                // else.
                None => mono(format!("⬚ {name}"), theme::text_faint()).into_any_element(),
            }
        }

        // GPUI draws no video and plays no audio: there is no element to reach for, so both say
        // what they would have played.
        Kind::Video { url, .. } => {
            framed(IconName::Play, "Video", &display(ctx, url.as_ref(), scope)).pipe_none()
        }
        Kind::AudioPlayer { url, .. } => framed(
            IconName::Play,
            "AudioPlayer",
            &display(ctx, url.as_ref(), scope),
        )
        .pipe_none(),

        Kind::Divider { axis } => match axis.as_deref() == Some("vertical") {
            // `self_stretch` rather than a full height: a divider has to draw whatever its row's
            // `align` says, and with no height of its own it drew nothing at all.
            true => div()
                .w(px(1.))
                .flex_none()
                .self_stretch()
                .min_h(px(8.))
                .bg(theme::border()),
            false => div().h(px(1.)).w_full().flex_none().bg(theme::border()),
        }
        .into_any_element(),

        Kind::Button {
            child,
            variant,
            label,
            icon,
            action,
            disabled,
            disabled_reason,
            ..
        } => {
            let disabled = disabled
                .as_ref()
                .is_some_and(|disabled| disabled.as_bool(ctx.model, scope));
            let label = match label {
                Some(label) => Some(display(ctx, Some(label), scope)),
                None => child
                    .as_deref()
                    .map(|child| button_label(ctx, child, scope)),
            };
            let icon = match icon {
                Some(icon) => icons::icon(&display(ctx, Some(icon), scope)),
                None => child
                    .as_deref()
                    .and_then(|child| button_icon(ctx, child, scope)),
            };
            button(
                ctx,
                id,
                &key,
                label,
                icon,
                variant.as_deref(),
                action.is_some(),
                disabled.then(|| display(ctx, disabled_reason.as_deref(), scope)),
                scope,
            )
        }

        Kind::TextField {
            label,
            value,
            placeholder,
            variant,
            rows,
            ..
        } => {
            let long = variant.as_deref() == Some("longText");
            let control = match ctx.fields.get(&key) {
                // Several lines, and as many more as its text needs.
                _ if let Some(area) = ctx.areas.get(&key) => field(theme::border(), false)
                    .min_w(px(140.))
                    .bg(theme::surface_raised())
                    .child(
                        Textarea::new(&area.input)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .text_size(theme::font(Family::Chrome, Role::Body)),
                    )
                    .into_any_element(),
                // A bound field: the buffer *is* the value at the pointer, so there is one copy
                // and a keystroke is already a write.
                Some(field_state) => field(theme::border(), false)
                    .h(px(28.))
                    .min_w(px(140.))
                    // A field sits on a panel as often as on the page, and the panel has the kit's
                    // own field colour.
                    .bg(theme::surface_raised())
                    .child(
                        Input::new(&field_state.input)
                            .appearance(false)
                            .text_size(theme::font(Family::Chrome, Role::Body)),
                    )
                    .into_any_element(),
                // A literal value has nowhere to write, and is drawn as the unwritable thing it is
                // rather than as a field that swallows keystrokes.
                None => {
                    let shown = display(ctx, value.as_ref(), scope);
                    let (shown, colour) = match shown.is_empty() {
                        true => (
                            display(ctx, placeholder.as_ref(), scope),
                            theme::text_faint(),
                        ),
                        false => (shown, theme::text()),
                    };
                    let size = theme::font(Family::Chrome, Role::Body);
                    field(theme::border(), false)
                        .map(|this| match long {
                            true => this
                                .items_start()
                                .py_1()
                                .min_h(size * 1.5 * area_rows(*rows) as f32),
                            false => this.h(px(28.)),
                        })
                        .min_w(px(140.))
                        .bg(theme::surface_raised())
                        .px_2()
                        .child(
                            div()
                                .text_size(theme::font(Family::Chrome, Role::Body))
                                .text_color(colour)
                                .child(shown),
                        )
                        .into_any_element()
                }
            };
            labelled(
                ctx,
                label.as_ref(),
                scope,
                control,
                value.as_ref(),
                ctx.invalid.get(&key),
            )
        }

        Kind::CheckBox { label, value, .. } => {
            let checked = value
                .as_ref()
                .map(|value| value.as_bool(ctx.model, scope))
                .unwrap_or(false);
            let write = value.as_ref().and_then(|value| value.write_target(scope));
            let on_value = ctx.hooks.on_value.clone();
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    // The label is a part of the control, so the row takes the click and not the box.
                    div()
                        .id(eid2("a2ui-check", id, scope.key()))
                        .self_start()
                        .max_w_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(write.is_some(), |this| this.cursor_pointer())
                        .on_click(move |_, window, cx| {
                            if let Some(path) = &write {
                                on_value(
                                    SharedString::from(path.clone()),
                                    Value::Bool(!checked),
                                    window,
                                    cx,
                                );
                            }
                        })
                        .child(check_box(
                            eid2("a2ui-check-box", id, scope.key()),
                            checked,
                            |_, _, _| {},
                        ))
                        .child(
                            div()
                                .text_size(theme::font(Family::Chrome, Role::Body))
                                .text_color(theme::text())
                                .child(display(ctx, label.as_ref(), scope)),
                        ),
                )
                .children(binding_note(ctx, value.as_ref()))
                .children(invalid_note(ctx.invalid.get(&key)))
                .into_any_element()
        }

        Kind::Slider {
            label,
            value,
            min,
            max,
            steps,
            ..
        } => {
            let range = Range::of(*min, *max, *steps);
            let now = value
                .as_ref()
                .and_then(|value| value.as_f64(ctx.model, scope));
            let now = range.read(now);
            let track = match ctx.sliders.get(&key) {
                Some(drag) => {
                    let tip = display(ctx, label.as_ref(), scope);
                    let tip = if tip.is_empty() { "Value".into() } else { tip };
                    let id = eid2("a2ui-slider", id, scope.key());
                    crate::ui::kit::Slider::new(id, &drag.state, tip).into_any_element()
                }
                // A literal has nowhere to write, so it is a reading and not a control.
                None => {
                    let along = (now - range.min) / (range.max - range.min);
                    meter(along, theme::accent()).into_any_element()
                }
            };
            let control = div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().flex_1().min_w(px(80.)).child(track))
                .child(
                    mono(format!("{}", range.round(now)), theme::text_muted())
                        .min_w(px(36.))
                        .flex()
                        .justify_end(),
                )
                .into_any_element();
            labelled(
                ctx,
                label.as_ref(),
                scope,
                control,
                value.as_ref(),
                ctx.invalid.get(&key),
            )
        }

        Kind::ChoicePicker {
            label,
            options,
            value,
            variant,
            display_style,
            filterable,
            ..
        } => {
            let single = variant.as_deref() != Some("multipleSelection");
            let chosen = value
                .as_ref()
                .map(|value| value.as_string_list(ctx.model, scope))
                .unwrap_or_default();
            let write = value.as_ref().and_then(|value| value.write_target(scope));

            let rows = options.iter().enumerate().map(|(index, option)| {
                let text = option
                    .label
                    .as_ref()
                    .map(|label| label.as_display_string(ctx.model, scope))
                    .unwrap_or_default();
                let value = option
                    .value
                    .as_ref()
                    .map(|value| value.as_display_string(ctx.model, scope))
                    .unwrap_or_default();
                let on = chosen.iter().any(|held| held == &value);
                let next = next_choice(&chosen, &value, single, on);
                let write = write.clone();
                let on_value = ctx.hooks.on_value.clone();
                let click = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
                    if let Some(path) = &write {
                        on_value(
                            SharedString::from(path.clone()),
                            Value::Array(next.iter().cloned().map(Value::String).collect()),
                            window,
                            cx,
                        );
                    }
                };
                let element_id = eid2("a2ui-choice", format!("{id}{}", scope.key()), index);
                match display_style.as_deref() == Some("checkbox") {
                    // Kubiq draws no radio glyph. A column of tick boxes is honest, and it is the
                    // value binding rather than the widget that keeps a single choice single.
                    true => div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(check_box(element_id, on, click))
                        .child(mono(
                            text,
                            match on {
                                true => theme::text(),
                                false => theme::text_muted(),
                            },
                        ))
                        .into_any_element(),
                    false => match single {
                        true => choice_pill(element_id, text, on, click).into_any_element(),
                        false => toggle_pill(element_id, text, theme::accent(), on, click)
                            .into_any_element(),
                    },
                }
            });

            let control = div()
                .flex()
                .when(display_style.as_deref() == Some("checkbox"), |this| {
                    this.flex_col().gap_1()
                })
                .when(display_style.as_deref() != Some("checkbox"), |this| {
                    this.flex_wrap().gap_1p5()
                })
                .children(rows)
                .into_any_element();

            let control = match filterable {
                // The bar is drawn because the payload asked for it; what it does not yet do is
                // filter, which is state this surface does not carry. Said, rather than faked.
                true => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        field(theme::border(), false).h(px(24.)).px_2().child(
                            mono("filter\u{2026}", theme::text_faint())
                                .text_size(theme::font(Family::Chrome, Role::Meta)),
                        ),
                    )
                    .child(control)
                    .into_any_element(),
                false => control,
            };

            labelled(
                ctx,
                label.as_ref(),
                scope,
                control,
                value.as_ref(),
                ctx.invalid.get(&key),
            )
        }

        // Both flags default to false, and an upstream fixture ships exactly that, so the neither
        // state is the ordinary one: no glyph, and a line saying what it means.
        Kind::DateTimeInput {
            label,
            value,
            enable_date,
            enable_time,
            ..
        } => {
            let mut box_ = field(theme::border(), false).h(px(26.)).px_2().gap_1p5();
            if *enable_date {
                box_ = box_.child(
                    Icon::new(IconName::Calendar)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                );
            }
            if *enable_time {
                // Kubiq's set has no clock; the spinner's dial is the nearest honest stand-in.
                box_ = box_.child(
                    Icon::new(IconName::LoaderCircle)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                );
            }
            let box_ = match ctx.fields.get(&key) {
                Some(field_state) => box_.child(
                    Input::new(&field_state.input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
                None => box_.child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(display(ctx, value.as_ref(), scope)),
                ),
            };
            let control = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(box_)
                .when(!enable_date && !enable_time, |this| {
                    this.child(note("enableDate and enableTime are both false"))
                })
                .into_any_element();
            labelled(
                ctx,
                label.as_ref(),
                scope,
                control,
                value.as_ref(),
                ctx.invalid.get(&key),
            )
        }

        Kind::Row { .. }
        | Kind::Column { .. }
        | Kind::List { .. }
        | Kind::Card { .. }
        | Kind::Tabs { .. }
        | Kind::Modal { .. }
        | Kind::Extension { .. } => div().into_any_element(),
    }
}

/// A row or a column of children, with A2UI's alignment words mapped onto the flex box.
///
/// **`align` defaults to `stretch`**, which is the catalog's default and not the one this renderer
/// used to take — a `Column` of cards that does not fill its width is not what any payload written
/// against the specification expects.
fn container(
    ctx: &Ctx,
    depth: u32,
    scope: Scope<'_>,
    children: &Children,
    shape: Shape<'_>,
) -> AnyElement {
    let across = shape.stretches_across();
    // A template is one component drawn once per element the pointer finds, with that element as
    // the binding scope — which is what makes a relative path inside it resolve.
    let kids: Vec<AnyElement> = match children.template() {
        Some((path, template)) => {
            let base = scope.resolve(path);
            let count = crate::state::a2ui::value::get(ctx.model, &base)
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let one = |index: usize| {
                let item = format!("{base}/{index}");
                let scope = Scope {
                    item: Some(&item),
                    index: Some(index),
                };
                node(ctx, template, depth + 1, scope, across)
            };
            (0..count).map(one).collect()
        }
        None => {
            let one = |id: &String| placed(ctx, id, depth + 1, scope, shape.flow, across);
            children.ids().iter().map(one).collect()
        }
    };
    arranged(shape, kids)
}

/// How a container lays its children.
struct Shape<'a> {
    flow: Flow,
    fills: bool,
    /// Its own place, as [`node`] has it.
    across: bool,
    justify: Option<&'a str>,
    align: Option<&'a str>,
    gap: f32,
}

impl Shape<'_> {
    /// Whether each child is as wide as the container, which is `across` for the children.
    fn stretches_across(&self) -> bool {
        matches!(self.flow, Flow::Column { .. })
            && !matches!(self.align, Some("center" | "end" | "start"))
    }
}

fn arranged(shape: Shape<'_>, kids: Vec<AnyElement>) -> AnyElement {
    let root = div()
        .flex()
        .min_w(px(0.))
        .gap(rems(shape.gap * 0.25))
        .map(|this| match shape.flow {
            Flow::Row => this,
            Flow::Wrap => this.flex_wrap(),
            Flow::Column { .. } => this.flex_col(),
        })
        .when(shape.across, |this| this.w_full())
        .when(shape.fills, |this| this.flex_1().min_h(px(0.)));

    let root = match shape.justify {
        Some("center") => root.justify_center(),
        Some("end") => root.justify_end(),
        Some("spaceBetween") => root.justify_between(),
        Some("spaceAround") => root.justify_around(),
        Some("spaceEvenly") => root.justify_evenly(),
        _ => root.justify_start(),
    };
    let root = match shape.align {
        Some("center") => root.items_center(),
        Some("end") => root.items_end(),
        Some("start") => root.items_start(),
        // A height that is passed down goes to every child of a row.
        _ => root.items_stretch(),
    };
    root.children(kids).into_any_element()
}

/// The box of a `Card`. Not `kit::card`: that one is a thing to pick, and a card of the catalog has
/// no action.
fn card(child: AnyElement, still: bool, fills: bool, across: bool) -> AnyElement {
    slab(theme::border())
        .map(|this| match still {
            true => this.p_2(),
            false => this.p_3(),
        })
        .gap_2()
        .when(across, |this| this.w_full())
        .when(fills && !still, |this| this.flex_1().min_h(px(0.)))
        .child(child)
        .into_any_element()
}

/// The strip of a `Tabs`, over the page that is in front.
fn tabbed(
    ctx: &Ctx,
    id: &str,
    tabs: &[TabEntry],
    selected: usize,
    page: AnyElement,
    scope: Scope<'_>,
    across: bool,
) -> AnyElement {
    let key = scoped(id, scope);
    let strip = tabs.iter().enumerate().map(|(index, tab)| {
        let on_tab = ctx.hooks.on_tab.clone();
        let owner = SharedString::from(id.to_string());
        let title = display(ctx, tab.title.as_ref(), scope);
        let key = eid2("a2ui-tab", &key, index);
        tab_button(key, title, index == selected, move |window, cx| {
            on_tab(owner.clone(), index, window, cx)
        })
    });
    let fills = ctx.fills_at(id);
    let flush = ctx.fills_at(&tabs[selected].child);
    div()
        .flex()
        .flex_col()
        .when(across, |this| this.w_full())
        .when(fills, |this| this.flex_1().min_h(px(0.)))
        .child(
            div()
                .flex()
                .flex_none()
                .border_b(px(theme::hairline()))
                .border_color(theme::border())
                .children(strip),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .min_w(px(0.))
                // What fills is flush, like a list under the tabs of the window.
                .when(!flush, |this| this.pt_3())
                .when(fills, |this| this.flex_1().min_h(px(0.)))
                .child(page),
        )
        .into_any_element()
}

/// A `Modal`, with its content under it when it is open. Not `kit::modal`: a real overlay belongs
/// to the page hosting this surface, and one is painted at the window origin. Inline disclosure is
/// what a preview can honestly show.
fn disclosure(
    ctx: &Ctx,
    id: &str,
    trigger: AnyElement,
    content: Option<AnyElement>,
    scope: Scope<'_>,
    across: bool,
) -> AnyElement {
    let on_modal = ctx.hooks.on_modal.clone();
    let owner = SharedString::from(id.to_string());
    div()
        .flex()
        .flex_col()
        .when(across, |this| this.w_full())
        .gap_2()
        .child(
            div()
                .id(eid2("a2ui-modal", id, scope.key()))
                .cursor_pointer()
                .child(trigger)
                .on_click(move |_, window, cx| on_modal(owner.clone(), window, cx)),
        )
        .children(content.map(|content| {
            slab(theme::accent())
                .w_full()
                .bg(theme::surface_raised())
                .p_2()
                .gap_2()
                .child(content)
        }))
        .into_any_element()
}

/// Whether a column starts with a `Toolbar`, which is what makes it a tool and not a page.
fn has_toolbar(ctx: &Ctx, children: &Children) -> bool {
    let first = children.ids().first().and_then(|id| ctx.surface.get(id));
    first.is_some_and(
        |first| matches!(&first.kind, Kind::Extension { component, .. } if component == "Toolbar"),
    )
}

/// A button, and the one place a surface can refuse to do what it was asked.
#[allow(clippy::too_many_arguments)]
fn button(
    ctx: &Ctx,
    id: &str,
    key: &str,
    label: Option<SharedString>,
    icon: Option<Icon>,
    variant: Option<&str>,
    has_action: bool,
    disabled: Option<SharedString>,
    scope: Scope<'_>,
) -> AnyElement {
    // `disabled` holds the reason, which may be empty. A disabled button takes no press at all. One
    // that a check blocks does, because the press is what shows the reader which input is wrong.
    let enabled = disabled.is_none();
    let reason = disabled.unwrap_or_default();
    let element_id = eid2("a2ui-button", id, scope.key());
    let on_action = ctx.hooks.on_action.clone();
    let fired = SharedString::from(key.to_string());
    let click = move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| {
        on_action(fired.clone(), window, cx)
    };

    let label = label.filter(|label| !label.is_empty());
    let inner = match (icon, label) {
        (Some(icon), None) => {
            let tip = match reason.is_empty() {
                true => "Button".into(),
                false => reason,
            };
            icon_button_if(element_id, icon, tip, enabled, click).into_any_element()
        }
        (icon, label) => {
            let style = match variant {
                Some("primary") => ButtonStyle::Primary,
                Some("danger") => ButtonStyle::Danger,
                // The catalog's third variant: a label that is a button, with no chrome around it.
                Some("borderless") => ButtonStyle::Ghost,
                _ => ButtonStyle::Secondary,
            };
            let label = label.unwrap_or_else(|| "Button".into());
            text_button_if(element_id, style, icon, label, enabled, reason, click)
                .into_any_element()
        }
    };
    dimmed(inner, enabled && ctx.blocked && has_action)
}

/// One title of a tab strip, marked on its bottom edge like every strip of the window.
pub(crate) fn tab_button(
    id: gpui::ElementId,
    title: SharedString,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .h(px(theme::scaled(32.)))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .border_b_2()
        .border_color(match active {
            true => theme::accent(),
            false => theme::transparent(),
        })
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(match active {
            true => theme::text(),
            false => theme::text_muted(),
        })
        .cursor_pointer()
        .hover(|this| this.bg(theme::hover()).text_color(theme::text()))
        .child(title)
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

/// A failing check disables the action rather than firing it, which is the catalog's own
/// instruction — so a blocked button is drawn as one that will not go, before it is pressed.
fn dimmed(inner: AnyElement, blocked: bool) -> AnyElement {
    match blocked {
        true => div().opacity(0.5).child(inner).into_any_element(),
        false => inner,
    }
}

/// The glyph a button draws instead of a label, when its child is an `Icon` this build can draw.
///
/// The catalog's own guidance: a button's child is usually a `Text`, and an `Icon` only for an
/// icon-only button. A `svgPath` glyph has no name, so a button with one falls through to the
/// labelled shapes rather than losing its action to a button with nothing in it.
fn button_icon(ctx: &Ctx, child: &str, scope: Scope<'_>) -> Option<Icon> {
    let Kind::Icon { name, .. } = &ctx.surface.get(child)?.kind else {
        return None;
    };
    icons::icon(name.as_ref()?.eval(ctx.model, scope).as_str()?)
}

/// The list a choice writes back, for a click on one option.
fn next_choice(chosen: &[String], value: &str, single: bool, on: bool) -> Vec<String> {
    match (single, on) {
        // One of a set: picking is replacing, and picking the held one again keeps it. A choice
        // with no value is worse than a choice the reader cannot undo.
        (true, _) => vec![value.to_string()],
        (false, true) => chosen
            .iter()
            .filter(|held| *held != value)
            .cloned()
            .collect(),
        (false, false) => {
            let mut next = chosen.to_vec();
            next.push(value.to_string());
            next
        }
    }
}

/// What to draw for a property: whatever it evaluated to, as text.
fn display(ctx: &Ctx, prop: Option<&Dynamic>, scope: Scope<'_>) -> SharedString {
    SharedString::from(
        prop.map(|prop| prop.as_display_string(ctx.model, scope))
            .unwrap_or_default(),
    )
}

/// A label above a control, the pointer it writes to under it, and what refused it.
fn labelled(
    ctx: &Ctx,
    label: Option<&Dynamic>,
    scope: Scope<'_>,
    control: AnyElement,
    bound: Option<&Dynamic>,
    invalid: Option<&String>,
) -> AnyElement {
    let label = display(ctx, label, scope);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children((!label.is_empty()).then(|| {
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(label)
        }))
        .child(control)
        .children(binding_note(ctx, bound))
        .children(invalid_note(invalid))
        .into_any_element()
}

/// The pointer a bound property names, drawn as the pointer it is.
///
/// A bound property now draws its *value*, which is the whole point of the data model — so this is
/// the only thing left on the page that says where a keystroke went.
fn binding_note(ctx: &Ctx, bound: Option<&Dynamic>) -> Option<AnyElement> {
    let bound = bound.filter(|_| ctx.show_bindings);
    bound.and_then(Dynamic::path).map(|path| {
        mono(format!("↳ {path}"), theme::text_faint())
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .into_any_element()
    })
}

/// What a failing check said, under the input that failed it.
fn invalid_note(invalid: Option<&String>) -> Option<AnyElement> {
    invalid.map(|message| {
        mono(message.clone(), theme::danger())
            .text_size(theme::font(Family::Chrome, Role::Meta))
            .into_any_element()
    })
}

/// A faint aside: what the renderer is not doing, said where it would have been done.
pub(crate) fn note(text: impl Into<SharedString>) -> AnyElement {
    mono(text.into(), theme::text_faint())
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .into_any_element()
}

/// A refusal: what the surface would not draw, and why. Never a blank — a blank box cannot be told
/// apart from an empty drawing, and a security boundary that is invisible is not one.
pub(crate) fn refused(text: impl Into<SharedString>) -> AnyElement {
    slab(theme::danger())
        .p_2()
        .child(
            mono(text.into(), theme::danger()).text_size(theme::font(Family::Chrome, Role::Meta)),
        )
        .into_any_element()
}

/// A child id nothing in the surface answers to. A payload may name one that never arrives.
fn missing(id: &str) -> AnyElement {
    mono(format!("‹missing: {id}›"), theme::danger()).into_any_element()
}

/// The box an `Image` of each catalog variant occupies.
fn image_box(variant: Option<&str>) -> (f32, Option<f32>) {
    match variant {
        Some("icon") => (theme::a2ui_image_icon(), Some(theme::a2ui_image_icon())),
        Some("avatar") => (theme::a2ui_image_avatar(), Some(theme::a2ui_image_avatar())),
        Some("smallFeature") => (theme::a2ui_image_small(), None),
        Some("largeFeature") => (theme::a2ui_image_large(), None),
        Some("header") => (
            theme::a2ui_image_large(),
            Some(theme::a2ui_image_header_h()),
        ),
        _ => (theme::a2ui_image_medium(), None),
    }
}

/// Media this surface will not fetch: what it is, and where it would have come from.
fn framed(icon: IconName, title: &str, url: &str) -> gpui::Div {
    slab(theme::border())
        .p_2()
        .gap_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(
                    Icon::new(icon)
                        .with_size(Size::XSmall)
                        .text_color(theme::text_faint()),
                )
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text_muted())
                        .child(SharedString::from(title.to_string())),
                ),
        )
        .child(
            mono(url.to_string(), theme::text_faint())
                .text_size(theme::font(Family::Chrome, Role::Meta)),
        )
}

/// Sizing a framed placeholder, which is layout even when there is no picture in it.
trait PipeSize {
    fn pipe_size(self, width: f32, height: Option<f32>) -> AnyElement;
    fn pipe_none(self) -> AnyElement;
}

impl PipeSize for gpui::Div {
    fn pipe_size(self, width: f32, height: Option<f32>) -> AnyElement {
        let mut el = self.flex_none().w(px(width));
        if let Some(height) = height {
            el = el.h(px(height));
        }
        el.into_any_element()
    }

    fn pipe_none(self) -> AnyElement {
        self.into_any_element()
    }
}

/// What a button says for its child: the child's text, nothing for an icon that draws, or the
/// child's id.
fn button_label(ctx: &Ctx, child: &str, scope: Scope<'_>) -> SharedString {
    if button_icon(ctx, child, scope).is_some() {
        return SharedString::default();
    }
    match ctx.surface.get(child).map(|child| &child.kind) {
        Some(Kind::Text { text, .. }) => display(ctx, text.as_ref(), scope),
        _ => SharedString::from(child.to_string()),
    }
}
