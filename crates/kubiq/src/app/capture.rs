//! The window-capture control: photograph this window into a dirty untitled tab.
//!
//! **The route is GPUI's own.** `Window::render_to_image` (the vendored GPUI, see
//! `vendor/README.md`) re-renders the window's last painted scene offscreen and reads it back, at
//! device pixels. No screen-recording permission is involved and nothing over the window — another
//! application, a notification — can end up in the picture. The read-back is premultiplied and
//! keeps the scene's alpha, so it is flattened onto the theme's `surface.app_bg` before encoding.
//!
//! **A webview is not in the scene**: it is a native view stacked over the window
//! (`ui/web_view.rs`), so the offscreen render has a blank where it is. On macOS each webview shown
//! in the window is snapshotted through WebKit and pasted over its rectangle. Where the platform has
//! no webview snapshot (Windows), a window showing one is captured by the operating system instead,
//! so the picture is never silently missing a panel.
//!
//! **The operating system's route is the fallback** — for that case, and for a render that fails
//! (a device lost on Windows, a never-painted window). It goes through gpui's screen-capture API:
//! a source is a display, never a window (`zed-scap` filters window targets out), so capturing
//! "the window" is a crop of a display frame to the window's bounds, at the window's scale. The
//! frame behind `ScreenCaptureFrame` is `scap`'s on Windows and Linux and a `CVImageBuffer` on
//! macOS; both are decoded here, on the capturer's own thread, because a `CVImageBuffer` is not
//! `Send` and RGBA bytes are. Where the platform has a prompt (macOS, Wayland),
//! `screen_capture_sources()` is the prompt.
//!
//! **A build on GPUI Fast captures nothing** (feature `gpui-fast`, `D340`): that engine has no
//! screen-capture API, and its `render_to_image` stays behind `test-support` because the vendored
//! patch covers the stock engine only. [`AVAILABLE`] takes the control away there.
//!
//! Nothing crosses the bus. The pixels land in `open_untitled_image`, the tab the clipboard
//! already shares, and are saved by the untitled path that exists.

// A build on GPUI Fast keeps the decoders below and has no caller for them.
#![cfg_attr(feature = "gpui-fast", allow(dead_code))]

#[cfg(not(feature = "gpui-fast"))]
use std::rc::Rc;
use web_time::Instant;

use image::RgbaImage;

use super::*;

/// Whether the engine of this build can render a window to a picture. The test platform of GPUI Fast
/// can, and its release build cannot.
pub(crate) const AVAILABLE: bool =
    cfg!(any(not(feature = "gpui-fast"), feature = "gpui-fast-test"));

/// How long a webview snapshot may take before the capture gives up on composing it and asks the
/// operating system for the window instead.
const SNAPSHOT_WAIT: Duration = Duration::from_secs(3);

/// What a capture hands back: the PNG, or `None` for one that could not happen.
type Then = fn(&mut AppState, Option<Vec<u8>>, &mut Context<AppState>);

impl AppState {
    /// Whether the capture control is offered in this window: the engine and the setting. Off removes the
    /// button, the tooltip and the keystroke together — the handler below is a no-op where this
    /// is false. The render route needs nothing of the platform, so nothing else is asked.
    pub fn capture_offered(&self, _cx: &App) -> bool {
        AVAILABLE && !crate::IN_PAGE && self.workbench.settings.ui.capture_enabled
    }

    /// Photograph this window into a dirty untitled tab.
    ///
    /// The capture runs off the frame: one display frame is streamed, cropped to the
    /// window, and opened as `capture-{n}.png`. A window with nothing on its display is
    /// refused rather than saved as whatever the compositor had.
    pub fn capture_window(
        &mut self,
        _: &CaptureWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.capture_offered(cx) || self.project(cx).is_none() {
            return;
        }
        self.shoot_window(window, cx, |this, png, cx| {
            if let Some(png) = png {
                this.open_untitled_image(png, cx);
            }
        });
    }

