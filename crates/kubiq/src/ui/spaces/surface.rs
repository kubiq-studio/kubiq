//! One surface by its id, wherever it stands: a panel, a box on a canvas, a component of a form.

use std::rc::Rc;

use crate::theme::{self, Family, Role};
use crate::ui::a2ui;
use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName, Sizable as _};

use kubiq_spaces::limits;

use crate::ui::spaces::element::{Framed, framed};
use crate::ui::spaces::places::Spot;
use crate::ui::spaces::stats::Meter;
use crate::ui::spaces::view::{SpaceView, host_of};
use crate::ui::spaces::{canvas, html};

/// How many surfaces may stand inside each other.
pub const DEPTH: usize = 4;

/// The surfaces round the one that is drawn, outermost first, and the scale they give it.
#[derive(Clone)]
pub struct Chain {
    ids: Rc<Vec<String>>,
    pub scale: f32,
    /// It stands in a dock of the window, so the frame of the space does not count it.
    docked: bool,
    /// The components round this place, over every surface. GPUI lays a tree out by recursion, so the
    /// stack of the interface thread is what this protects.
    depth: usize,
}

impl Default for Chain {
    fn default() -> Self {
        Chain {
            ids: Rc::default(),
            scale: 1.0,
            docked: false,
            depth: 0,
        }
    }
}

impl Chain {
    /// For a panel in a dock of the window.
    pub fn docked() -> Self {
        Chain {
            docked: true,
            ..Chain::default()
        }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn scaled(&self, by: f32) -> Self {
        Chain {
            ids: self.ids.clone(),
            scale: self.scale * by,
            docked: self.docked,
            depth: self.depth,
        }
    }

    /// The chain with one more surface, or why that surface is not drawn.
    fn with(&self, id: &str) -> Result<Self, String> {
        if self.ids.iter().any(|held| held == id) {
            return Err(format!("Surface `{id}` contains itself."));
        }
        if self.ids.len() >= DEPTH {
            return Err(format!("Surfaces stand at most {DEPTH} deep."));
        }
        let ids = self.ids.iter().cloned().chain([id.to_string()]).collect();
        Ok(Chain {
            ids: Rc::new(ids),
            scale: self.scale,
            docked: self.docked,
            depth: self.depth,
        })
    }
}

/// The place of a surface: it fills its parent, and its time is measured.
pub fn placed(
    space: &Entity<SpaceView>,
    meter: &Meter,
    id: &str,
    chain: &Chain,
    pad: bool,
) -> Framed {
    let (stats, places) = (meter.of(id), meter.places.clone());
    let (space, id, chain) = (space.clone(), id.to_string(), chain.clone());
    framed(move |bounds, window, cx| {
        places.stands(Spot::Surface(id.clone()), bounds, window);
        draw_surface(&space, &id, &chain, pad, window, cx)
    })
    .metered(stats)
}

/// The surface, filling its parent. `pad` puts the usual space round a form.
pub fn draw_surface(
    space: &Entity<SpaceView>,
    id: &str,
    chain: &Chain,
    pad: bool,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let chain = match chain.with(id) {
        Ok(chain) => chain,
        Err(why) => return note(&why, IconName::TriangleAlert),
    };
    let view = space.read(cx);
    if view.canvases.contains_key(id) {
        canvas::draw::draw(space, id, chain)
    } else if view.pages.contains_key(id) {
        html::draw(space, id, chain)
    } else if view.views.contains_key(id) {
        space.update(cx, |space, cx| match space.views.get_mut(id) {
            Some(view) => view.draw(&chain, cx),
            None => div().into_any_element(),
        })
    } else if view.forms.contains_key(id) {
        form(space, id, &chain, pad, window, cx)
    } else {
        note(&format!("Surface `{id}` is not open."), IconName::Frame)
    }
}

/// The panels of the space show more than one frame can draw. The surfaces that came first are drawn.
pub fn no_room(space: &Entity<SpaceView>, id: &str, cx: &mut App) -> AnyElement {
    let text = format!(
        "Not drawn: too much to draw at one time. The limit is {} components.",
        limits::FRAME
    );
    let key = format!("{id} frame");
    space.update(cx, |s, cx| s.warn_once(key, id, &text, cx));
    note(&text, IconName::TriangleAlert)
}

/// Words in the middle of a place that has no content.
pub fn note(text: &str, icon: IconName) -> AnyElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .p_3()
        .child(
            Icon::new(icon)
                .with_size(theme::icon_md())
                .text_color(theme::text_faint()),
        )
        .child(
            div()
                .min_w(px(0.))
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text_faint())
                .child(text.to_string()),
        )
        .into_any_element()
}

fn form(
    space: &Entity<SpaceView>,
    id: &str,
    chain: &Chain,
    pad: bool,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let host = host_of(id);
    let size = match space.read(cx).size_of(id) {
        Ok(size) => size,
        Err(over) => return note(&over.to_string(), IconName::TriangleAlert),
    };
    let mut chain = chain.clone();
    chain.depth += size.depth;
    if chain.depth > limits::FRAME_DEPTH {
        return note(
            &format!(
                "Components of surfaces stand at most {} deep.",
                limits::FRAME_DEPTH
            ),
            IconName::TriangleAlert,
        );
    }
    if !chain.docked && !space.read(cx).fits(size.work + limits::SURFACE_WORK) {
        return no_room(space, id, cx);
    }
    let chain = &chain;
    let embed = {
        let (space, chain) = (space.clone(), chain.clone());
        let meter = space.read(cx).meter.clone();
        move |inner: &str, _key: &str| {
            placed(&space, &meter, inner, &chain, false).into_any_element()
        }
    };
    let Some(live) = space.read(cx).forms.get(id) else {
        return div().into_any_element();
    };
    let hooks = a2ui::Hooks {
        on_link: std::sync::Arc::new({
            let space = space.clone();
            move |link, _, _, cx| space.update(cx, |space, cx| space.follow(link, cx))
        }),
        ..a2ui::hooks(&host, space)
    };
    let Some(ctx) = a2ui::Ctx::new(live, hooks) else {
        return note("Nothing here yet.", IconName::Frame);
    };
    let ctx = ctx.embed(&embed);
    let fills = ctx.fills();
    let body = a2ui::render(&ctx);
    let frame = div()
        .id(SharedString::from(format!("form-{}", chain.ids.join("/"))))
        .size_full()
        .bg(theme::pane_bg())
        .text_size(theme::font(Family::Chrome, Role::Body))
        .text_color(theme::text());
    let frame = if pad { frame.p_3() } else { frame };
    match fills {
        true => frame
            .flex()
            .flex_col()
            .min_h(px(0.))
            .overflow_hidden()
            .child(body)
            .into_any_element(),
        false => {
            crate::ui::kit::scroll_area(frame.overflow_y_scroll().child(body)).into_any_element()
        }
    }
}
