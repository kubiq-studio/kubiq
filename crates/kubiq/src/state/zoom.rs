//! The zoom modal's own record (T-185): what it shows, and how sharp the picture is now.
//!
//! A picture drawn small in a document — a markdown image or a Mermaid diagram, both scaled down
//! to the reading measure — carries a corner button that opens the same picture near-fullscreen,
//! on the same pan-and-zoom camera [`crate::state::viewport`] already gives a panel. One record,
//! because only one instance is ever up at a time, on [`crate::state::overlay::Layer`]'s own rule.
//!
//! The modal shows an image, a [`Scene`], a [`Drawing`] or blocks. The window paints all but the
//! image again for each frame, so they are sharp at every scale. An SVG is pixels by the time GPUI draws it. When the camera
//! settles, the modal rasterises it again at the new scale, off the frame thread. A bitmap has no
//! more pixels to give and stays as it is.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyElement, Context, Image, ImageFormat, RenderImage};
use kubiq_archify::scene::Scene;
use kubiq_draw::Drawing;

use crate::app::{AppState, DiagramPicture};
use crate::state::a2ui::Parsed;

/// The longest side, in device pixels, that an SVG is rasterised at.
pub const SHARP_MAX: u32 = 4096;

/// How long the camera has to stand still before the picture is drawn again.
pub const SETTLE: Duration = Duration::from_millis(160);

/// What the modal shows.
#[derive(Clone)]
pub enum ZoomPicture {
    Image {
        image: Arc<Image>,
        width: f32,
        height: f32,
    },
    /// Painted by `ui/archify/paint.rs`, with its hover, its focus and its motion.
    Scene(Arc<Scene>),
    /// Painted by `ui/viewer/scene.rs`.
    Drawing(Arc<Drawing>),
    /// An A2UI surface. It fills the width of the modal and scrolls, so it has no camera.
    Blocks(Arc<Parsed>),
}

/// The controls a caller puts at the left of the modal's footer, built again for each frame.
///
/// *Previous* and *Next* of a figure with revisions go here, and so does a step playback. A button
/// that changes the picture opens the modal again on the other [`ImageZoom`].
pub type ZoomControls = Rc<dyn Fn(&AppState, &mut Context<AppState>) -> AnyElement>;

/// One picture raised into the zoom modal.
#[derive(Clone)]
pub struct ImageZoom {
    /// The camera key this picture's pan and zoom are kept under — its own
    /// [`crate::state::viewport::Viewport`] entry, distinct from the small inline one so opening
    /// the modal does not fight the document's own camera over the same state.
    pub key: String,
    /// What the modal's header says this picture is — the fence's language, or the image's own alt
    /// text or file name.
    pub title: String,
    pub picture: ZoomPicture,
    pub controls: Option<ZoomControls>,
    /// The source of a Mermaid fence. The window draws it again when the theme changes.
    pub mermaid: Option<String>,
    pub(crate) sharp: Sharp,
}

/// Where the sharp copy of an SVG has got to.
#[derive(Clone, Default)]
pub(crate) struct Sharp {
    /// The longest side asked for last. An answer for another size is late and is dropped.
    pub wanted: u32,
    pub drawn: Option<Arc<RenderImage>>,
}

impl ImageZoom {
    /// A picture GPUI decodes: a bitmap or an SVG, with the size it draws at when the scale is 1.
    pub fn image(
        key: impl Into<String>,
        title: impl Into<String>,
        image: Arc<Image>,
        width: f32,
        height: f32,
    ) -> Self {
        Self::new(
            key.into(),
            title.into(),
            ZoomPicture::Image {
                image,
                width,
                height,
            },
        )
    }

    /// A scene the native painter draws. Its size is its own view box.
    pub fn scene(key: impl Into<String>, title: impl Into<String>, scene: Arc<Scene>) -> Self {
        Self::new(key.into(), title.into(), ZoomPicture::Scene(scene))
    }

    pub fn new(key: String, title: String, picture: ZoomPicture) -> Self {
        Self {
            key,
            title,
            picture,
            controls: None,
            mermaid: None,
            sharp: Sharp::default(),
        }
    }

    /// The picture of a Mermaid fence, under the source as its key.
    pub fn diagram(source: &str, picture: &DiagramPicture) -> Self {
        let image = picture.image.clone();
        let mut zoom = Self::image(source, "Diagram", image, picture.width, picture.height);
        zoom.mermaid = Some(source.to_string());
        zoom
    }

    /// The same picture, with `controls` in the modal's footer.
    pub fn with_controls(mut self, controls: ZoomControls) -> Self {
        self.controls = Some(controls);
        self
    }

    /// The picture's own size. Zero for blocks, which take the width of the modal.
    pub fn size(&self) -> (f32, f32) {
        match &self.picture {
            ZoomPicture::Image { width, height, .. } => (*width, *height),
            ZoomPicture::Scene(scene) => (scene.view_box[0] as f32, scene.view_box[1] as f32),
            ZoomPicture::Drawing(drawing) => (drawing.bounds.width(), drawing.bounds.height()),
            ZoomPicture::Blocks(_) => (0.0, 0.0),
        }
    }

    /// The image it shows, or `None` for a picture that the window paints.
    pub fn as_image(&self) -> Option<&Arc<Image>> {
        match &self.picture {
            ZoomPicture::Image { image, .. } => Some(image),
            ZoomPicture::Scene(_) | ZoomPicture::Drawing(_) | ZoomPicture::Blocks(_) => None,
        }
    }

    /// The copy drawn for the scale on screen, once the camera has settled.
    pub fn sharp_copy(&self) -> Option<&Arc<RenderImage>> {
        self.sharp.drawn.as_ref()
    }

    /// The camera key the modal's own viewport is kept under, distinct from the small inline
    /// picture's so opening the modal does not fight the document's own camera over one entry.
    pub fn camera_key(&self) -> String {
        format!("zoom-modal::{}", self.key)
    }

    /// The longest side, in device pixels, that shows this picture sharp at `scale` device pixels
    /// for each picture unit. `None` for a picture that cannot be drawn again.
    pub fn sharp_side(&self, scale: f32) -> Option<u32> {
        let image = self.as_image()?;
        if image.format != ImageFormat::Svg {
            return None;
        }
        let (width, height) = self.size();
        let side = (width.max(height) * scale).round();
        (side.is_finite() && side >= 1.0).then(|| (side as u32).min(SHARP_MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(format: ImageFormat) -> ImageZoom {
        let image = Arc::new(Image::from_bytes(format, vec![1]));
        ImageZoom::image("k", "t", image, 800.0, 200.0)
    }

    #[test]
    fn an_svg_is_drawn_again_at_the_scale_on_screen_up_to_the_limit() {
        let svg = picture(ImageFormat::Svg);
        assert_eq!(svg.sharp_side(1.5), Some(1200));
        assert_eq!(svg.sharp_side(0.5), Some(400));
        assert_eq!(svg.sharp_side(16.0), Some(SHARP_MAX));
        assert_eq!(svg.sharp_side(0.0), None);
    }

    #[test]
    fn a_bitmap_and_a_scene_are_never_drawn_again() {
        assert_eq!(picture(ImageFormat::Png).sharp_side(4.0), None);
        let scene = kubiq_archify::scene::SceneBuilder::new(300.0, 120.0).build();
        let scene = ImageZoom::scene("k", "t", Arc::new(scene));
        assert_eq!(scene.sharp_side(4.0), None);
        assert_eq!(scene.size(), (300.0, 120.0));
        assert!(scene.as_image().is_none());
    }
}