    /// Photograph this window and hand the picture to `then`, on the window's own thread.
    ///
    /// `None` is a capture that could not happen — the setting is off, or neither route
    /// produced a picture. `then` is called either way and exactly once, because a caller that
    /// raises something over the picture (the feedback modal) has to be raised whether the
    /// picture arrived or not.
    ///
    /// A plain function pointer rather than a closure: nothing a caller would capture survives
    /// the await, and the window it would name is `this`.
    pub fn shoot_window(&mut self, window: &mut Window, cx: &mut Context<Self>, then: Then) {
        if !self.capture_offered(cx) {
            then(self, None, cx);
            return;
        }
        let pages = ui::web_view::shown_in(window, cx);
        if !pages.is_empty() && !ui::web_view::SCREENSHOT {
            // A webview this platform cannot snapshot: the render would have a hole there.
            self.shoot_display(window, cx, then);
            return;
        }
        let mut base = match scene(window) {
            Ok(base) => base,
            Err(error) => {
                tracing::warn!("window render failed: {error}");
                self.shoot_display(window, cx, then);
                return;
            }
        };
        flatten(&mut base, theme::app_bg());
        if pages.is_empty() {
            then(self, encode_png(&base), cx);
            return;
        }
        let mut waits = Vec::new();
        for (key, bounds) in pages {
            match ui::web_view::snapshot(&key, cx) {
                Ok(rx) => waits.push((rx, bounds)),
                Err(error) => {
                    tracing::warn!("web view snapshot failed: {error}");
                    self.shoot_display(window, cx, then);
                    return;
                }
            }
        }
        let scale = window.scale_factor();
        cx.spawn_in(window, async move |this, cx| {
            let deadline = Instant::now() + SNAPSHOT_WAIT;
            let mut complete = true;
            for (rx, bounds) in waits {
                // Polled rather than awaited, so a snapshot WebKit never answers ends at the
                // deadline instead of holding the capture (and the feedback modal) forever.
                let page = loop {
                    match rx.try_recv() {
                        Ok(page) => break page,
                        Err(flume::TryRecvError::Disconnected) => break None,
                        Err(flume::TryRecvError::Empty) if Instant::now() >= deadline => {
                            break None;
                        }
                        Err(flume::TryRecvError::Empty) => {
                            cx.background_executor()
                                .timer(Duration::from_millis(20))
                                .await;
                        }
                    }
                };
                match page {
                    Some(page) => paste(&mut base, &page, bounds, scale),
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if complete {
                    then(this, encode_png(&base), cx);
                } else {
                    tracing::warn!("web view snapshot failed: no picture within the wait");
                    this.shoot_display(window, cx, then);
                }
            });
        })
        .detach();
    }

    /// The operating system's route: one frame of the window's display, cropped to the window.
    /// The fallback for [`Self::shoot_window`]; `then` is called exactly once, like there.
    #[cfg(not(feature = "gpui-fast"))]
    fn shoot_display(&mut self, window: &mut Window, cx: &mut Context<Self>, then: Then) {
        if !cx.is_screen_capture_supported() {
            tracing::warn!("window capture failed: the platform offers no screen capture");
            then(self, None, cx);
            return;
        }
        let bounds = window.bounds();
        let scale = window.scale_factor();
        let display = window
            .display(cx)
            .map(|display| (display.id(), display.bounds()));
        let sources = cx.screen_capture_sources();
        let exec = cx.foreground_executor().clone();
        cx.spawn(async move |this, cx| {
            // The receiver's type is the platform's to name, so the awaiting stays here
            // where it is inferred rather than in a helper that would have to spell it.
            let sources = match sources.await {
                Ok(Ok(sources)) => Some(sources),
                Ok(Err(error)) => {
                    tracing::warn!("window capture failed: {error:#}");
                    None
                }
                Err(_) => None,
            };
            let png = match sources {
                Some(sources) => {
                    match decode_window_png(&sources, bounds, scale, display, &exec).await {
                        Ok(png) => Some(png),
                        Err(error) => {
                            tracing::warn!("window capture failed: {error}");
                            None
                        }
                    }
                }
                None => None,
            };
            let _ = this.update(cx, |this, cx| then(this, png, cx));
        })
        .detach();
    }

