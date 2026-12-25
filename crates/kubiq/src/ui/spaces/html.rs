//! A page in a space, in one of two ways.
//!
//! **Pictures.** The host draws the page in a headless browser and sends pictures, and the pointer
//! and the keys go back to it. It is the default, and it works in every place of a surface.
//!
//! **Live.** The page runs in the web view of the system, which stands over the window. It needs three
//! things: the script asked for it, the user allowed it (`web:live`), and the surface is a panel of
//! its own. A native view does not scale with a board and is not cut by what is round it, so a page in
//! a box or in a form is always a picture. Without a web view (Linux) it is a picture too.
//!
//! A page is code of the space, so it is not trusted. The only way into the web view that this folder
//! may name is `web_view::open_guarded`, and `tests/spaces_no_io.rs` checks that.

use std::sync::Arc;

use crate::theme;
use crate::ui::{kit, web_view};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Entity, FocusHandle, Image, ImageFormat, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    RenderImage, ScrollWheelEvent, SharedString, Styled, Window, div, img,
};
use gpui_component::IconName;
use kubiq_spaces::proto::{HtmlInput, Request};

use crate::ui::spaces::element::framed;
use crate::ui::spaces::surface::{Chain, note};
use crate::ui::spaces::view::SpaceView;

pub struct Page {
    pub url: String,
    pub focus: FocusHandle,
    image: Option<Arc<RenderImage>>,
    /// The size of the last picture and the size last asked for, in the page's own pixels. The
    /// second also has the pixels of the screen for each of those.
    pub size: (u32, u32),
    asked: (u32, u32, u32),
    failed: Option<String>,
    way: Way,
}

/// How the page is shown. The first draw decides between the first two, and it holds until the page
/// is loaded again, because one address must not run in two browsers.
#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// The script asked for a browser in the window. Nothing has drawn the page yet.
    WantsLive,
    /// In the web view with this key.
    Live(String),
    Picture,
}

impl Page {
    pub fn new(url: String, live: bool, focus: FocusHandle) -> Self {
        Page {
            way: match live {
                true => Way::WantsLive,
                false => Way::Picture,
            },
            url,
            focus,
            image: None,
            size: (0, 0),
            asked: (0, 0, 0),
            failed: None,
        }
    }

    /// The page that takes the place of `old`, as after a reload. The host half has a new page too, so
    /// it hears the size again.
    pub fn after(mut self, mut old: Page) -> Self {
        (self.image, self.size) = (old.image.take(), old.size);
        self.focus = old.focus.clone();
        old.close();
        self
    }

    /// Whether the page is in a browser in the window.
    pub fn is_live(&self) -> bool {
        matches!(self.way, Way::Live(_))
    }

    /// End the browser of the page.
    pub fn close(self) {
        if let Way::Live(key) = &self.way {
            web_view::close(key);
        }
    }

    pub fn picture(
        &mut self,
        size: (u32, u32),
        png: &Arc<Vec<u8>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let image = Image::from_bytes(ImageFormat::Png, png.to_vec());
        match image.to_image_data(cx.svg_renderer()) {
            Ok(image) => {
                if let Some(old) = self.image.replace(image) {
                    cx.drop_image(old, Some(window));
                }
                self.size = size;
                self.failed = None;
            }
            Err(why) => self.failed = Some(format!("The picture of the page is not valid: {why}")),
        }
    }

    /// It has asked for a picture and none has come.
    pub fn waits(&self) -> bool {
        self.asked.0 > 0 && self.image.is_none() && self.failed.is_none()
    }
}

/// `http://127.0.0.1:<port>/<token>/`, the only place where the page may be.
fn scope(url: &str) -> Option<String> {
    let parts: Vec<&str> = url.splitn(5, '/').collect();
    match parts.as_slice() {
        ["http:", "", origin, token, _] => Some(format!("http://{origin}/{token}/")),
        _ => None,
    }
}

/// The page in the web view of the system, when that is its way.
fn live(
    space: &Entity<SpaceView>,
    id: &SharedString,
    chain: &Chain,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let view = space.read(cx);
    let covered = view.covered();
    let page = view.pages.get(id.as_ref())?;
    let key = match &page.way {
        Way::Picture => return None,
        Way::Live(key) => key.clone(),
        Way::WantsLive => {
            let url = page.url.clone();
            // The address has the port and the token, so no other page has this key.
            let key = format!("space:{url}");
            let opened = match (chain.len(), scope(&url)) {
                _ if !web_view::SUPPORTED => Err("this system has no browser for a window"),
                (1, Some(scope)) => web_view::open_guarded(&key, &url, &scope, window, cx)
                    .map_err(|_| "the browser of the system did not start"),
                _ => Err("it stands inside another surface"),
            };
            space.update(cx, |s, cx| {
                let way = match opened {
                    Ok(()) => Way::Live(key.clone()),
                    Err(_) => Way::Picture,
                };
                if let Err(why) = opened {
                    let text = format!("The live page is shown as pictures, because {why}.");
                    s.warn_once(format!("{id} live"), id, &text, cx);
                }
                if let Some(page) = s.pages.get_mut(id.as_ref()) {
                    page.way = way;
                }
                // The panels are no cached view from now on.
                cx.notify();
            });
            opened.ok()?;
            key
        }
    };
    if chain.len() != 1 {
        return Some(note(
            "This page runs in a browser of its own, so it cannot stand here.",
            IconName::Frame,
        ));
    }
    let page = match covered {
        true => None,
        false => web_view::element(&key),
    };
    Some(
        div()
            .size_full()
            .flex()
            .bg(theme::pane_bg())
            .children(page)
            .into_any_element(),
    )
}

