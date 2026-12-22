//! Text as the painter sets it: the font a diagram names, and the width of a string in it.
//!
//! merman lays a diagram out from text widths that its caller supplies. **The widths have to come
//! from the font that GPUI paints**, or a label runs out of its box. GPUI rasterises an SVG with
//! `usvg` over the system fonts, so this module asks the same version of `usvg` over the same fonts.
//! Kerning, a bold face and a fallback face for a missing glyph then agree by construction.
//!
//! The workspace embeds no font. The font is the system's sans-serif face, named explicitly in the
//! markup, so a cached picture says which font its boxes fit.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use usvg::fontdb;

/// The size a string is measured at. The width at another size is in proportion.
const MEASURE_PX: f32 = 100.0;

/// The faces tried by name when the system names no usable sans-serif.
const FALLBACKS: [&str; 5] = [
    "Helvetica",
    "Segoe UI",
    "DejaVu Sans",
    "Liberation Sans",
    "Noto Sans",
];

/// The system fonts, and the family a diagram is set in.
///
/// The first use reads the font directories, which takes too long for a frame.
struct Fonts {
    options: usvg::Options<'static>,
    family: String,
}

static FONTS: LazyLock<Fonts> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();

    let named = |family: fontdb::Family<'_>| {
        let id = db.query(&fontdb::Query {
            families: &[family],
            ..Default::default()
        })?;
        db.face(id)?.families.first().map(|(name, _)| name.clone())
    };
    let family = named(fontdb::Family::SansSerif)
        .or_else(|| {
            FALLBACKS
                .iter()
                .find_map(|name| named(fontdb::Family::Name(name)))
        })
        .or_else(|| {
            let face = db.faces().next()?;
            face.families.first().map(|(name, _)| name.clone())
        })
        .unwrap_or_default();
    // `usvg` answers a family it does not know with the serif face. GPUI does the same, and takes
    // the sans-serif one only on a system with no serif.
    let has_serif = named(fontdb::Family::Serif).is_some();
    db.set_sans_serif_family(family.clone());
    if !has_serif {
        db.set_serif_family(family.clone());
    }

    Fonts {
        options: usvg::Options {
            fontdb: Arc::new(db),
            image_href_resolver: no_files(),
            ..Default::default()
        },
        family,
    }
});

/// The rule of an SVG that an agent wrote. The default of `usvg` opens a file of this machine for an
/// `<image>` that names one.
pub(in crate::state) fn no_files() -> usvg::ImageHrefResolver<'static> {
    usvg::ImageHrefResolver {
        resolve_string: Box::new(|_, _| None),
        ..Default::default()
    }
}

/// The system fonts for the HTML engine. The first use reads the font directories.
#[cfg(feature = "html-figures")]
pub mod system {
    use super::{FONTS, fontdb};

    pub fn database() -> &'static fontdb::Database {
        &FONTS.options.fontdb
    }

    /// The family that a diagram is drawn with.
    pub fn sans_serif() -> &'static str {
        &FONTS.family
    }
}

/// The CSS `font-family` a diagram is drawn with.
pub(super) fn font_family() -> String {
    if FONTS.family.is_empty() {
        return "sans-serif".to_string();
    }
    // A quote in a family name would end the CSS string.
    format!("\"{}\", sans-serif", FONTS.family.replace(['"', '\\'], ""))
}

/// An SVG as the painter resolves it, with the same fonts.
pub(super) fn resolve(svg: &str) -> Result<usvg::Tree, usvg::Error> {
    usvg::Tree::from_str(svg, &FONTS.options)
}

/// The widths measured so far, for a font size of 1, by face and then by string. Line wrapping
/// measures a label again for each word that it adds, and an edit or a theme switch draws the same
/// words again.
static WIDTHS: LazyLock<Mutex<Widths>> = LazyLock::new(Mutex::default);

#[derive(Default)]
struct Widths {
    faces: HashMap<String, HashMap<String, f64>>,
    count: usize,
    /// The bytes of the strings.
    bytes: usize,
}

/// How many widths are kept, and how many bytes of text, before the table starts again from empty.
const WIDTHS_MAX: usize = 20_000;
const WIDTHS_BYTES: usize = 2 * 1024 * 1024;

/// A string with more bytes than this is the sum of its words. `usvg` parses a tree for each string,
/// and wrapping asks for each prefix of a label, so a long label took half a minute.
const WHOLE_MAX: usize = 200;

/// A source with more bytes than this, or with a longer line, has each text measured by its words.
const SOURCE_WHOLE_MAX: usize = 10_000;
const LINE_WHOLE_MAX: usize = 1_000;

/// The most characters of a word that are one string. A longer word is the sum of such parts.
const PART_MAX: usize = 32;

impl Widths {
    fn get(&self, face: &str, text: &str) -> Option<f64> {
        self.faces.get(face)?.get(text).copied()
    }

    fn keep(&mut self, face: &str, text: &str, width: f64) {
        if self.count >= WIDTHS_MAX || self.bytes + text.len() > WIDTHS_BYTES {
            *self = Self::default();
        }
        let held = self.faces.entry(face.to_string()).or_default();
        if held.insert(text.to_string(), width).is_none() {
            self.count += 1;
            self.bytes += text.len();
        }
    }
}