    /// GPUI Fast has no route to the display.
    #[cfg(feature = "gpui-fast")]
    fn shoot_display(&mut self, _window: &mut Window, cx: &mut Context<Self>, then: Then) {
        tracing::warn!("window capture failed: GPUI Fast offers no screen capture");
        then(self, None, cx);
    }
}

/// The last frame of the window, rendered again off the screen at device pixels. It is
/// premultiplied, and a webview is a hole in it.
#[cfg(any(not(feature = "gpui-fast"), feature = "gpui-fast-test"))]
pub(super) fn scene(window: &Window) -> Result<RgbaImage, String> {
    match window.render_to_image() {
        Ok(base) if base.width() > 0 && base.height() > 0 => Ok(base),
        Ok(_) => Err("the window has not been painted".into()),
        Err(error) => Err(format!("{error:#}")),
    }
}

#[cfg(all(feature = "gpui-fast", not(feature = "gpui-fast-test")))]
pub(super) fn scene(_window: &Window) -> Result<RgbaImage, String> {
    Err("GPUI Fast renders no window to a picture".into())
}

/// These parts of a [`scene`] in one picture, each where it stands, flattened onto `bg`. The
/// picture is the smallest box round them, and what lies between them is plain `bg`. `None` when no
/// part is in the frame.
pub(super) fn cut_out(
    scene: &RgbaImage,
    parts: &[gpui::Bounds<gpui::Pixels>],
    scale: f32,
    bg: gpui::Rgba,
) -> Option<RgbaImage> {
    let at = |v: gpui::Pixels, most: u32| ((f32::from(v) * scale).round().max(0.) as u32).min(most);
    let parts: Vec<_> = parts
        .iter()
        .map(|part| {
            let (x, y) = (
                at(part.left(), scene.width()),
                at(part.top(), scene.height()),
            );
            let right = at(part.right(), scene.width());
            let bottom = at(part.bottom(), scene.height());
            (x, y, right, bottom)
        })
        .filter(|(x, y, right, bottom)| right > x && bottom > y)
        .collect();
    let left = parts.iter().map(|p| p.0).min()?;
    let top = parts.iter().map(|p| p.1).min()?;
    let (right, bottom) = (
        parts.iter().map(|p| p.2).max()?,
        parts.iter().map(|p| p.3).max()?,
    );
    let mut out = RgbaImage::new(right - left, bottom - top);
    for (x, y, right, bottom) in parts {
        let part = image::imageops::crop_imm(scene, x, y, right - x, bottom - y).to_image();
        image::imageops::replace(&mut out, &part, (x - left).into(), (y - top).into());
    }
    flatten(&mut out, bg);
    Some(out)
}

/// The picture with no side longer than `most` pixels.
pub(super) fn shrink(img: RgbaImage, most: u32) -> RgbaImage {
    let longest = img.width().max(img.height());
    if longest <= most {
        return img;
    }
    let side = |n: u32| ((n as f32 * most as f32 / longest as f32).round() as u32).max(1);
    let (w, h) = (side(img.width()), side(img.height()));
    image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle)
}

/// Flatten a premultiplied read-back onto `bg`: a translucent or blurred window background has
/// alpha below 255 there, and a PNG of it would show whatever the viewer puts behind.
fn flatten(img: &mut RgbaImage, bg: gpui::Rgba) {
    let bg = [bg.r, bg.g, bg.b].map(|c| (c.clamp(0., 1.) * 255.).round() as u16);
    for px in img.pixels_mut() {
        let rest = 255 - px[3] as u16;
        if rest == 0 {
            continue;
        }
        for (c, bg) in px.0.iter_mut().zip(bg) {
            *c = (*c as u16 + bg * rest / 255).min(255) as u8;
        }
        px[3] = 255;
    }
}

