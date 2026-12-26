//! The preview panel (`PanelKind::StorePreview`): the object selected in a listing, one panel for
//! the window, reused.
//!
//! From the top: the object's name with Open and Download, the facts `StoreStat` answered (size,
//! modified, content type, ETag, the driver's own pairs), then the body: the first bytes of a text
//! object, a small image, or a note that the object shows metadata only.
//!
//! This file draws. Every gesture is a method of [`AppState`] in `app/store.rs`.

use gpui::{
    AnyElement, App, Context, ImageSource, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, img, px, relative,
};
use gpui_component::IconName;

use crate::app::AppState;
use crate::state::settings::Status;
use crate::state::store::{
    PreviewBody, PreviewKind, StorePreview, human_size, human_time, prefix_name,
    store_preview_from_key,
};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::settings::status_line;
use crate::ui::kit::{elided_with, ghost_button, loading};
use crate::ui::viewer::note;

/// The tab: "Preview", and the object's key as the tooltip.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let obj = app
        .store(cx)
        .and_then(|store| store.preview_of(key))
        .map(|preview| preview.obj.clone())
        .or_else(|| store_preview_from_key(key).map(|(_, _, obj)| obj));
    TabInfo {
        label: "Preview".into(),
        tooltip: obj.map(Into::into),
        ..TabInfo::default()
    }
}

/// The panel body.
pub fn render(app: &AppState, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let Some(preview) = app.store(cx).and_then(|store| store.preview_of(key)) else {
        return note("No object selected", theme::text_faint());
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .min_w(px(0.))
        .child(head_row(preview, key, cx))
        .child(facts(preview))
        .child(body(preview))
        .into_any_element()
}

/// The object's name, then Open and Download.
fn head_row(preview: &StorePreview, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let font = theme::font(Family::Content, Role::Dense);
    let k = key.to_string();
    let open = ghost_button(
        "store-preview-open",
        Some(IconName::File),
        "Open",
        cx.listener(move |this, _, _, cx| this.store_open_selected(&k, cx)),
    );
    let k = key.to_string();
    let download = ghost_button(
        "store-preview-download",
        Some(IconName::ArrowDown),
        "Download",
        cx.listener(move |this, _, window, cx| this.store_download(&k, window, cx)),
    );
    div()
        .h(px(34.))
        .px_3()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .border_b_1()
        .border_color(theme::border())
        .child(div().flex_1().min_w(px(0.)).child(elided_with(
            "store-preview-name",
            prefix_name(&preview.obj).to_string(),
            format!("{}/{}", preview.root, preview.obj),
            theme::text(),
            font,
        )))
        .child(open)
        .child(download)
        .into_any_element()
}

/// The facts, one per line, or the reason they did not come.
fn facts(preview: &StorePreview) -> AnyElement {
    let meta_font = theme::font(Family::Chrome, Role::Meta);
    let frame = div()
        .px_3()
        .py_1p5()
        .flex()
        .flex_col()
        .flex_none()
        .gap_0p5()
        .border_b_1()
        .border_color(theme::border());
    let meta = match &preview.meta {
        None => {
            return frame
                .child(loading("store-preview-facts", Some("Reading\u{2026}")))
                .into_any_element();
        }
        Some(Err(failure)) => {
            return frame
                .child(status_line(Status::Error, &failure.message))
                .into_any_element();
        }
        Some(Ok(meta)) => meta,
    };
    let mut pairs = vec![("Size".to_string(), human_size(meta.size))];
    if let Some(at) = meta.modified {
        pairs.push(("Modified".to_string(), human_time(at)));
    }
    if let Some(kind) = &meta.content_type {
        pairs.push(("Content type".to_string(), kind.clone()));
    }
    if let Some(etag) = &meta.etag {
        pairs.push(("ETag".to_string(), etag.clone()));
    }
    pairs.extend(meta.extra.iter().cloned());
    let mut frame = frame;
    for (label, value) in pairs {
        frame = frame.child(
            div()
                .flex()
                .gap_2()
                .text_size(meta_font)
                .child(
                    div()
                        .w(px(110.))
                        .flex_none()
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .text_color(theme::text())
                        .child(value),
                ),
        );
    }
    frame.into_any_element()
}

/// The first bytes, the image, or why there is nothing to show.
fn body(preview: &StorePreview) -> AnyElement {
    let faint = theme::text_faint();
    match &preview.body {
        PreviewBody::None if preview.meta.as_ref().is_some_and(|m| m.is_ok()) => {
            let text = match preview.kind() {
                PreviewKind::Image(_) => "Image too large to preview.",
                _ => "No preview for this type. Use Open or Download.",
            };
            note(text, faint)
        }
        PreviewBody::None => div().flex_1().into_any_element(),
        PreviewBody::Loading => div()
            .p_3()
            .child(loading("store-preview-body", Some("Loading\u{2026}")))
            .into_any_element(),
        PreviewBody::Binary => note("Binary content. Use Open or Download.", faint),
        PreviewBody::Failed(failure) => div()
            .p_3()
            .child(status_line(Status::Error, &failure.message))
            .into_any_element(),
        PreviewBody::Image(image) => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .p_2()
            .bg(theme::app_bg())
            .child(
                img(ImageSource::Image(image.clone()))
                    .max_w(relative(1.))
                    .max_h(relative(1.)),
            )
            .into_any_element(),
        PreviewBody::Text { text, truncated } => {
            let mut scroll = div()
                .id("store-preview-text")
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .px_3()
                .py_2()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Content, Role::Dense))
                .text_color(theme::text())
                .child(text.clone());
            if *truncated {
                scroll = scroll.child(
                    div()
                        .pt_2()
                        .text_size(theme::font(Family::Chrome, Role::Meta))
                        .text_color(faint)
                        .child("Only the first part is shown. Use Open for the whole file."),
                );
            }
            crate::ui::kit::scroll_area(scroll).into_any_element()
        }
    }
}
