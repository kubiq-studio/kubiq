//! An element that knows its own bounds before it builds what is inside, and can draw that content
//! at a scale.
//!
//! A canvas needs both. It draws only what is in view, so it needs its frame first. And a form in a
//! canvas box has to shrink with the board: type sizes come from the theme's metrics and spacing
//! from the rem, so both are set while the content is built, laid out and painted, and put back.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::theme;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, relative, size,
};

/// Hears how long the content took. The time of a [`Framed`] inside it that hears its own is not in
/// it.
pub trait Heard {
    /// To build the elements and to lay them out.
    fn laid_out(&mut self, took: Duration);
    fn painted(&mut self, took: Duration);
}

thread_local! {
    /// The time of the measured contents inside the one that runs.
    static INNER: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

type Meter = Rc<RefCell<dyn Heard>>;

/// Run `f`, and tell the meter its time. Without a meter no clock is read.
fn metered<R>(
    meter: &Option<Meter>,
    tell: fn(&mut dyn Heard, Duration),
    f: impl FnOnce() -> R,
) -> R {
    let Some(meter) = meter else { return f() };
    let outer = INNER.replace(Duration::ZERO);
    let begun = Instant::now();
    let out = f();
    let took = begun.elapsed();
    tell(
        &mut *meter.borrow_mut(),
        took.saturating_sub(INNER.replace(outer + took)),
    );
    out
}

type Build = Box<dyn FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement>;

pub struct Framed {
    build: Option<Build>,
    scale: f32,
    meter: Option<Meter>,
}

/// Fill the parent, and build the content once the size is known.
pub fn framed(
    build: impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) -> AnyElement + 'static,
) -> Framed {
    Framed {
        build: Some(Box::new(build)),
        scale: 1.0,
        meter: None,
    }
}

impl Framed {
    pub fn metered(mut self, meter: Meter) -> Self {
        self.meter = Some(meter);
        self
    }

    /// Draw the content as if the interface scale were `scale` times what it is.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    fn scaled<R>(&self, window: &mut Window, f: impl FnOnce(&mut Window) -> R) -> R {
        if (self.scale - 1.0).abs() < 0.001 {
            return f(window);
        }
        let held = theme::metrics();
        let ui = (held.ui_scale * self.scale).clamp(theme::UI_SCALE_MIN, theme::UI_SCALE_MAX);
        // What the interface scale cannot take, the type takes alone.
        let rest = held.ui_scale * self.scale / ui;
        theme::set_metrics(theme::Metrics {
            ui_scale: ui,
            chrome_trim: held.chrome_trim * rest,
            content_trim: held.content_trim * rest,
            conversation_trim: held.conversation_trim * rest,
            ..held
        });
        let rem = window.rem_size() * self.scale;
        let out = window.with_rem_size(Some(rem), f);
        theme::set_metrics(held);
        out
    }
}

impl IntoElement for Framed {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Framed {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let build = self.build.take()?;
        metered(
            &self.meter,
            |m, took| m.laid_out(took),
            || {
                self.scaled(window, |window| {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let mut element = build(bounds, window, cx);
                        let room = size(
                            AvailableSpace::Definite(bounds.size.width),
                            AvailableSpace::Definite(bounds.size.height),
                        );
                        element.prepaint_as_root(bounds.origin, room, window, cx);
                        Some(element)
                    })
                })
            },
        )
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        element: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(mut element) = element.take() {
            metered(
                &self.meter,
                |m, took| m.painted(took),
                || {
                    self.scaled(window, |window| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            element.paint(window, cx)
                        })
                    })
                },
            );
        }
    }
}

/// Paint quads that need no order against each other in one layer. GPUI looks for the place of each
/// quad among all others, and in a layer it looks once.
pub fn flat(inner: impl IntoElement) -> Flat {
    Flat(inner.into_any_element())
}

pub struct Flat(AnyElement);

impl IntoElement for Flat {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Flat {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.0.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_layer(bounds, |window| self.0.paint(window, cx));
    }
}