/// The advance width of `text` in CSS pixels.
pub(super) fn width(text: &str, style: &merman::svg::TextStyle) -> f64 {
    if text.len() > WHOLE_MAX {
        return word_width(text, style);
    }
    if text.is_empty() {
        return 0.0;
    }
    sum(&face_attributes(style), std::iter::once(text)) * style.font_size.max(1.0)
}

/// The same width, as the sum of the words. Only the kerning at a space is not in it.
fn word_width(text: &str, style: &merman::svg::TextStyle) -> f64 {
    // The space goes with the word before it, so its width counts.
    let words = text.split_inclusive(' ').flat_map(parts);
    sum(&face_attributes(style), words) * style.font_size.max(1.0)
}

/// How a source is measured. A long one has many different lines, and `usvg` takes some
/// milliseconds for each, so its lines are the sums of their words.
pub(super) fn measure(source: &str) -> fn(&str, &merman::svg::TextStyle) -> f64 {
    let long =
        source.len() > SOURCE_WHOLE_MAX || source.lines().any(|line| line.len() > LINE_WHOLE_MAX);
    if long { word_width } else { width }
}

fn lock() -> MutexGuard<'static, Widths> {
    WIDTHS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A word in strings of at most [`PART_MAX`] characters.
fn parts(word: &str) -> impl Iterator<Item = &str> {
    let mut rest = word;
    std::iter::from_fn(move || {
        let end = rest
            .char_indices()
            .nth(PART_MAX)
            .map_or(rest.len(), |(at, _)| at);
        let (part, after) = rest.split_at(end);
        rest = after;
        (!part.is_empty()).then_some(part)
    })
}

/// The widths of `strings` together, for a font size of 1.
fn sum<'a>(face: &str, strings: impl Iterator<Item = &'a str>) -> f64 {
    let mut widths = lock();
    let mut total = 0.0;
    for text in strings {
        total += match widths.get(face, text) {
            Some(width) => width,
            None => {
                // Measured with the lock open, so one render does not wait for another.
                drop(widths);
                let width = f64::from(advance(face, text) / MEASURE_PX);
                widths = lock();
                widths.keep(face, text, width);
                width
            }
        };
    }
    total
}

/// The font of a style, as attributes of a `<text>` element.
fn face_attributes(style: &merman::svg::TextStyle) -> String {
    let family = style
        .font_family
        .as_deref()
        .map(|family| family.trim().trim_end_matches(';').to_string())
        .filter(|family| !family.is_empty())
        .unwrap_or_else(font_family);
    let mut out = format!(r#"font-family="{}""#, escape(&family));
    if let Some(weight) = &style.font_weight {
        out.push_str(&format!(r#" font-weight="{}""#, escape(weight)));
    }
    if let Some(slant) = &style.font_style {
        out.push_str(&format!(r#" font-style="{}""#, escape(slant)));
    }
    out
}

/// The width of one line at [`MEASURE_PX`], as `usvg` lays it out.
fn advance(face: &str, text: &str) -> f32 {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><text xml:space="preserve" font-size="{MEASURE_PX}" {face}>{}</text></svg>"#,
        escape(text)
    );
    let Ok(tree) = resolve(&svg) else {
        return 0.0;
    };
    let mut width = 0.0_f32;
    for node in tree.root().children() {
        if let usvg::Node::Text(text) = node {
            width = width.max(text.bounding_box().width());
        }
    }
    width
}

/// Text as XML character data. A control character is not legal there and has no width.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(' '),
            ch if ch.is_control() => {}
            ch => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_the_sum_of_its_words() {
        let style = merman::svg::TextStyle::default();
        let face = face_attributes(&style);
        let word = "abcdefgh".repeat(60);
        for text in ["The quick brown fox jumps over it. ".repeat(12), word] {
            let text = text.trim_end();
            let whole = f64::from(advance(&face, text) / MEASURE_PX) * style.font_size.max(1.0);
            let summed = width(text, &style);
            assert!(
                (whole - summed).abs() <= whole * 0.01,
                "{summed} is not near {whole}"
            );
        }
    }

    /// Each prefix of the label was a tree of its own, and this took 26 seconds.
    #[test]
    fn a_long_label_is_fast() {
        let words: Vec<String> = (0..2_000).map(|i| format!("word{}", i % 300)).collect();
        let colours = crate::theme::palette_for(crate::theme::ThemeId::LIGHT);
        let colours = super::super::DiagramColours::of(&colours);
        for label in [words.join(" "), "abcdefg".repeat(8_000)] {
            let source = format!("flowchart TD\n  A[\"{label}\"] --> B\n");
            let started = std::time::Instant::now();
            super::super::render(&source, &colours).expect("a picture");
            let took = started.elapsed();
            println!("{} bytes: {took:?}", source.len());
            assert!(took < std::time::Duration::from_secs(12), "{took:?}");
        }
    }

    #[test]
    fn the_table_of_widths_has_a_limit_in_bytes_and_in_entries() {
        let mut widths = Widths::default();
        for index in 0..3 * WIDTHS_MAX {
            widths.keep("face", &format!("{index:0200}"), 1.0);
            assert!(widths.count <= WIDTHS_MAX && widths.bytes <= WIDTHS_BYTES);
            let held: usize = widths.faces.values().map(HashMap::len).sum();
            assert_eq!(held, widths.count);
        }
        assert_eq!(
            widths.get("face", &format!("{:0200}", 3 * WIDTHS_MAX - 1)),
            Some(1.0)
        );
    }
}
