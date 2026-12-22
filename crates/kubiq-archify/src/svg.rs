//! SVG export of a compiled [`Scene`] and its PNG rasterisation.
//!
//! The scene's primitives are already SVG-shaped, so [`scene_to_svg`] is a plain writer: items in
//! z-order, one element each, in viewBox units. Colours are never decided here: the caller resolves
//! every [`Token`] (typically `palette.resolve(token).css()`). With the `png` feature, `svg_to_png` rasterises with
//! `resvg`, loading the system fonts so text renders.

use std::fmt::Write as _;
#[cfg(feature = "png")]
use std::sync::Arc;

#[cfg(feature = "png")]
use anyhow::{Context, Result, anyhow};

use crate::scene::{Anchor, Cmd, PathShape, PolylineShape, RectShape, Scene, Shape, Stroke, TextShape};
use crate::tokens::Token;

/// The text face; the glyphs are measured with a 0.6 em advance, so any sans fits.
const FONT_FAMILY: &str = "Inter, 'Segoe UI', Helvetica, Arial, sans-serif";

/// A standalone SVG of `scene`. `colours` resolves a token to a CSS colour (`#rrggbb` or
/// `rgba(r, g, b, a)`); `background`, if given, is painted as a full-size rect first.
pub fn scene_to_svg(scene: &Scene, colours: &dyn Fn(Token) -> String, background: Option<&str>) -> String {
    let [w, h] = scene.view_box;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" font-family="{}">"#,
        esc(FONT_FAMILY)
    );
    if let Some(bg) = background {
        let _ = write!(s, r#"<rect width="{w}" height="{h}" fill="{}"/>"#, esc(bg));
    }
    for item in &scene.items {
        match &item.shape {
            Shape::Rect(r) => rect(&mut s, r, colours),
            Shape::Polyline(p) => polyline(&mut s, p, colours),
            Shape::Text(t) => text(&mut s, t, colours),
            Shape::Path(p) => path(&mut s, p, colours),
        }
    }
    s.push_str("</svg>\n");
    s
}

