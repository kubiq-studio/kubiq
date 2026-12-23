//! A text that came from a project provider: a description or a comment.
//!
//! **Other people wrote it, so it is only drawn.** Nothing in it runs. A picture in it is not
//! loaded, because the request alone tells its server who reads the text and when: the
//! application's HTTP client answers the help bundle and nothing else (`app::help_images`). A link opens
//! only when it is a web page, and never one of Kubiq's own addresses.

use gpui::{
    AnyElement, ElementId, Entity, IntoElement, ParentElement, SharedString, Styled, div, px,
};
use gpui_component::text::TextView;
use kubiq_proto::providers::BodyFormat;

use super::parts::faint;
use crate::app::AppState;
use crate::theme::{self, Family, Role};

pub fn body(
    id: impl Into<ElementId>,
    text: &str,
    format: BodyFormat,
    view: &Entity<AppState>,
) -> AnyElement {
    let source = SharedString::from(text.to_string());
    let drawn = match format {
        BodyFormat::Markdown => TextView::markdown(id, source),
        BodyFormat::Html => TextView::html(id, source),
    };
    let app = view.clone();
    let lower = text.to_ascii_lowercase();
    let pictures = lower.contains("<img") || lower.contains("![");
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap_1()
        .child(
            drawn
                .on_link_click(move |target, _, _, cx| {
                    app.update(cx, |this, cx| this.open_provider_link(target, cx));
                })
                .text_size(theme::font(Family::Chrome, Role::Body)),
        )
        .children(
            pictures.then(|| {
                faint("Pictures are not loaded here. The globe opens the text with them.")
            }),
        )
        .into_any_element()
}
