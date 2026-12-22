//! A Mermaid fence in an agent's prose, drawn as a picture in the transcript.
//!
//! Only a **closed** fence is taken from the text view. An open one is still being written, so it
//! stays code. The picture is the one the document preview draws (`ui/viewer/diagram.rs`), out of
//! the same cache. A fence that has no picture yet, or that does not draw, stays code too: with a
//! word that it is being drawn, or with the reason.

use std::sync::OnceLock;

use gpui::{
    AnyElement, InteractiveElement, IntoElement, ParentElement, Pixels, Styled, div, img, px,
};
use gpui_component::text::{MarkdownExtensions, MarkdownNode};

use crate::app::{AppState, DiagramEntry};
use crate::state::diagrams::Keyed;
use crate::state::figures::{fit, mermaid_source};
use crate::state::zoom::ImageZoom;
use crate::theme;
use crate::ui::kit::mono;
use crate::ui::viewer::{diagram, zoom_modal};

/// The name of the block a closed fence becomes.
const FENCE: &str = "transcript-mermaid";

/// The hover group that shows a picture's zoom button. A button that always shows covers a node.
const HOVER: &str = "transcript-fence";

/// The extension set of an agent's body. Built once, because the text view parses again when the
/// set's revision moves.
pub(super) fn extensions() -> &'static MarkdownExtensions {
    static EXTENSIONS: OnceLock<MarkdownExtensions> = OnceLock::new();
    EXTENSIONS.get_or_init(|| {
        MarkdownExtensions::default()
            .block_parser(|node, cx| {
                let source = mermaid_source(node, cx.node_source(node)?)?.to_string();
                Some(MarkdownNode::new(FENCE, source.clone()).text(source))
            })
            .block_renderer(FENCE, |node, _, _| match node.data::<String>() {
                Some(source) => drawn(source),
                None => div().into_any_element(),
            })
    })
}

/// What the row of a body with fences is as tall as, beyond its prose: the state of each picture.
/// It asks for no picture, because most rows of a long transcript are not on screen.
pub(super) fn shape(app: &AppState, sources: &[Keyed], width: f32) -> (Vec<(u8, u32)>, Pixels) {
    let mut taller = 0.0;
    let mut fitted = |size| {
        let height = fit(size, width).height;
        taller += height;
        height.to_bits()
    };
    let states = sources
        .iter()
        .map(|source| match app.diagram_peek_of(source) {
            // The picture left the memory, and it comes back when the row is on screen.
            None if let Some(size) = source.size.get() => (3, fitted(size)),
            None | Some(DiagramEntry::Pending) => (0, 0),
            Some(DiagramEntry::Failed(reason)) => (1, reason.len() as u32),
            Some(DiagramEntry::Ready(picture)) => {
                let size = (picture.width, picture.height);
                source.size.set(Some(size));
                (2, fitted(size))
            }
        })
        .collect();
    (states, px(taller))
}

/// Hand the pictures of `sources` to the renderer, which cannot reach the window's cache. A picture
/// that nothing has drawn yet is asked for.
pub(super) fn publish(app: &AppState, sources: &[Keyed]) {
    for source in sources {
        diagram::publish_keyed(app, source);
    }
}

fn drawn(source: &str) -> AnyElement {
    let width = diagram::current_measure().unwrap_or(f32::MAX);
    match diagram::resolved(source) {
        Some(DiagramEntry::Ready(picture)) => {
            let fit = fit((picture.width, picture.height), width);
            let target = ImageZoom::diagram(source, &picture);
            let image = img(gpui::ImageSource::Image(picture.image))
                .flex_none()
                .w(px(fit.width))
                .h(px(fit.height));
            div()
                .w_full()
                .flex()
                .py_1()
                .child(
                    div()
                        .group(HOVER)
                        .relative()
                        .flex_none()
                        .child(image)
                        .child(
                            div()
                                .absolute()
                                .top_1()
                                .right_1()
                                .rounded_md()
                                .bg(theme::surface())
                                .invisible()
                                .group_hover(HOVER, |this| this.visible())
                                .child(zoom_modal::zoom_button(
                                    gpui::ElementId::Name(format!("fence-zoom-{source}").into()),
                                    target,
                                )),
                        ),
                )
                .into_any_element()
        }
        Some(DiagramEntry::Failed(reason)) => {
            code(source, Some((format!("Not drawn: {reason}"), true)))
        }
        Some(DiagramEntry::Pending) | None => {
            code(source, Some(("Drawing\u{2026}".to_string(), false)))
        }
    }
}

/// A source as the transcript's own code block looks, with a line over it.
pub(super) fn code(source: &str, line: Option<(String, bool)>) -> AnyElement {
    let size = theme::font(theme::Family::Conversation, theme::Role::Label);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(theme::app_bg())
        .children(line.map(|(line, fault)| {
            mono(
                line,
                match fault {
                    true => theme::danger(),
                    false => theme::text_faint(),
                },
            )
            .text_size(size)
        }))
        .child(mono(source.to_string(), theme::text_muted()).text_size(size))
        .into_any_element()
}