fn rect(s: &mut String, r: &RectShape, colours: &dyn Fn(Token) -> String) {
    let b = r.rect;
    let _ = write!(s, r#"<rect x="{}" y="{}" width="{}" height="{}""#, b.x, b.y, b.width, b.height);
    if r.radius > 0.0 {
        let _ = write!(s, r#" rx="{0}" ry="{0}""#, r.radius);
    }
    fill_attrs(s, r.fill.map(|f| (f.token, f.alpha)), colours);
    stroke_attrs(s, r.stroke.as_ref(), colours);
    s.push_str("/>");
}

fn polyline(s: &mut String, p: &PolylineShape, colours: &dyn Fn(Token) -> String) {
    let d = cmds_d(&p.cmds());
    if p.halo {
        let _ = write!(
            s,
            r#"<path d="{d}" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
            esc(&colours(Token::Mask)),
            p.halo_width()
        );
    }
    let _ = write!(s, r#"<path d="{d}" fill="none""#);
    stroke_attrs(s, Some(&p.stroke), colours);
    s.push_str("/>");
    if let (Some(m), Some(a)) = (p.marker, p.arrow()) {
        let pts: Vec<String> = a.triangle().iter().map(|q| format!("{},{}", q[0], q[1])).collect();
        let _ = write!(s, r#"<polygon points="{}" fill="{}"/>"#, pts.join(" "), esc(&colours(m.fill)));
    }
}

fn text(s: &mut String, t: &TextShape, colours: &dyn Fn(Token) -> String) {
    let anchor = match t.anchor {
        Anchor::Start => "start",
        Anchor::Middle => "middle",
    };
    let _ = write!(
        s,
        r#"<text x="{}" y="{}" font-size="{}" font-weight="{}" text-anchor="{anchor}" fill="{}">{}</text>"#,
        t.at[0],
        t.at[1],
        t.size,
        t.weight,
        esc(&colours(t.token)),
        esc(&t.text)
    );
}

fn path(s: &mut String, p: &PathShape, colours: &dyn Fn(Token) -> String) {
    let _ = write!(s, r#"<path d="{}""#, cmds_d(&p.cmds));
    let t = p.transform;
    if t != [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
        let _ = write!(s, r#" transform="matrix({} {} {} {} {} {})""#, t[0], t[1], t[2], t[3], t[4], t[5]);
    }
    if p.opacity < 1.0 {
        let _ = write!(s, r#" opacity="{}""#, p.opacity);
    }
    fill_attrs(s, p.fill.map(|f| (f.token, f.alpha)), colours);
    stroke_attrs(s, p.stroke.as_ref(), colours);
    if p.non_scaling {
        s.push_str(r#" vector-effect="non-scaling-stroke""#);
    }
    s.push_str("/>");
}

fn fill_attrs(s: &mut String, fill: Option<(Token, f64)>, colours: &dyn Fn(Token) -> String) {
    match fill {
        Some((tok, alpha)) => {
            let _ = write!(s, r#" fill="{}""#, esc(&colours(tok)));
            if alpha < 1.0 {
                let _ = write!(s, r#" fill-opacity="{alpha}""#);
            }
        }
        None => s.push_str(r#" fill="none""#),
    }
}

fn stroke_attrs(s: &mut String, stroke: Option<&Stroke>, colours: &dyn Fn(Token) -> String) {
    let Some(st) = stroke else { return };
    let _ = write!(s, r#" stroke="{}" stroke-width="{}""#, esc(&colours(st.token)), st.width);
    if !st.dash.is_empty() {
        let d: Vec<String> = st.dash.iter().map(f64::to_string).collect();
        let _ = write!(s, r#" stroke-dasharray="{}""#, d.join(" "));
    }
}

fn cmds_d(cmds: &[Cmd]) -> String {
    let mut d = String::new();
    for c in cmds {
        let _ = match c {
            Cmd::M([x, y]) => write!(d, "M{x} {y}"),
            Cmd::L([x, y]) => write!(d, "L{x} {y}"),
            Cmd::Q([cx, cy], [x, y]) => write!(d, "Q{cx} {cy} {x} {y}"),
            Cmd::C([a, b], [c, e], [x, y]) => write!(d, "C{a} {b} {c} {e} {x} {y}"),
            Cmd::Z => write!(d, "Z"),
        };
    }
    d
}

/// XML-escape text and attribute values.
fn esc(t: &str) -> String {
    let mut o = String::with_capacity(t.len());
    for c in t.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c => o.push(c),
        }
    }
    o
}

/// The longest side of a picture, in pixels.
#[cfg(feature = "png")]
const SIDE_MAX: f32 = 8192.0;
/// The most pixels in one picture, or in one tile of a pattern: 128 MB of memory.
#[cfg(feature = "png")]
const AREA_MAX: f32 = 32.0 * 1024.0 * 1024.0;
/// The most pixels that all the pattern tiles of one picture can take together.
#[cfg(feature = "png")]
const TILES_MAX: f32 = 8.0 * AREA_MAX;
/// The most nodes that [`check_tiles`] reads. A pattern in a pattern multiplies them.
#[cfg(feature = "png")]
const NODES_MAX: usize = 200_000;

/// The scale to draw a picture of this size at: `asked`, or less where the picture gets too large.
#[cfg(feature = "png")]
fn fit(width: f32, height: f32, asked: f32) -> f32 {
    asked.min(SIDE_MAX / width.max(height)).min((AREA_MAX / width / height).sqrt())
}

/// Refuse a tree whose pattern tiles are too large. `resvg` allocates each tile at the full size
/// that the markup asks for, and a failed allocation ends the process.
#[cfg(feature = "png")]
fn check_tiles(tree: &resvg::usvg::Tree, scale: f32) -> Result<()> {
    use resvg::tiny_skia::Transform;
    use resvg::usvg::{Group, Node, Paint};

    fn walk(group: &Group, scale: Transform, nodes: &mut usize, tiles: &mut f32) -> Result<()> {
        for node in group.children() {
            *nodes += 1;
            if *nodes > NODES_MAX {
                return Err(anyhow!("the picture has too many parts"));
            }
            match node {
                Node::Group(group) => walk(group, scale, nodes, tiles)?,
                Node::Text(text) => walk(text.flattened(), scale, nodes, tiles)?,
                Node::Image(_) => {}
                Node::Path(path) => {
                    let paints = [path.fill().map(|it| it.paint()), path.stroke().map(|it| it.paint())];
                    for paint in paints.into_iter().flatten() {
                        let Paint::Pattern(pattern) = paint else { continue };
                        let (sx, sy) =
                            scale.pre_concat(path.abs_transform()).pre_concat(pattern.transform()).get_scale();
                        let (w, h) = (pattern.rect().width() * sx, pattern.rect().height() * sy);
                        *tiles += w * h;
                        // Written so that a value that is not a number is refused too.
                        if !(w.max(h) <= 2.0 * SIDE_MAX && w * h <= AREA_MAX && *tiles <= TILES_MAX) {
                            return Err(anyhow!("a pattern of the picture is too large"));
                        }
                        walk(pattern.root(), Transform::from_scale(sx, sy), nodes, tiles)?;
                    }
                }
            }
        }
        Ok(())
    }
    walk(tree.root(), Transform::from_scale(scale, scale), &mut 0, &mut 0.0)
}

#[cfg(feature = "png")]
/// Rasterise `svg` to PNG bytes at `scale` times its intrinsic size, or at a smaller scale where
/// the picture would pass 8192 pixels on a side or 32 megapixels. System fonts are loaded so
/// text renders; a transparent background stays transparent.
///
/// The size in the markup is only a claim, so nothing is allocated from it unchecked.
pub fn svg_to_png(svg: &str, scale: f32) -> Result<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let mut opt = usvg::Options {
        // The default opens a file of this machine for an `<image>` that names one.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    };
    Arc::make_mut(&mut opt.fontdb).load_system_fonts();
    let tree = usvg::Tree::from_str(svg, &opt).context("parse svg")?;
    if !(scale.is_finite() && scale > 0.0) {
        return Err(anyhow!("bad scale {scale}"));
    }
    let size = tree.size();
    let scale = fit(size.width(), size.height(), scale);
    check_tiles(&tree, scale)?;
    let (w, h) = ((size.width() * scale).ceil() as u32, (size.height() * scale).ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(w.max(1), h.max(1)).ok_or_else(|| anyhow!("bad pixmap size {w}x{h}"))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap.encode_png().context("encode png")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{Opts, compile};
    use crate::tokens::{Mode, classic};

    fn compiled_svg() -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/web-app.architecture.golden.json");
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let src = serde_json::to_string(&v["source_doc"]).unwrap();
        let c = compile(&src, &Opts { input: "web-app.architecture.json", doc_type: Some("architecture"), quality: None });
        let scene = c.layout.as_ref().expect("fixture lays out").scene();
        let pal = classic(Mode::Dark);
        scene_to_svg(scene, &|t| pal.resolve(t).css(), Some("#101014"))
    }

    #[test]
    fn svg_parses_and_carries_the_labels() {
        let svg = compiled_svg();
        #[cfg(feature = "png")]
        usvg_parse(&svg);
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/web-app.architecture.golden.json")).unwrap(),
        )
        .unwrap();
        let nodes = v["source_doc"]["components"].as_array().expect("components");
        assert!(!nodes.is_empty());
        let label = nodes[0]["label"].as_str().unwrap();
        assert!(svg.contains(&esc(label)), "label {label} missing");
        assert!(svg.starts_with("<svg") && svg.contains("viewBox"));
    }

    #[cfg(feature = "png")]
    fn usvg_parse(svg: &str) {
        let mut o = resvg::usvg::Options::default();
        Arc::make_mut(&mut o.fontdb).load_system_fonts();
        resvg::usvg::Tree::from_str(svg, &o).expect("usvg parses the export");
    }

    #[cfg(feature = "png")]
    #[test]
    fn png_has_signature_and_size() {
        let png = svg_to_png(&compiled_svg(), 1.0).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert!(png.len() > 1000);
        let big = svg_to_png(&compiled_svg(), 2.0).unwrap();
        assert!(big.len() > png.len() / 2);
    }

    /// The width and the height that a PNG declares.
    #[cfg(feature = "png")]
    fn png_size(png: &[u8]) -> (u32, u32) {
        let at = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().unwrap());
        (at(16), at(20))
    }

    /// A size that the markup claims must not decide what is allocated.
    #[cfg(feature = "png")]
    #[test]
    fn a_huge_picture_is_drawn_small() {
        let draw = |w: &str, h: &str, scale| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 100 100"><rect width="9" height="9"/></svg>"#
            );
            png_size(&svg_to_png(&svg, scale).unwrap())
        };
        let (w, h) = draw("400000", "400000", 2.0);
        assert!(w == h && w > 5000 && w as f32 * h as f32 <= AREA_MAX * 1.01, "{w}x{h}");
        let (w, h) = draw("400000", "40", 2.0);
        assert!((8192..=8193).contains(&w) && h == 1, "{w}x{h}");
        assert_eq!(draw("100", "50", 2.0), (200, 100), "a normal one keeps its scale");
        assert!(svg_to_png("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>", f32::NAN).is_err());
    }

    #[cfg(feature = "png")]
    #[test]
    fn a_picture_loads_no_file() {
        let red = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect width='9' height='9' fill='red'/></svg>";
        let file = std::env::temp_dir().join(format!("kubiq-archify-{}.png", std::process::id()));
        std::fs::write(&file, svg_to_png(red, 1.0).unwrap()).unwrap();
        let with = |body: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>{body}</svg>");
        let image = with(&format!("<image width='9' height='9' href='{}'/>", file.display()));
        let drawn = svg_to_png(&image, 1.0).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert_eq!(drawn, svg_to_png(&with(""), 1.0).unwrap());
    }

    #[cfg(feature = "png")]
    #[test]
    fn a_huge_pattern_tile_is_refused() {
        let draw = |pattern: &str, shape: &str| {
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><pattern id="p" patternUnits="userSpaceOnUse" {pattern}><rect width="1" height="1"/></pattern><rect width="100" height="100" fill="url(#p)" {shape}/></svg>"##
            );
            svg_to_png(&svg, 2.0)
        };
        assert!(draw(r#"width="10" height="10""#, "").is_ok());
        assert!(draw(r#"width="400000" height="400000""#, "").is_err());
        assert!(draw(r#"width="10" height="10" patternTransform="scale(40000)""#, "").is_err());
        assert!(draw(r#"width="10" height="10""#, r#"transform="scale(40000)""#).is_err());
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(esc(r#"a<b>&"c""#), "a&lt;b&gt;&amp;&quot;c&quot;");
    }
}