/// Paste a webview's snapshot over its rectangle: logical `bounds` scaled to device pixels, the
/// snapshot resized to fit them, anything past the frame's edge clipped.
fn paste(base: &mut RgbaImage, page: &RgbaImage, bounds: gpui::Bounds<gpui::Pixels>, scale: f32) {
    let at = |v: gpui::Pixels| (f32::from(v) * scale).round().max(0.) as u32;
    let (x, y) = (at(bounds.origin.x), at(bounds.origin.y));
    let (w, h) = (at(bounds.size.width), at(bounds.size.height));
    if w == 0 || h == 0 || page.width() == 0 || page.height() == 0 {
        return;
    }
    let fitted;
    let page = if page.dimensions() == (w, h) {
        page
    } else {
        fitted = image::imageops::resize(page, w, h, image::imageops::FilterType::Triangle);
        &fitted
    };
    image::imageops::overlay(base, page, x as i64, y as i64);
}

/// The whole picture as PNG. `None` is an encode that failed.
pub(super) fn encode_png(img: &RgbaImage) -> Option<Vec<u8>> {
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|error| tracing::warn!("window capture failed: {error}"))
        .ok()?;
    Some(png)
}

/// The platform half: first frame off the window's display, cropped and encoded.
#[cfg(not(feature = "gpui-fast"))]
async fn decode_window_png(
    sources: &[Rc<dyn gpui::ScreenCaptureSource>],
    bounds: gpui::Bounds<gpui::Pixels>,
    scale: f32,
    display: Option<(gpui::DisplayId, gpui::Bounds<gpui::Pixels>)>,
    exec: &gpui::ForegroundExecutor,
) -> anyhow::Result<Vec<u8>> {
    let source = pick_display(sources, display.map(|(id, _)| id))
        .ok_or_else(|| anyhow::anyhow!("the platform offered no display to capture"))?;
    let (frame_tx, frame_rx) = flume::bounded(1);
    let stream = match source
        .stream(
            exec,
            Box::new(move |frame| {
                // Converted here, on the capturer's own thread: a macOS frame is a
                // `CVImageBuffer`, which is not `Send`, and RGBA bytes are.
                frame_tx.send(frame_rgba(&frame.0)).ok();
            }),
        )
        .await
    {
        Ok(Ok(stream)) => stream,
        Ok(Err(error)) => return Err(anyhow::anyhow!("capture stream failed: {error:#}")),
        Err(_) => return Err(anyhow::anyhow!("capture stream never started")),
    };
    // The first frame ends the stream: a screenshot is start, take one, stop. Dropping
    // the stream is what stops the capturer thread.
    let frame = frame_rx
        .recv_async()
        .await
        .map_err(|_| anyhow::anyhow!("capture ended before its first frame"))?;
    drop(stream);
    let (rgba, width, height) = frame
        .ok_or_else(|| anyhow::anyhow!("the platform sent a frame this build does not read"))?;
    let (x, y, w, h) = crop_rect(
        width,
        height,
        bounds,
        display.map(|(_, bounds)| bounds),
        scale,
    )
    .ok_or_else(|| anyhow::anyhow!("the window is nowhere on its display"))?;
    crop_png(&rgba, width, height, x, y, w, h)
        .ok_or_else(|| anyhow::anyhow!("the cropped frame did not encode"))
}

/// One platform frame as RGBA, or `None` for a frame this build does not read. The type
/// behind `ScreenCaptureFrame` is gpui-private, so each platform names its own — the same
/// crate versions gpui resolves, or these would be two types that never unify.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn frame_rgba(frame: &zed_scap::frame::Frame) -> Option<(Vec<u8>, u32, u32)> {
    scap_rgba(frame)
}

/// A page is offered no display, so no frame arrives.
#[cfg(target_family = "wasm")]
fn frame_rgba<T>(_: &T) -> Option<(Vec<u8>, u32, u32)> {
    None
}

