//! A cell's output, drawn: selectable, copyable text with a zoom button, and images decoded once.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Global, ImageFormat, InteractiveElement as _, IntoElement, MouseButton,
    ObjectFit, ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    div, img, px,
};
use gpui_component::IconName;
use gpui_component::text::{TextView, TextViewStyle};

use crate::theme::{self, Family, Role};
use crate::ui::kit;

/// Lines of a text output drawn inline; the rest is behind the zoom. The *Cells* preference
/// (`CellsSettings::output_lines`), set by the viewer that draws ([`set_inline_lines`]).
static INLINE_LINES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(400);

pub fn set_inline_lines(lines: usize) {
    INLINE_LINES.store(lines.max(10), std::sync::atomic::Ordering::Relaxed);
}

pub fn inline_lines() -> usize {
    INLINE_LINES.load(std::sync::atomic::Ordering::Relaxed)
}

/// Images decoded from base64, by the hash of the text, so a frame decodes nothing. The hash of a
/// large image is itself work, so a frame finds it by [`Place`]: the text is hashed once for each
/// place it stands at.
#[derive(Default)]
struct Images {
    decoded: HashMap<u64, Option<Arc<gpui::Image>>>,
    places: HashMap<Place, u64>,
}

/// Where a text stands and a few of its bytes, read in constant time. The bytes tell two texts of
/// one length apart when the second took the first one's memory.
type Place = (usize, usize, u64);

fn place(s: &str) -> Place {
    let bytes = s.as_bytes();
    let mut h = DefaultHasher::new();
    let step = (bytes.len() / 32).max(1);
    for at in (0..bytes.len()).step_by(step) {
        bytes[at..(at + 8).min(bytes.len())].hash(&mut h);
    }
    (bytes.as_ptr() as usize, bytes.len(), h.finish())
}

impl Global for Images {}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// The image a base64 payload decodes to, cached.
pub fn image(cx: &mut App, mime: &str, base64: &str) -> Option<Arc<gpui::Image>> {
    let cache = cx.default_global::<Images>();
    if cache.places.len() > 4096 {
        cache.places.clear();
    }
    let key = *cache
        .places
        .entry(place(base64))
        .or_insert_with(|| hash(base64));
    if let Some(found) = cache.decoded.get(&key) {
        return found.clone();
    }
    let format = match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        "image/svg+xml" => ImageFormat::Svg,
        _ => return None,
    };
    let bytes = if mime == "image/svg+xml" {
        Some(base64.as_bytes().to_vec())
    } else {
        kubiq_notebook::output::base64_decode(base64)
    };
    let decoded = bytes.map(|b| Arc::new(gpui::Image::from_bytes(format, b)));
    if cache.decoded.len() > 512 {
        cache.decoded.clear();
    }
    cache.decoded.insert(key, decoded.clone());
    decoded
}

/// The name the highlighter knows a language by: what a fence and the zoom dialog take.
#[cfg(not(target_family = "wasm"))]
pub fn language_name(language: crate::state::editor::FileLanguage) -> &'static str {
    crate::ui::editor::highlighter_language(language).name()
}

/// A browser build has no grammar: every language is plain text.
#[cfg(target_family = "wasm")]
pub fn language_name(_: crate::state::editor::FileLanguage) -> &'static str {
    "text"
}

/// A fence that the text itself does not close.
fn fenced(text: &str, language: &str) -> String {
    let mut fence = "```".to_string();
    while text.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}{language}\n{text}\n{fence}")
}

/// The zoom button, top right of a block, shown on hover.
fn zoom_button(
    id: String,
    title: String,
    facts: String,
    text: String,
    language: Option<&'static str>,
) -> AnyElement {
    kit::icon_button_if(
        gpui::ElementId::Name(format!("{id}-zoom").into()),
        IconName::Maximize,
        "Zoom (F)",
        true,
        move |_, _, cx| {
            super::zoom::open_text(cx, title.clone(), facts.clone(), text.clone(), language);
        },
    )
    .absolute()
    .top_1()
    .right_1()
    .size(px(22.))
    .bg(theme::surface_raised())
    .border_1()
    .border_color(theme::border())
    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    .into_any_element()
}