pub fn draw(space: &Entity<SpaceView>, id: &str, chain: Chain) -> AnyElement {
    let (space, id) = (space.clone(), SharedString::from(id.to_string()));
    framed(move |bounds, window, cx| {
        if let Some(page) = live(&space, &id, &chain, window, cx) {
            return page;
        }
        let scale = chain.scale;
        let to_page = |v: gpui::Pixels| (f32::from(v) / scale).round().max(1.0) as u32;
        let size = (to_page(bounds.size.width), to_page(bounds.size.height));
        // The page is as sharp as the text round it, at any zoom of a board. In whole steps, so that
        // a zoom does not ask for a new picture with every turn of the wheel.
        let pixels = (window.scale_factor() * scale).ceil().clamp(1.0, 4.0);
        let wanted = (size.0, size.1, pixels as u32);
        let (image, failed, focus) = space.update(cx, |s, cx| {
            let instance = s.instance;
            let mut ask = None;
            let Some(page) = s.pages.get_mut(id.as_ref()) else {
                return (None, None, None);
            };
            if page.asked != wanted {
                page.asked = wanted;
                ask = Some(Request::HtmlSize {
                    instance,
                    surface: id.to_string(),
                    w: size.0,
                    h: size.1,
                    scale: pixels,
                });
            }
            let out = (
                page.image.clone(),
                page.failed.clone(),
                Some(page.focus.clone()),
            );
            if let Some(ask) = ask {
                s.request(ask, cx);
            }
            out
        });
        let Some(focus) = focus else {
            return div().into_any_element();
        };
        if let Some(why) = failed {
            return note(&why, IconName::TriangleAlert);
        }
        frames(&space, &id, image, focus, bounds.origin, scale)
    })
    .into_any_element()
}

/// The picture of the page, and the way back for what the user does on it.
fn frames(
    space: &Entity<SpaceView>,
    id: &SharedString,
    image: Option<Arc<RenderImage>>,
    focus: FocusHandle,
    origin: gpui::Point<gpui::Pixels>,
    scale: f32,
) -> AnyElement {
    let at = move |p: gpui::Point<gpui::Pixels>| {
        (
            f32::from(p.x - origin.x) / scale,
            f32::from(p.y - origin.y) / scale,
        )
    };
    let send = {
        let (space, id) = (space.clone(), id.clone());
        move |input: HtmlInput, cx: &mut App| {
            space.update(cx, |s, cx| {
                let (instance, surface) = (s.instance, id.to_string());
                s.request(
                    Request::HtmlInput {
                        instance,
                        surface,
                        input,
                    },
                    cx,
                );
            });
        }
    };
    let (moved, down, up, wheel, key) =
        (send.clone(), send.clone(), send.clone(), send.clone(), send);
    let held = focus.clone();
    div()
        .id(SharedString::from(format!("page-{id}")))
        .size_full()
        .relative()
        .overflow_hidden()
        .bg(theme::pane_bg())
        .track_focus(&focus)
        .map(|this| match image {
            Some(image) => this.child(img(image).size_full()),
            None => this.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(kit::loading("page-loading", Some("Drawing the page"))),
            ),
        })
        .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
            let (x, y) = at(e.position);
            moved(
                HtmlInput::Move {
                    x,
                    y,
                    pressed: e.pressed_button.is_some(),
                },
                cx,
            );
        })
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| {
            held.focus(window, cx);
            let (x, y) = at(e.position);
            down(
                HtmlInput::Down {
                    x,
                    y,
                    count: e.click_count as u32,
                },
                cx,
            );
        })
        .on_mouse_up(MouseButton::Left, move |e: &MouseUpEvent, _, cx| {
            let (x, y) = at(e.position);
            up(HtmlInput::Up { x, y }, cx);
        })
        .on_scroll_wheel(move |e: &ScrollWheelEvent, window, cx| {
            // With the zoom key held the wheel is the board's.
            if e.modifiers.secondary() || e.modifiers.control {
                return;
            }
            let (x, y) = at(e.position);
            let d = e.delta.pixel_delta(window.line_height());
            let (dx, dy) = (f32::from(d.x), f32::from(d.y));
            wheel(HtmlInput::Wheel { x, y, dx, dy }, cx);
            cx.stop_propagation();
        })
        .on_key_down(move |e: &KeyDownEvent, _, cx| {
            let (k, m) = (&e.keystroke, e.keystroke.modifiers);
            let input = HtmlInput::Key {
                key: k.key.clone(),
                text: k.key_char.clone(),
                ctrl: m.control,
                shift: m.shift,
                alt: m.alt,
                meta: m.platform,
            };
            key(input, cx);
            cx.stop_propagation();
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::scope;

    #[test]
    fn the_scope_of_a_page_ends_after_its_token() {
        assert_eq!(
            scope("http://127.0.0.1:4100/token/web/a/index.html").as_deref(),
            Some("http://127.0.0.1:4100/token/")
        );
        for url in [
            "https://a.b/token/x",
            "http://127.0.0.1:4100/",
            "about:blank",
        ] {
            assert_eq!(scope(url), None, "{url}");
        }
    }
}
