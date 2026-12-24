//! `Text`: a run of prose, a heading, or a value in the fixed-width font.

use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Styled, div};

use crate::state::a2ui::{Dynamic, Scope};
use crate::theme::{self, Family, Role};
use crate::ui::eid2;

use super::tone::tone;
use super::{Ctx, display};

pub(super) fn draw(
    ctx: &Ctx,
    id: &str,
    text: Option<&Dynamic>,
    variant: Option<&str>,
    tint: Option<&Dynamic>,
    scope: Scope<'_>,
) -> AnyElement {
    let body = display(ctx, text, scope);
    let variant = variant.unwrap_or("body");
    let named = display(ctx, tint, scope);

    let mut run = div().min_w(gpui::px(0.));
    run = match variant {
        "h1" => run
            .text_size(theme::font_display())
            .font_weight(FontWeight::SEMIBOLD),
        "h2" => run
            .text_size(theme::font(Family::Content, Role::Title))
            .font_weight(FontWeight::SEMIBOLD),
        "h3" | "h4" | "h5" => run
            .text_size(theme::font(Family::Chrome, Role::Title))
            .font_weight(FontWeight::SEMIBOLD),
        "caption" => run.text_size(theme::font(Family::Chrome, Role::Meta)),
        "mono" => run
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Chrome, Role::Label)),
        "strong" => run
            .text_size(theme::font(Family::Chrome, Role::Body))
            .font_weight(FontWeight::SEMIBOLD),
        _ => run.text_size(theme::font(Family::Chrome, Role::Body)),
    };
    let run = run.text_color(match (named.is_empty(), variant) {
        (true, "caption") => theme::text_muted(),
        _ => tone(&named).ink,
    });

    // The catalog says `Text` is a Markdown subset, and a heading drawn as its own hash is the
    // reason to honour that. Only the variants that hold prose do: an identifier in `mono` keeps
    // its underscores. A run with no markup in it skips the block layout.
    let prose = matches!(variant, "body" | "caption");
    match prose && markup(&body) && !(ctx.still && loads(&body)) {
        true => run.child(
            gpui_component::text::TextView::markdown(eid2("a2ui-md", id, scope.key()), body)
                .on_link_click({
                    let on_link = ctx.hooks.on_link.clone();
                    move |target, event, window, cx| on_link(target, event, window, cx)
                }),
        ),
        false => run
            .when(variant != "body" && variant != "caption", |this| {
                this.truncate()
            })
            .child(body),
    }
    .into_any_element()
}

/// Whether a run of text carries any of the markup `Text`'s Markdown subset would render.
fn markup(text: &str) -> bool {
    text.contains(['*', '_', '`', '[', '#'])
}

/// Whether the Markdown view would load something for this text, or read it as HTML.
fn loads(text: &str) -> bool {
    use markdown::mdast::Node;
    fn any(node: &Node) -> bool {
        matches!(
            node,
            Node::Image(_) | Node::ImageReference(_) | Node::Html(_)
        ) || node.children().into_iter().flatten().any(any)
    }
    markdown::to_mdast(text, &markdown::ParseOptions::gfm()).map_or(true, |tree| any(&tree))
}