/// Terminal text (already cleaned), selectable and copyable, with its zoom. `tone` colours it
/// (`theme::warning()` for stderr, `theme::danger()` for a traceback).
pub fn text_block(
    id: String,
    title: String,
    facts: String,
    text: String,
    tone: gpui::Rgba,
) -> AnyElement {
    let text = text.trim_end_matches('\n').to_string();
    text_block_marked(id, title, facts, text, tone, true, None)
}

/// What a text block highlights while a find is open: every match of `query` under `options`, and
/// which of them (counted from the block's first line) is the current one.
#[derive(Clone)]
pub struct Marks {
    pub query: String,
    pub options: kubiq_md::FindOptions,
    pub current: Option<usize>,
}

impl Marks {
    /// The matches in `text`.
    pub fn count(&self, text: &str) -> usize {
        kubiq_md::matches_in(text, &self.query, self.options).len()
    }

    /// These marks for a part of the block whose first match is match `before` of the block.
    fn shifted(&self, before: usize) -> Marks {
        Marks {
            current: self.current.and_then(|c| c.checked_sub(before)),
            ..self.clone()
        }
    }

    /// `text` drawn as a tight code block with the matches painted, the current one in its own
    /// colour. Plain styled text, not the selectable text view: the component's text view takes
    /// no highlights from outside, so a block with hits gives up selection while the find is open.
    fn painted(&self, text: &str, tight: bool) -> AnyElement {
        let hit: gpui::Hsla = theme::markdown().search_match.into();
        let now: gpui::Hsla = theme::markdown().search_match_current.into();
        let highlights: Vec<(Range<usize>, gpui::HighlightStyle)> =
            kubiq_md::matches_in(text, &self.query, self.options)
                .into_iter()
                .enumerate()
                .map(|(n, range)| {
                    let style = gpui::HighlightStyle {
                        background_color: Some(if Some(n) == self.current { now } else { hit }),
                        ..Default::default()
                    };
                    (range, style)
                })
                .collect();
        div()
            .w_full()
            .px(gpui::rems(0.5))
            .pr(gpui::rems(1.75))
            .py(gpui::rems(if tight { 0.375 } else { 0.75 }))
            .bg(theme::markdown().code_bg)
            .overflow_hidden()
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, Role::Body))
            .line_height(gpui::relative(theme::MD_CODE_LINE_HEIGHT))
            .whitespace_nowrap()
            .child(gpui::StyledText::new(text.to_string()).with_highlights(highlights))
            .into_any_element()
    }
}

/// A text block with the find's matches highlighted when `marks` is given. `tight` asks for half
/// the code block's vertical padding and room on the right for the zoom button.
pub fn text_block_marked(
    id: String,
    title: String,
    facts: String,
    text: String,
    tone: gpui::Rgba,
    tight: bool,
    marks: Option<&Marks>,
) -> AnyElement {
    block(id, title, facts, text, tone, tight, None, marks)
}

/// A `tight` text block highlighted as `language` ([`language_name`]): a cell's source.
pub fn code_block(
    id: String,
    title: String,
    facts: String,
    text: String,
    language: &'static str,
    marks: Option<&Marks>,
) -> AnyElement {
    let tone = theme::text();
    block(id, title, facts, text, tone, true, Some(language), marks)
}

/// The first `cap` lines of a longer text and how many lines follow. A frame asks this of each
/// text it draws, so it looks at a text that fits only up to its end, and counts once in a longer
/// one.
fn cut(text: &str, cap: usize) -> Option<(&str, usize)> {
    let at = text.match_indices('\n').nth(cap.checked_sub(1)?)?.0;
    let more = text[at + 1..].lines().count();
    (more > 0).then(|| (&text[..at], more))
}

