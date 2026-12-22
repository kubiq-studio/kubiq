//! The `takumi` engine: HTML and CSS to SVG in pure Rust, with no browser.
//!
//! It loads no font, no file and no address by itself. The build leaves out its image decoders, its
//! SVG reader and its `@font-face` loader, so it copies a `data:` image to the output unread. The
//! text of a page becomes outlines, so the picture needs no font later.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use ::takumi::prelude::{
    Cache, CacheOptions, ColorScheme, FontResource, FontSource, Fonts, FromHtmlOptions,
    GenericFamily, Node, NodeKind, StyleSheet, SvgOptions, Viewport,
};
use usvg::fontdb;

use super::{HtmlEngine, Page};
use crate::state::diagrams::fonts;

/// The most fallback fonts one page adds, for characters that the basic fonts do not have.
const FALLBACKS_MAX: usize = 4;

/// How much the engine keeps between two pages, mostly glyphs.
const CACHE_BYTES: u64 = 16 * 1024 * 1024;

pub struct Takumi;

impl HtmlEngine for Takumi {
    fn id(&self) -> &'static str {
        "takumi"
    }

    fn prepare(&self) {
        LazyLock::force(&BASIC);
    }

    fn draw(&self, page: &Page) -> Result<String, String> {
        // As a document, or the styles of `body` have no effect.
        let options = FromHtmlOptions::builder().document(true).build();
        let parsed =
            ::takumi::parse_html(&page.html, options).map_err(|error| error.to_string())?;
        let base = page.base_css();
        let sheets = std::iter::once(base.as_str()).chain(parsed.css.iter().map(String::as_str));
        let sheet = StyleSheet::parse_list_loosy(sheets);

        let mut wanted = BTreeSet::new();
        characters(&parsed.node, &mut wanted);
        parsed.css.iter().for_each(|css| escaped(css, &mut wanted));
        let fonts = with_fallbacks(wanted);

        let scheme = match page.dark {
            true => ColorScheme::Dark,
            false => ColorScheme::Light,
        };
        let options = SvgOptions::builder()
            .viewport(Viewport::new((Some(page.width as u32), None)).with_color_scheme(scheme))
            .fonts(&fonts)
            .node(parsed.node)
            .stylesheet(Arc::new(sheet))
            .cache(CACHE.clone())
            .build();
        ::takumi::render_svg(options).map_err(|error| error.to_string())
    }
}

static CACHE: LazyLock<Cache> =
    LazyLock::new(|| CacheOptions::builder().max_bytes(CACHE_BYTES).build());

/// The basic fonts, and the faces that they came from.
struct Basic {
    fonts: Fonts,
    faces: Vec<fontdb::ID>,
}

/// The families tried by name.
const MONOSPACE_FAMILIES: &[&str] = &[
    "Menlo",
    "Consolas",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Noto Sans Mono",
];
const SERIF_FAMILIES: &[&str] = &["Times", "DejaVu Serif", "Liberation Serif", "Noto Serif"];

/// The sans-serif, the monospace and the serif family of the system, each in its four styles.
static BASIC: LazyLock<Basic> = LazyLock::new(|| {
    use fontdb::Family::{Monospace, Name, Serif};
    // The system can name a thin or a missing monospace, so the good ones come first.
    let mono = MONOSPACE_FAMILIES.iter().map(|name| Name(name));
    let serif = SERIF_FAMILIES.iter().map(|name| Name(name));
    let db = fonts::database();
    let mut basic = Basic {
        fonts: Fonts::default(),
        faces: Vec::new(),
    };
    let families = [
        (vec![Name(fonts::sans_serif())], GenericFamily::SANS_SERIF),
        (mono.chain([Monospace]).collect(), GenericFamily::MONOSPACE),
        (
            [Serif].into_iter().chain(serif).collect(),
            GenericFamily::SERIF,
        ),
    ];
    for (families, generic) in &families {
        for weight in [fontdb::Weight::NORMAL, fontdb::Weight::BOLD] {
            for style in [fontdb::Style::Normal, fontdb::Style::Italic] {
                let query = fontdb::Query {
                    families,
                    weight,
                    style,
                    ..Default::default()
                };
                if let Some(id) = db.query(&query)
                    && !basic.faces.contains(&id)
                    && add(&mut basic.fonts, id, Some(*generic))
                {
                    basic.faces.push(id);
                }
            }
        }
    }
    basic
});

/// Add the file of one face. `false` where the engine cannot read it.
fn add(fonts: &mut Fonts, id: fontdb::ID, generic: Option<GenericFamily>) -> bool {
    let Some((fontdb::Source::File(path), _)) = fonts::database().face_source(id) else {
        return false;
    };
    // SAFETY: the interface maps the fonts of the system for all its text in the same way.
    let Ok(source) =
        std::fs::File::open(path).and_then(|file| unsafe { memmap2::Mmap::map(&file) })
    else {
        return false;
    };
    let source = Arc::new(source);
    let mut font = FontResource::new(FontSource::from_shared(source));
    if let Some(generic) = generic {
        font = font.generic_family(generic);
    }
    match fonts.register(font) {
        Ok(_) => true,
        Err(error) => {
            tracing::debug!("the HTML engine does not read a font: {error}");
            false
        }
    }
}

/// The basic fonts, and a font for each character that they do not have.
fn with_fallbacks(wanted: BTreeSet<char>) -> Fonts {
    let db = fonts::database();
    let mut missing: BTreeSet<char> = wanted;
    let cover = |id: fontdb::ID, missing: &mut BTreeSet<char>| {
        db.with_face_data(id, |data, index| {
            let Ok(face) = ttf_parser::Face::parse(data, index) else {
                return false;
            };
            // A face of bitmaps, such as colour emoji, has no outlines to draw.
            if face.tables().glyf.is_none() && face.tables().cff.is_none() {
                return false;
            }
            let before = missing.len();
            missing.retain(|c| face.glyph_index(*c).is_none());
            missing.len() < before
        })
        .unwrap_or(false)
    };
    for id in &BASIC.faces {
        // To open a face is slow, and a system can have thousands.
        if missing.is_empty() {
            break;
        }
        cover(*id, &mut missing);
    }
    let mut fonts = BASIC.fonts.clone();
    let mut added = 0;
    for face in db.faces() {
        if added == FALLBACKS_MAX || missing.is_empty() {
            break;
        }
        if face.weight == fontdb::Weight::NORMAL
            && face.style == fontdb::Style::Normal
            && !BASIC.faces.contains(&face.id)
            && cover(face.id, &mut missing)
            && add(&mut fonts, face.id, None)
        {
            added += 1;
        }
    }
    fonts
}

/// The characters outside ASCII that the text of a page draws.
fn characters(node: &Node, out: &mut BTreeSet<char>) {
    match &node.kind {
        NodeKind::Text(data) => out.extend(data.text.chars().filter(|c| !c.is_ascii())),
        NodeKind::Container { children } => children.iter().for_each(|it| characters(it, out)),
        _ => {}
    }
}

/// The same for the `content` of a style sheet, where `\2192` is a character too.
fn escaped(css: &str, out: &mut BTreeSet<char>) {
    out.extend(css.chars().filter(|c| !c.is_ascii()));
    out.extend(css.split('\\').skip(1).filter_map(|after| {
        let digits = after
            .bytes()
            .take(6)
            .take_while(u8::is_ascii_hexdigit)
            .count();
        char::from_u32(u32::from_str_radix(&after[..digits], 16).ok()?).filter(|c| !c.is_ascii())
    }));
}
