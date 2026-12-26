//! The near-fullscreen zoom modal (T-185): one picture, on the same pan-and-zoom camera a diagram
//! panel already draws with, plus a Copy button. The picture is an image, or an Archify scene that
//! the native painter draws.
//!
//! Raised from the corner button [`super::zoom_button`] puts on a scaled-down image or diagram in
//! a markdown preview. One instance, on [`crate::state::overlay::Layer::ImageZoom`]'s own rule —
//! `crate::state::workbench::WorkbenchState::image_zoom` carries which picture.

use gpui::{
    AnyElement, ClickEvent, Context, ImageSource, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, img, px,
};
use gpui_component::IconName;

use crate::app::AppState;
use crate::state::figures::step_overlay;
use crate::state::overlay::Layer;
use crate::state::viewport::Content;
use crate::state::zoom::{ImageZoom, ZoomControls, ZoomPicture};
use crate::theme;
use crate::ui::kit::{ghost_button, icon_button, modal_sized, primary_button};

/// How much of the window the modal takes — near-fullscreen, with a margin the scrim reads through.
const MODAL_FRACTION: f32 = 0.92;

/// The modal, or nothing when it is not up. The caller — `ui::shell` — only calls this when
/// `app.workbench.image_zoom` is `Some`, the same shape every other one-at-a-time modal follows,
/// but reading the option here too keeps this function safe to call unconditionally.
pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(zoom) = app.workbench.image_zoom.clone() else {
        return div().into_any_element();
    };

    let viewport = window.viewport_size();
    let width = f32::from(viewport.width) * MODAL_FRACTION;
    let height = f32::from(viewport.height) * MODAL_FRACTION;

    let key = zoom.camera_key();
    let body = match &zoom.picture {
        ZoomPicture::Image { image, .. } => image_body(app, &key, &zoom, image.clone(), cx),
        ZoomPicture::Scene(scene) => scene_body(app, &key, scene, window, cx),
        ZoomPicture::Drawing(drawing) => super::scene::drawing_live(app, &key, drawing.clone(), cx),
        ZoomPicture::Blocks(blocks) => blocks_body(&key, blocks),
    };
    let controls = zoom.controls.as_ref();
    let footer = footer(app, controls, cx);

    modal_sized(
        "image-zoom-modal",
        theme::accent(),
        width,
        Some(height),
        &zoom.title,
        None,
        body,
        footer,
        crate::ui::dismiss(&cx.entity(), Layer::ImageZoom, |this, _, cx| {
            this.close_image_zoom(cx)
        }),
        window,
    )
}

/// An image under the camera: the sharp copy once there is one, and GPUI's own decode until then.
fn image_body(
    app: &AppState,
    key: &str,
    zoom: &ImageZoom,
    image: std::sync::Arc<gpui::Image>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (width, height) = zoom.size();
    let content = Content::from_size(width, height);
    let vp = app.viewport(key);
    let camera = vp.camera(content, vp.panel_w, vp.panel_h);
    let source = match &zoom.sharp.drawn {
        Some(sharp) => ImageSource::Render(sharp.clone()),
        None => ImageSource::Image(image),
    };
    let picture = img(source)
        .absolute()
        .left(px(camera.offset_x))
        .top(px(camera.offset_y))
        .w(px(width * camera.scale))
        .h(px(height * camera.scale));
    super::viewport::surface(
        app,
        key,
        theme::app_bg(),
        content,
        picture,
        div().into_any_element(),
        cx,
    )
}

/// A scene under the same camera, drawn by the Archify painter with the motion the viewer has. A
/// step of an agent's figure replaces that motion while the dialog shows it.
pub(crate) fn scene_body(
    app: &AppState,
    key: &str,
    scene: &std::sync::Arc<kubiq_archify::scene::Scene>,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    use crate::state::archify::{animate, motion, ui};

    crate::ui::archify::theme::set_preset(scene.preset);
    let interaction = ui(cx).peek_view(key);
    let overlay = match app.figure_step(key) {
        Some(step) => std::sync::Arc::new(step_overlay(scene, step)),
        None => animate::advance(app, key, scene, false, &interaction, window, cx),
    };
    motion::drive(key, window, cx);
    crate::ui::archify::paint::preview(app, key, scene.clone(), overlay, cx)
}

/// Blocks at a width that a person can read, with a scroll of their own.
pub(crate) fn blocks_body(key: &str, blocks: &crate::state::a2ui::Parsed) -> AnyElement {
    crate::ui::kit::scroll_area(
        div()
            .id(crate::ui::eid("blocks", key))
            .size_full()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .bg(theme::app_bg())
            .p_4()
            .child(
                div()
                    .w_full()
                    .max_w(px(theme::FIGURE_BLOCKS_WIDTH))
                    .mx_auto()
                    .child(crate::ui::a2ui::still(blocks)),
            ),
    )
    .into_any_element()
}

/// The caller's own controls, Close and Copy, plus the reminder of how to get back to fitted. The
/// corner button already told the reader that wheel-zoom and drag work.
fn footer(
    app: &AppState,
    controls: Option<&ZoomControls>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // The controls of a figure have a Copy of their own, with the formats.
    let copies = controls.is_none();
    let controls = controls.map(|build| build(app, cx));
    let view = cx.entity();
    let close_view = view.clone();
    let copy_view = view;
    // The caller's controls start at the left edge, so a caption that changes moves no button.
    let row = match copies {
        true => div(),
        false => div().flex_1().min_w(px(0.)),
    };
    row.flex()
        .items_center()
        .gap_2()
        .children(controls)
        .child(ghost_button(
            "image-zoom-close",
            None,
            "Close",
            move |_: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                close_view.update(cx, |this, cx| this.close_image_zoom(cx));
            },
        ))
        .children(copies.then(|| {
            primary_button(
                "image-zoom-copy",
                Some(IconName::Copy),
                "Copy image",
                move |_: &ClickEvent, _window: &mut Window, cx: &mut gpui::App| {
                    copy_view.update(cx, |this, cx| this.copy_zoomed_image(cx));
                },
            )
        }))
        .into_any_element()
}

/// The small corner button every scaled-down picture carries: opens [`render`] on this picture.
///
/// Built with the platform's own `window.root` lookup rather than `cx.listener`, because the two
/// call sites that need it — a fence's block renderer, handed only a `Window` and an `App` — have
/// no `Context<AppState>` to close over in the first place. See `ui/viewer/markdown.rs`'s own note
/// on what a block renderer is handed.
pub(crate) fn zoom_button(id: gpui::ElementId, target: ImageZoom) -> AnyElement {
    icon_button(
        id,
        IconName::Maximize,
        "Zoom \u{2014} opens near-fullscreen, with pan, zoom and Copy",
        false,
        move |_: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
            open(target.clone(), window, cx)
        },
    )
    .into_any_element()
}

/// Raise the modal on `target` from a place handed only a `Window` and an `App` — a corner button,
/// or the markdown view's block toolbar. Reached through the window's root, as [`zoom_button`]
/// explains.
pub(crate) fn open(target: ImageZoom, window: &mut Window, cx: &mut gpui::App) {
    if let Some(Some(app)) = window.root::<AppState>() {
        app.update(cx, |this, cx| this.open_image_zoom(target, cx));
    }
}