#[allow(clippy::too_many_arguments)]
fn block(
    id: String,
    title: String,
    facts: String,
    text: String,
    tone: gpui::Rgba,
    tight: bool,
    language: Option<&'static str>,
    marks: Option<&Marks>,
) -> AnyElement {
    let shown = match cut(&text, inline_lines()) {
        Some((head, more)) => format!("{head}\n… {more} more lines: zoom to read all"),
        None => text.clone(),
    };
    let group = format!("{id}-group");
    div()
        .id(gpui::ElementId::Name(id.clone().into()))
        .relative()
        .group(group)
        .w_full()
        .text_color(tone)
        .cursor_text()
        .child(match marks.filter(|m| m.count(&shown) > 0) {
            Some(marks) => marks.painted(&shown, tight),
            None => TextView::markdown(
                gpui::ElementId::Name(format!("{id}-text").into()),
                fenced(&shown, language.unwrap_or("text")),
            )
            .selectable(true)
            // The zoom button sits in this corner: no language name under it.
            .code_block_actions(|_, _, _| gpui::Empty)
            .text_size(theme::font(Family::Content, Role::Body))
            .when(tight, |view| view.style(tight_style(tone)))
            .into_any_element(),
        })
        .child(zoom_button(id, title, facts, text, language))
        .into_any_element()
}

/// A `tight` text block with a gutter: each line carries its real number (`lines`, as
/// `kubiq_runbook::excerpt::lines` gives them), dim and right-aligned at the left. A line with no
/// number (a skipped range, a note) is a dim separator between the numbered runs. The text does
/// not wrap, so the gutter stays level with its lines. Each run is selectable; the zoom holds all.
pub fn numbered_block(
    id: String,
    title: String,
    facts: String,
    lines: &[(Option<u64>, &str)],
    tone: gpui::Rgba,
    marks: Option<&Marks>,
) -> AnyElement {
    let all = lines.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
    let cap = inline_lines();
    let size = theme::font(Family::Content, Role::Body);
    let width = lines
        .iter()
        .filter_map(|(n, _)| *n)
        .max()
        .map_or(1, |n| n.to_string().len());
    let note = |text: String| {
        div()
            .px_2()
            .font_family(theme::MONO_FONT)
            .text_size(size)
            .text_color(theme::text_faint())
            .child(text)
            .into_any_element()
    };
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut run: Vec<(u64, &str)> = Vec::new();
    // The matches in the segments drawn so far: a segment's current match is counted past them.
    let mut before = 0usize;
    let mut flush = |run: &mut Vec<(u64, &str)>, parts: &mut Vec<AnyElement>| {
        if run.is_empty() {
            return;
        }
        let at = parts.len();
        let numbers = run
            .iter()
            .map(|(n, _)| format!("{n:>width$}"))
            .collect::<Vec<_>>()
            .join("\n");
        let text = run.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("\n");
        let local = marks.map(|m| {
            let local = m.shifted(before);
            before += m.count(&text);
            local
        });
        parts.push(
            div()
                .flex()
                .w_full()
                .child(
                    div()
                        .flex_none()
                        .pt(gpui::rems(0.375))
                        .pr_1()
                        .font_family(theme::MONO_FONT)
                        .text_size(size)
                        .line_height(gpui::relative(theme::MD_CODE_LINE_HEIGHT))
                        .text_color(theme::text_faint())
                        .whitespace_nowrap()
                        .children(numbers.lines().map(|n| div().child(n.to_string()))),
                )
                .child(
                    div().flex_1().min_w(px(0.)).overflow_hidden().child(
                        match local.filter(|m| m.count(&text) > 0) {
                            Some(marks) => marks.painted(&text, true),
                            None => TextView::markdown(
                                gpui::ElementId::Name(format!("{id}-text-{at}").into()),
                                fenced(&text, "text"),
                            )
                            .selectable(true)
                            .code_block_actions(|_, _, _| gpui::Empty)
                            .text_size(size)
                            .style(numbered_style())
                            .into_any_element(),
                        },
                    ),
                )
                .into_any_element(),
        );
        run.clear();
    };
    // The cap counts numbered lines only, as the find does (`inline_lines`).
    let mut shown = 0;
    for (at, (number, line)) in lines.iter().enumerate() {
        if shown == cap && number.is_some() {
            flush(&mut run, &mut parts);
            let more = lines[at..].iter().filter(|(n, _)| n.is_some()).count();
            parts.push(note(format!("… {more} more lines: zoom to read all")));
            break;
        }
        if number.is_some() {
            shown += 1;
        }
        match number {
            Some(n) => run.push((*n, line)),
            None => {
                flush(&mut run, &mut parts);
                parts.push(note(line.to_string()));
            }
        }
    }
    flush(&mut run, &mut parts);
    let group = format!("{id}-group");
    div()
        .id(gpui::ElementId::Name(id.clone().into()))
        .relative()
        .group(group)
        .w_full()
        .flex()
        .flex_col()
        .text_color(tone)
        .cursor_text()
        .children(parts)
        .child(zoom_button(id, title, facts, all, None))
        .into_any_element()
}