/// A `CVImageBuffer` (a `CVPixelBuffer`, the same type) as RGBA. ScreenCaptureKit is
/// configured for `BGRA` by gpui, so that is the one format read; a planar or short buffer
/// is refused rather than read wrong.
#[cfg(target_os = "macos")]
fn frame_rgba(frame: &objc2_core_video::CVImageBuffer) -> Option<(Vec<u8>, u32, u32)> {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferIsPlanar,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
        kCVPixelFormatType_32BGRA,
    };

    if CVPixelBufferGetPixelFormatType(frame) != kCVPixelFormatType_32BGRA
        || CVPixelBufferIsPlanar(frame)
    {
        return None;
    }
    let (w, h) = (CVPixelBufferGetWidth(frame), CVPixelBufferGetHeight(frame));
    let stride = CVPixelBufferGetBytesPerRow(frame);
    if w == 0 || h == 0 || stride < w * 4 {
        return None;
    }
    let read_only = CVPixelBufferLockFlags::ReadOnly;
    if unsafe { CVPixelBufferLockBaseAddress(frame, read_only) } != 0 {
        return None;
    }
    let base = CVPixelBufferGetBaseAddress(frame) as *const u8;
    let rgba = (!base.is_null()).then(|| {
        // Held only until the copy below is done, and unlocked immediately after.
        let bytes = unsafe { std::slice::from_raw_parts(base, stride * h) };
        packed_rgba_rows(bytes, stride, w as u32, h as u32, [2, 1, 0], Some(3))
    });
    unsafe { CVPixelBufferUnlockBaseAddress(frame, read_only) };
    rgba?.map(|rgba| (rgba, w as u32, h as u32))
}

/// The window's display, by id — or the first source where the window names no display.
/// A source id that matches nothing still captures: the crop clamps to the frame, so a
/// wrong display reads as a cropped picture rather than a failure.
#[cfg(not(feature = "gpui-fast"))]
fn pick_display(
    sources: &[Rc<dyn gpui::ScreenCaptureSource>],
    display: Option<gpui::DisplayId>,
) -> Option<Rc<dyn gpui::ScreenCaptureSource>> {
    match display {
        Some(id) => sources
            .iter()
            .find(|source| source.metadata().is_ok_and(|meta| meta.id == u64::from(id)))
            .or_else(|| sources.first())
            .cloned(),
        None => sources.first().cloned(),
    }
}

/// The window's rectangle in frame pixels: global logical bounds, rebased onto the
/// display's origin and scaled to device pixels, clamped to the frame. `None` is a
/// window with nothing on the display — minimised, or dragged wholly off it — which is
/// refused rather than saved as whatever the compositor had.
fn crop_rect(
    frame_w: u32,
    frame_h: u32,
    window: gpui::Bounds<gpui::Pixels>,
    display: Option<gpui::Bounds<gpui::Pixels>>,
    scale: f32,
) -> Option<(u32, u32, u32, u32)> {
    let origin = display
        .map(|bounds| bounds.origin)
        .unwrap_or(gpui::point(gpui::px(0.), gpui::px(0.)));
    let x = ((f32::from(window.origin.x) - f32::from(origin.x)) * scale)
        .round()
        .max(0.) as u32;
    let y = ((f32::from(window.origin.y) - f32::from(origin.y)) * scale)
        .round()
        .max(0.) as u32;
    let w = (f32::from(window.size.width) * scale).round().max(0.) as u32;
    let h = (f32::from(window.size.height) * scale).round().max(0.) as u32;
    let x = x.min(frame_w);
    let y = y.min(frame_h);
    let (w, h) = (w.min(frame_w - x), h.min(frame_h - y));
    if w == 0 || h == 0 {
        None
    } else {
        Some((x, y, w, h))
    }
}

/// A `scap` frame as RGBA. YUV is what the capturer asks for, packed BGR variants what a
/// backend may send anyway; a short buffer in any of them is refused rather than read
/// past its end.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn scap_rgba(frame: &zed_scap::frame::Frame) -> Option<(Vec<u8>, u32, u32)> {
    use zed_scap::frame::Frame;
    match frame {
        Frame::YUVFrame(frame) => {
            let (w, h) = (frame.width.max(0) as u32, frame.height.max(0) as u32);
            if w == 0 || h == 0 {
                return None;
            }
            Some((
                nv12_to_rgba(
                    &frame.luminance_bytes,
                    frame.luminance_stride.max(0) as u32,
                    &frame.chrominance_bytes,
                    frame.chrominance_stride.max(0) as u32,
                    w,
                    h,
                )?,
                w,
                h,
            ))
        }
        Frame::RGB(frame) => packed_rgba(&frame.data, frame.width, frame.height, [0, 1, 2], None),
        Frame::RGBx(frame) => {
            packed_rgba(&frame.data, frame.width, frame.height, [0, 1, 2], Some(3))
        }
        Frame::XBGR(frame) => {
            packed_rgba(&frame.data, frame.width, frame.height, [3, 2, 1], Some(0))
        }
        Frame::BGRx(frame) => {
            packed_rgba(&frame.data, frame.width, frame.height, [2, 1, 0], Some(3))
        }
        Frame::BGR0(frame) => {
            packed_rgba(&frame.data, frame.width, frame.height, [2, 1, 0], Some(3))
        }
        // Already alpha-ordered bytes; the reorder below is the identity for it, kept so
        // every packed variant reads through one code path.
        Frame::BGRA(frame) => {
            packed_rgba(&frame.data, frame.width, frame.height, [2, 1, 0], Some(3))
        }
    }
}

/// One packed pixel in, one RGBA pixel out, over tightly packed rows. `order` names which
/// source byte feeds R, G, B; `alpha` which feeds A, or `None` for opaque.
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn packed_rgba(
    data: &[u8],
    width: i32,
    height: i32,
    order: [usize; 3],
    alpha: Option<usize>,
) -> Option<(Vec<u8>, u32, u32)> {
    let (w, h) = (width.max(0) as u32, height.max(0) as u32);
    let px = if alpha.is_some() { 4 } else { 3 };
    let rgba = packed_rgba_rows(data, w as usize * px, w, h, order, alpha)?;
    Some((rgba, w, h))
}

/// The same reorder, honouring a row stride — a padded row reads correctly, and a short
/// buffer is refused rather than read past its end.
#[cfg_attr(target_family = "wasm", expect(dead_code))]
fn packed_rgba_rows(
    data: &[u8],
    stride: usize,
    w: u32,
    h: u32,
    order: [usize; 3],
    alpha: Option<usize>,
) -> Option<Vec<u8>> {
    let px = if alpha.is_some() { 4 } else { 3 };
    let (cols, rows) = (w as usize, h as usize);
    if cols == 0 || rows == 0 || stride < cols * px || data.len() < stride * rows {
        return None;
    }
    let mut rgba = Vec::with_capacity(cols * rows * 4);
    for row in 0..rows {
        for col in 0..cols {
            let at = row * stride + col * px;
            let pixel = &data[at..at + px];
            rgba.extend_from_slice(&[
                pixel[order[0]],
                pixel[order[1]],
                pixel[order[2]],
                alpha.map(|a| pixel[a]).unwrap_or(0xFF),
            ]);
        }
    }
    Some(rgba)
}