/// [`tight_style`] whose code does not wrap: a numbered block's gutter counts one row per line.
fn numbered_style() -> TextViewStyle {
    let mut code = tight_code();
    code.text.white_space = Some(gpui::WhiteSpace::Nowrap);
    TextViewStyle::default().code_block(code)
}

/// The code block of a [`text_block_with`] `tight` block: the editor's mono face and size
/// (`Content`/`Body`) at the Markdown view's code line height, half the usual padding above and
/// below (the spacing scale's `1.5`, `2`), and the zoom button's width kept clear on the right.
fn tight_style(tone: gpui::Rgba) -> TextViewStyle {
    let mut code = tight_code();
    code.text.color = Some(tone.into());
    TextViewStyle::default().code_block(code)
}

/// The code block refinement [`tight_style`] applies.
fn tight_code() -> gpui::StyleRefinement {
    let mut code = gpui::StyleRefinement::default();
    code.text.font_family = Some(theme::MONO_FONT.into());
    code.text.font_size = Some(theme::font(Family::Content, Role::Body).into());
    code.text.line_height = Some(gpui::relative(theme::MD_CODE_LINE_HEIGHT));
    code.padding.top = Some(gpui::rems(0.375).into());
    code.padding.bottom = Some(gpui::rems(0.375).into());
    code.padding.left = Some(gpui::rems(0.5).into());
    code.padding.right = Some(gpui::rems(1.75).into());
    code
}

/// Rendered markdown (a markdown cell, a `text/markdown` output), selectable.
pub fn markdown_block(id: String, source: String) -> AnyElement {
    div()
        .w_full()
        .cursor_text()
        .child(
            TextView::markdown(gpui::ElementId::Name(id.into()), source)
                .selectable(true)
                .text_size(theme::font(Family::Content, Role::Body)),
        )
        .into_any_element()
}

/// An image, at most `max_height` tall inline; a click zooms it to fit the window.
pub fn image_block(
    id: String,
    title: String,
    image: Arc<gpui::Image>,
    max_height: f32,
) -> AnyElement {
    let zoomed = image.clone();
    div()
        .id(gpui::ElementId::Name(id.into()))
        .cursor_pointer()
        .w_full()
        .min_w(px(0.))
        .max_h(px(max_height))
        .child(
            img(image)
                .max_w_full()
                .max_h(px(max_height))
                .object_fit(ObjectFit::ScaleDown),
        )
        .on_click(move |_, _, cx| {
            super::zoom::open_image(cx, title.clone(), "image".into(), zoomed.clone());
        })
        .into_any_element()
}

/// The placeholder for an output with no native renderer: its MIME types and plain text.
pub fn placeholder(id: String, mimes: &[&str], plain: Option<&str>) -> AnyElement {
    let mut col = div().flex().flex_col().gap_1().child(
        div()
            .text_size(theme::font(Family::Content, Role::Meta))
            .text_color(theme::text_faint())
            .child(format!("[{}] — not drawn natively", mimes.join(", "))),
    );
    if let Some(plain) = plain {
        col = col.child(text_block(
            id,
            "Output".into(),
            mimes.join(", "),
            plain.to_string(),
            theme::text(),
        ));
    }
    col.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_at_its_lines() {
        assert_eq!(cut("a\nb\nc\n", 2), Some(("a\nb", 1)));
        assert_eq!(cut("a\nb\nc\nd", 2), Some(("a\nb", 2)));
        assert_eq!(cut("a\nb\n", 2), None);
        assert_eq!(cut("a\nb", 2), None);
        assert_eq!(cut("", 2), None);
    }

    #[test]
    fn a_place_tells_two_texts_apart_without_reading_them() {
        let one = "a".repeat(100_000);
        let mut two = one.clone();
        assert_eq!(place(&one), place(&one));
        assert_ne!(place(&one), place(&two));
        // The same memory with another image of the same length in it.
        let before = place(&two);
        two.replace_range(40_000..90_000, &"b".repeat(50_000));
        assert_ne!(before, place(&two));
    }
}