#[cfg(any(test, target_os = "windows", target_os = "linux"))]
/// NV12 (one luma plane, one interleaved chroma plane at half resolution) to RGBA, by
/// BT.601. Strides are honoured, so padded rows read correctly.
fn nv12_to_rgba(
    y: &[u8],
    y_stride: u32,
    uv: &[u8],
    uv_stride: u32,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    if w == 0 || h == 0 || y_stride < w || uv_stride < w {
        return None;
    }
    let y_stride = y_stride as usize;
    let uv_stride = uv_stride as usize;
    let w = w as usize;
    let h = h as usize;
    if y.len() < y_stride * h || uv.len() < uv_stride * h.div_ceil(2) {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for row in 0..h {
        for col in 0..w {
            let luma = y[row * y_stride + col] as i32;
            let uv_at = (row / 2) * uv_stride + (col / 2) * 2;
            let u = uv[uv_at] as i32 - 128;
            let v = uv[uv_at + 1] as i32 - 128;
            // BT.601, integerised: r = y + 1.402v, g = y − 0.344u − 0.714v,
            // b = y + 1.772u.
            let c = luma - 16;
            let r = (298 * c + 409 * v + 128) >> 8;
            let g = (298 * c - 100 * u - 208 * v + 128) >> 8;
            let b = (298 * c + 516 * u + 128) >> 8;
            rgba.extend_from_slice(&[
                r.clamp(0, 255) as u8,
                g.clamp(0, 255) as u8,
                b.clamp(0, 255) as u8,
                0xFF,
            ]);
        }
    }
    Some(rgba)
}

/// The cropped rectangle, PNG-encoded. `None` is an encode that failed, not pixels
/// worth saving half of.
fn crop_png(
    rgba: &[u8],
    frame_w: u32,
    frame_h: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Option<Vec<u8>> {
    let frame = RgbaImage::from_raw(frame_w, frame_h, rgba.to_vec())?;
    if x + w > frame_w || y + h > frame_h || w == 0 || h == 0 {
        return None;
    }
    encode_png(&image::imageops::crop_imm(&frame, x, y, w, h).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window sits mid-display at 2x: its logical rect doubles into frame pixels.
    #[test]
    fn crop_scales_and_rebases() {
        let rect = crop_rect(
            3000,
            2000,
            gpui::Bounds {
                origin: gpui::point(gpui::px(100.), gpui::px(50.)),
                size: gpui::size(gpui::px(400.), gpui::px(300.)),
            },
            Some(gpui::Bounds {
                origin: gpui::point(gpui::px(0.), gpui::px(0.)),
                size: gpui::size(gpui::px(1500.), gpui::px(1000.)),
            }),
            2.0,
        );
        assert_eq!(rect, Some((200, 100, 800, 600)));
    }

    /// A window hanging off the display's edge is clamped to the frame, not refused.
    #[test]
    fn crop_clamps_to_the_frame() {
        let rect = crop_rect(
            800,
            600,
            gpui::Bounds {
                origin: gpui::point(gpui::px(700.), gpui::px(500.)),
                size: gpui::size(gpui::px(400.), gpui::px(300.)),
            },
            None,
            1.0,
        );
        assert_eq!(rect, Some((700, 500, 100, 100)));
    }

    /// A window wholly off the display has nothing on it: refused, not saved as black.
    #[test]
    fn crop_refuses_a_window_off_its_display() {
        let rect = crop_rect(
            800,
            600,
            gpui::Bounds {
                origin: gpui::point(gpui::px(900.), gpui::px(0.)),
                size: gpui::size(gpui::px(400.), gpui::px(300.)),
            },
            None,
            1.0,
        );
        assert_eq!(rect, None);
    }

    /// Flat grey in, flat grey out: luma 235 with neutral chroma is near-white.
    #[test]
    fn nv12_neutral_chroma_is_grey() {
        let (w, h) = (4, 2);
        let rgba = nv12_to_rgba(&[235; 8], 4, &[128; 8], 4, w, h).unwrap();
        assert_eq!(rgba.len(), 32);
        // 298 * (235 − 16) / 256 ≈ 255.
        assert!(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .all(|px| px[0] > 250 && px[3] == 0xFF)
        );
    }

    /// Short planes are refused rather than read past their end.
    #[test]
    fn nv12_refuses_short_planes() {
        assert_eq!(nv12_to_rgba(&[0; 4], 4, &[128; 8], 4, 4, 2), None);
    }

    /// A padded row reads by its stride, not by its width: the pad is never a pixel.
    #[test]
    fn packed_rows_honour_the_stride() {
        // Two 1-pixel BGRA rows in an 8-byte stride: four bytes of pixel, four of pad.
        let data = [10, 20, 30, 40, 0, 0, 0, 0, 50, 60, 70, 80, 0, 0, 0, 0];
        let rgba = packed_rgba_rows(&data, 8, 1, 2, [2, 1, 0], Some(3)).unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 40, 70, 60, 50, 80]);
    }

    /// A buffer shorter than its stride says so rather than reading past its end.
    #[test]
    fn packed_rows_refuse_a_short_buffer() {
        assert_eq!(packed_rgba_rows(&[0; 8], 8, 1, 2, [2, 1, 0], Some(3)), None);
        assert_eq!(packed_rgba_rows(&[0; 8], 2, 1, 2, [2, 1, 0], Some(3)), None);
    }

    /// A 1x1 crop encodes to a PNG that decodes back to the same pixel.
    #[test]
    fn crop_png_round_trips() {
        let png = crop_png(&[10, 20, 30, 255], 1, 1, 0, 0, 1, 1).unwrap();
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (1, 1));
        assert_eq!(back.into_raw(), vec![10, 20, 30, 255]);
    }

    /// Opaque pixels are untouched; a transparent one becomes the background; a half-covered
    /// premultiplied one gets the other half from the background.
    #[test]
    fn flatten_composes_premultiplied_over_the_background() {
        let mut img =
            RgbaImage::from_raw(3, 1, vec![10, 20, 30, 255, 0, 0, 0, 0, 100, 0, 0, 128]).unwrap();
        flatten(
            &mut img,
            gpui::Rgba {
                r: 1.,
                g: 1.,
                b: 1.,
                a: 1.,
            },
        );
        assert_eq!(
            img.into_raw(),
            vec![10, 20, 30, 255, 255, 255, 255, 255, 227, 127, 127, 255]
        );
    }

    /// A picture of two parts has nothing of what stands between them, and a part that leaves the
    /// frame ends at its edge.
    #[test]
    fn cut_out_holds_only_the_parts() {
        let mut scene = RgbaImage::from_pixel(20, 10, image::Rgba([200, 0, 0, 255]));
        for (x, _, px) in scene.enumerate_pixels_mut() {
            if !(6..14).contains(&x) {
                *px = image::Rgba([0, x as u8, 0, 255]);
            }
        }
        let part = |x: f32, y: f32, w: f32, h: f32| gpui::Bounds {
            origin: gpui::point(gpui::px(x), gpui::px(y)),
            size: gpui::size(gpui::px(w), gpui::px(h)),
        };
        let bg = gpui::Rgba {
            r: 0.,
            g: 0.,
            b: 1.,
            a: 1.,
        };
        // Logical pixels, at a scale of 2.
        let parts = [part(1., 1., 2., 3.), part(7., 0., 9., 2.)];
        let out = cut_out(&scene, &parts, 2.0, bg).unwrap();
        assert_eq!(out.dimensions(), (18, 8));
        assert_eq!(out.get_pixel(0, 2).0, [0, 2, 0, 255]);
        assert_eq!(out.get_pixel(17, 0).0, [0, 19, 0, 255]);
        // Between the parts, and beside the second one.
        assert_eq!(out.get_pixel(8, 2).0, [0, 0, 255, 255]);
        assert_eq!(out.get_pixel(17, 6).0, [0, 0, 255, 255]);
        assert!(out.pixels().all(|px| px.0[0] == 0), "the middle leaked");
        assert!(cut_out(&scene, &[part(30., 0., 5., 5.)], 2.0, bg).is_none());
        assert!(cut_out(&scene, &[], 2.0, bg).is_none());
    }

    #[test]
    fn shrink_keeps_the_shape() {
        let small = shrink(RgbaImage::new(400, 100), 200);
        assert_eq!(small.dimensions(), (200, 50));
        assert_eq!(shrink(RgbaImage::new(40, 10), 200).dimensions(), (40, 10));
    }

    /// A webview's rectangle at 2x lands at twice its logical origin, resized to fit.
    #[test]
    fn paste_scales_the_rectangle_and_clips() {
        let mut base = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]));
        let page = RgbaImage::from_pixel(1, 1, image::Rgba([9, 9, 9, 255]));
        let bounds = gpui::Bounds {
            origin: gpui::point(gpui::px(1.), gpui::px(1.)),
            size: gpui::size(gpui::px(2.), gpui::px(2.)),
        };
        paste(&mut base, &page, bounds, 2.0);
        assert_eq!(base.get_pixel(1, 1).0, [0, 0, 0, 255]);
        assert_eq!(base.get_pixel(2, 2).0, [9, 9, 9, 255]);
        assert_eq!(base.get_pixel(3, 3).0, [9, 9, 9, 255]);
    }
}
