//! Agent-authored SVG, read strictly enough to hand to a rasteriser.
//!
//! **This is a security boundary, not a tidy-up.** The markup arrives from a language model and
//! ends up in gpui's rasteriser, which resolves what it is given: a `<use>`, an `<image>`, a
//! `url(...)` pointing outward or a `<!ENTITY>` are all requests the renderer is willing to honour.
//! Nothing that can fetch, execute or expand may reach it, so what a picture is *allowed* to be is
//! decided here and nowhere else.
//!
//! **It checks the tree of the XML parser that the rasteriser uses, against an allow-list.** A
//! reader of our own can disagree with that parser about where a comment ends, and then it reads a
//! `<script>` as prose. So `roxmltree` reads the markup, through `usvg`, and every node, name and
//! value in its tree is on a list or ends the check. The lists are short on purpose: shapes, paint
//! and a local paint server, and no way to name anything outside the string. Before that,
//! [`kubiq_draw::xml::depth`] bounds the nesting, because the parser recurses.
//!
//! **Nothing here draws.** The result is bytes and a size; `crate::ui::a2ui` is what puts them on a
//! screen.

mod cost;

use std::collections::HashSet;

use usvg::roxmltree::{Document, Error, Node};

/// The largest markup this will look at, before it looks at it.
///
/// A cap on the input is the only bound that holds whatever the check turns out to cost, which is
/// why it is checked before the first byte is read. An icon or a small illustration — which is what
/// this route is for — is orders of magnitude under it.
pub const MAX_BYTES: usize = 64 * 1024;

/// The most elements one picture may contain.
///
/// This is a cost cap on the check itself rather than a judgement about the drawing: markup that is
/// small enough to pass [`MAX_BYTES`] can still be hundreds of thousands of empty tags.
pub const MAX_ELEMENTS: usize = 2000;

/// The elements a picture may be built from: shapes, grouping, and paint servers.
const ALLOWED_ELEMENTS: &[&str] = &[
    "svg",
    "g",
    "defs",
    "title",
    "desc",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "text",
    "tspan",
    "linearGradient",
    "radialGradient",
    "stop",
    "clipPath",
    "mask",
    "marker",
    "pattern",
];

/// The attributes a picture may carry: geometry, paint, type, and the ids that bind them.
///
/// `xmlns` is not here because it is allowed only on the root, and nowhere else has a use for it.
const ALLOWED_ATTRS: &[&str] = &[
    "d",
    "x",
    "y",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "x1",
    "y1",
    "x2",
    "y2",
    "fx",
    "fy",
    "points",
    "width",
    "height",
    "viewBox",
    "transform",
    "fill",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-dasharray",
    "stroke-opacity",
    "fill-opacity",
    "fill-rule",
    "opacity",
    "font-size",
    "font-family",
    "font-weight",
    "text-anchor",
    "dominant-baseline",
    "id",
    "class",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientUnits",
    "gradientTransform",
    "patternUnits",
    "spreadMethod",
    "marker",
    "marker-start",
    "marker-mid",
    "marker-end",
    "markerWidth",
    "markerHeight",
    "markerUnits",
    "refX",
    "refY",
    "orient",
];

/// The attributes that put an arrowhead on a line. Their value is a reference and nothing else, so
/// it is read whole: `none`, or one `url(#name)`.
const MARKER_REFS: &[&str] = &["marker", "marker-start", "marker-mid", "marker-end"];

const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

/// Markup that passed, and the size its own `viewBox` declares.
///
/// The markup is kept private because it is only safe in the shape the check left it in; [`bytes`]
/// is the one way out.
///
/// [`bytes`]: Sanitized::bytes
#[derive(Debug)]
pub struct Sanitized {
    markup: String,
    pub width: f32,
    pub height: f32,
}

impl Sanitized {
    /// The bytes to draw, with `currentColor` resolved to the colour the caller chose.
    ///
    /// The substitution happens here rather than at the call site so that `state/` never names a
    /// colour; the caller passes a hex string it got from a theme token.
    ///
    /// This makes the returned bytes palette-dependent, which is correct rather than unfortunate:
    /// `gpui::Image::from_bytes` identifies a picture by the hash of its bytes, so the window's
    /// image cache has to miss when the theme flips or the old colour stays on screen.
    pub fn bytes(self, current_color: &str) -> Vec<u8> {
        self.markup
            .replace("currentColor", current_color)
            .into_bytes()
    }
}

/// What the walk learned that only the whole document can answer.
#[derive(Default)]
struct Walk<'a> {
    cost: cost::Cost<'a>,
    /// Every `id` the markup defines, so a `url(#name)` can be checked against it.
    ids: HashSet<&'a str>,
    /// Every local reference, with the attribute that made it, checked once the walk has finished
    /// because an id may be defined after the element that points at it.
    refs: Vec<(String, String)>,
    /// How many elements the walk saw at all.
    elements: usize,
}

/// Read agent-authored markup, or say in one sentence why it is refused.
///
/// The error is prose for whoever is looking at the payload, not a type to match on: every refusal
/// ends in the same place, a line saying the picture was not drawn and what in it stopped it.
pub fn sanitize(markup: &str) -> Result<Sanitized, String> {
    if markup.len() > MAX_BYTES {
        return Err(format!(
            "the markup is {} bytes, larger than the {MAX_BYTES} this reads",
            markup.len()
        ));
    }
    let depth =
        kubiq_draw::xml::depth(markup).map_err(|unclear| format!("the markup: {unclear}"))?;
    if depth > cost::DEPTH_MAX {
        return Err(format!(
            "the elements are nested more than {} deep",
            cost::DEPTH_MAX
        ));
    }
    // The default options refuse a document type, and an entity needs one.
    let document = Document::parse(markup).map_err(|error| match error {
        Error::DtdDetected => {
            "the markup has a `<!DOCTYPE>`, which can name something outside itself".into()
        }
        Error::NoRootNode => "the markup has no root `<svg>` element".into(),
        error => format!("the markup is not XML: {error}"),
    })?;

    let mut walk = Walk::default();
    for node in document.root().children() {
        walk.node(node)?;
    }
    walk.cost.finish()?;
    for (attr, id) in &walk.refs {
        if !walk.ids.contains(id.as_str()) {
            return Err(format!(
                "`{attr}` refers to `url(#{id})`, but no element here carries `id=\"{id}\"`"
            ));
        }
    }

    // The helper lives in a Mermaid-named module because that is where the need for it first came
    // up; it reads a `viewBox` and knows nothing about diagrams. A third caller is what would earn
    // moving it somewhere neutral.
    let root = document.root_element();
    let (width, height) = root
        .attribute("viewBox")
        .and_then(crate::state::diagrams::view_box_size)
        .ok_or_else(|| "the root `<svg>` declares no usable size in its `viewBox`".to_string())?;

    Ok(Sanitized {
        // Without what stands around the root, so that its tag is the first text of the markup.
        markup: markup[root.range()].to_string(),
        width,
        height,
    })
}

impl<'a> Walk<'a> {
    /// Check one node and the nodes in it, refusing at the first thing that is not on a list. The
    /// depth was bounded before the parse.
    fn node(&mut self, node: Node<'a, '_>) -> Result<(), String> {
        if let Some(instruction) = node.pi() {
            // `<?xml-stylesheet?>` loads a file.
            return Err(format!(
                "the markup has `<?{}`, an instruction that a drawn picture may not contain",
                instruction.target
            ));
        }
        if !node.is_element() {
            return Ok(());
        }
        let name = node.tag_name().name();
        self.elements += 1;
        if self.elements > MAX_ELEMENTS {
            return Err(format!(
                "the markup has more than {MAX_ELEMENTS} elements, more than this will read"
            ));
        }
        if self.elements == 1 && name != "svg" {
            return Err(format!(
                "the markup opens with `<{name}>` rather than a root `<svg>`"
            ));
        }
        if !ALLOWED_ELEMENTS.contains(&name) {
            return Err(format!(
                "`<{name}>` is not an element a drawn picture may contain"
            ));
        }
        if let Some(prefix) = node.namespaces().find_map(|it| it.name()) {
            return Err(format!(
                "`xmlns:{prefix}=` on `<{name}>` is not an attribute a drawn picture may carry"
            ));
        }
        if node
            .tag_name()
            .namespace()
            .is_some_and(|it| it != SVG_NAMESPACE)
        {
            return Err(format!("`<{name}>` is in a namespace that is not SVG"));
        }

        let mut attrs = Vec::new();
        for attribute in node.attributes() {
            let (attr, value) = (attribute.name(), attribute.value());
            // One with a namespace is `xml:space` or the like.
            if attribute.namespace().is_some() || !ALLOWED_ATTRS.contains(&attr) {
                return Err(format!(
                    "`{attr}=` on `<{name}>` is not an attribute a drawn picture may carry"
                ));
            }
            self.attribute(attr, value)?;
            attrs.push((attr, value));
        }
        let range = node.range();
        self.cost.open(name, &attrs, range.start)?;
        for child in node.children() {
            self.node(child)?;
        }
        self.cost.close(range.end);
        Ok(())
    }

    /// Check one value, as the parser decoded it.
    fn attribute(&mut self, attr: &str, value: &'a str) -> Result<(), String> {
        if value.to_ascii_lowercase().contains("data:") {
            return Err(format!(
                "`{attr}` has `data:`, which carries a payload for a second decoder"
            ));
        }
        if attr == "id" {
            // The rasteriser takes the last of two, and it reads a reference up to a space or a
            // bracket. Then the pattern that it draws is not the one that was counted.
            let unclear = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | ')');
            if value.is_empty() || value.contains(unclear) {
                return Err(format!(
                    "`id` has `{value}`, and a name has no space, no quote and no bracket"
                ));
            }
            if !self.ids.insert(value) {
                return Err(format!("two elements carry `id=\"{value}\"`"));
            }
        }
        if MARKER_REFS.contains(&attr) && !is_marker_ref(value) {
            return Err(format!(
                "`{attr}` has `{value}`, which is neither `none` nor one `url(#name)` in this markup"
            ));
        }
        references(attr, value, &mut self.refs)
    }
}

/// Whether a marker attribute's whole value is `none` or one local reference.
fn is_marker_ref(value: &str) -> bool {
    let value = value.trim();
    value == "none"
        || value
            .strip_prefix("url(#")
            .and_then(|rest| rest.strip_suffix(')'))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(is_name_byte))
}

/// Collect the local paint-server references in one value, refusing anything that points outward.
///
/// `url(#name)` is the legitimate case and the only one: a gradient, a clip path or a mask defined
/// in the same string. Every other `url(...)` is a fetch, whatever it is spelled as.
fn references(attr: &str, value: &str, refs: &mut Vec<(String, String)>) -> Result<(), String> {
    let mut at = 0usize;
    while let Some(found) = value[at..].find("url(") {
        let open = at + found + "url(".len();
        let close = value[open..]
            .find(')')
            .ok_or_else(|| format!("`{attr}` has a `url(` that is never closed"))?;
        let inner = value[open..open + close]
            .trim()
            .trim_matches(['"', '\''])
            .trim();
        let id = inner.strip_prefix('#').ok_or_else(|| {
            format!("`{attr}` has `url({inner})`, which names something outside this markup")
        })?;
        refs.push((attr.to_string(), id.to_string()));
        at = open + close + 1;
    }
    Ok(())
}

/// Bytes that may appear in the name of a marker.
fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.')
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 16">
        <title>a shape</title>
        <path d="M2 2 L22 14" stroke="currentColor" stroke-width="2" fill="none"/>
        <circle cx="12" cy="8" r="3" fill="currentColor" fill-opacity="0.5"/>
    </svg>"#;

    /// One row per refusal the module states, each asserting the message names its own cause.
    #[test]
    fn refusals_name_what_they_refused() {
        let oversize = "a".repeat(MAX_BYTES + 1);
        let crowded = format!(
            r#"<svg viewBox="0 0 1 1">{}</svg>"#,
            "<g/>".repeat(MAX_ELEMENTS + 1)
        );
        let rows: &[(&str, &str, &str)] = &[
            ("oversize", &oversize, "larger than"),
            ("crowded", &crowded, "more than 2000 elements"),
            (
                "doctype",
                r#"<!DOCTYPE svg><svg viewBox="0 0 1 1"/>"#,
                "<!DOCTYPE>",
            ),
            (
                "entity",
                r#"<svg viewBox="0 0 1 1"><!ENTITY x "y"/></svg>"#,
                "not XML",
            ),
            (
                "stylesheet",
                r#"<?xml-stylesheet href="x.css"?><svg viewBox="0 0 1 1"/>"#,
                "<?xml-stylesheet",
            ),
            (
                "script",
                r#"<svg viewBox="0 0 1 1"><script>alert(1)</script></svg>"#,
                "<script>",
            ),
            (
                "foreign object",
                r#"<svg viewBox="0 0 1 1"><foreignObject/></svg>"#,
                "<foreignObject>",
            ),
            (
                "iframe",
                r#"<svg viewBox="0 0 1 1"><iframe/></svg>"#,
                "<iframe>",
            ),
            ("anchor", r#"<svg viewBox="0 0 1 1"><a/></svg>"#, "<a>"),
            (
                "style",
                r#"<svg viewBox="0 0 1 1"><style>*{}</style></svg>"#,
                "<style>",
            ),
            (
                "animate",
                r#"<svg viewBox="0 0 1 1"><animate/></svg>"#,
                "<animate>",
            ),
            ("use", r#"<svg viewBox="0 0 1 1"><use/></svg>"#, "<use>"),
            (
                "image",
                r#"<svg viewBox="0 0 1 1"><image/></svg>"#,
                "<image>",
            ),
            (
                "handler",
                r#"<svg viewBox="0 0 1 1"><circle onclick="x()"/></svg>"#,
                "onclick",
            ),
            (
                "href",
                r#"<svg viewBox="0 0 1 1"><circle href="http://x"/></svg>"#,
                "href",
            ),
            (
                "xlink href",
                r##"<svg viewBox="0 0 1 1"><circle xlink:href="#x"/></svg>"##,
                "xlink",
            ),
            (
                "xlink namespace",
                r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 1 1"/>"#,
                "xmlns:xlink",
            ),
            (
                "remote url",
                r#"<svg viewBox="0 0 1 1"><rect fill="url(http://x/#g)"/></svg>"#,
                "url(",
            ),
            (
                "data payload",
                r#"<svg viewBox="0 0 1 1"><rect fill="data:image/png;base64,AA"/></svg>"#,
                "data:",
            ),
            ("no root", "just some prose", "not XML"),
            ("nothing", "<!-- a note -->", "no root `<svg>`"),
            (
                "foreign namespace",
                r#"<svg xmlns="http://www.w3.org/1999/xhtml" viewBox="0 0 1 1"/>"#,
                "not SVG",
            ),
            (
                "xml attribute",
                r#"<svg viewBox="0 0 1 1"><g xml:space="preserve"/></svg>"#,
                "`space=`",
            ),
            (
                "two of one id",
                r#"<svg viewBox="0 0 1 1"><g id="a"/><g id="a"/></svg>"#,
                "two elements",
            ),
            (
                "an id with a bracket",
                r#"<svg viewBox="0 0 1 1"><g id="p )"/></svg>"#,
                "no bracket",
            ),
            (
                "no size",
                r#"<svg xmlns="http://www.w3.org/2000/svg"><rect/></svg>"#,
                "size",
            ),
        ];

        for (label, markup, needle) in rows {
            let error = sanitize(markup)
                .err()
                .unwrap_or_else(|| panic!("{label}: accepted markup that must be refused"));
            assert!(
                error.contains(needle),
                "{label}: `{error}` does not name `{needle}`"
            );
        }
    }

    #[test]
    fn a_clean_picture_passes_with_its_own_size() {
        let picture = sanitize(CLEAN).expect("clean markup");
        assert_eq!((picture.width, picture.height), (24.0, 16.0));
    }

    #[test]
    fn a_local_paint_server_is_the_one_url_allowed() {
        let with_id = r#"<svg viewBox="0 0 4 4"><defs><linearGradient id="grad" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="currentColor"/></linearGradient></defs><rect width="4" height="4" fill="url(#grad)"/></svg>"#;
        assert!(sanitize(with_id).is_ok());

        let without_id =
            r#"<svg viewBox="0 0 4 4"><rect width="4" height="4" fill="url(#grad)"/></svg>"#;
        let error = sanitize(without_id).expect_err("a dangling reference");
        assert!(error.contains("grad"), "{error}");
    }

    /// An arrowhead is a local reference. A remote file, a data payload, an encoded spelling and a
    /// name that is not defined here are all refused.
    #[test]
    fn an_arrowhead_may_only_point_inside_the_markup() {
        let with = |value: &str| {
            format!(
                r#"<svg viewBox="0 0 9 9"><defs><marker id="tip" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" markerUnits="strokeWidth" orient="auto"><path d="M0 0L10 5L0 10z"/></marker></defs><line x1="1" y1="1" x2="8" y2="8" marker-end="{value}"/></svg>"#
            )
        };
        assert!(sanitize(&with("url(#tip)")).is_ok());
        assert!(sanitize(&with("none")).is_ok());
        for bad in [
            "url(http://x/m.svg#tip)",
            "url(//x/m.svg#tip)",
            "url(file:///etc/passwd)",
            "url(data:image/svg+xml,AA)",
            "&#117;rl(http://x/m.svg)",
            "&#x75;rl(&#35;missing)",
            "URL(http://x/m.svg)",
            "url(#tip) url(http://x)",
            "url(#missing)",
            "",
        ] {
            let error = sanitize(&with(bad)).expect_err(bad);
            assert!(
                error.contains("marker-end") || error.contains("data:"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn current_color_is_resolved_at_the_caller_s_colour() {
        let drawn = sanitize(CLEAN).expect("clean markup").bytes("#ff8800");
        let drawn = String::from_utf8(drawn).expect("utf-8");
        assert!(!drawn.contains("currentColor"));
        assert_eq!(drawn.matches("#ff8800").count(), 2);
    }

    /// The pair that proves the scan is a walk rather than a search for a string: the same six
    /// characters pass inside an opaque region and are refused outside one.
    #[test]
    fn a_script_hidden_in_a_comment_is_prose_and_one_outside_is_not() {
        let commented = r#"<svg viewBox="0 0 4 4"><!-- <script>alert(1)</script> --><rect width="4" height="4"/></svg>"#;
        assert!(sanitize(commented).is_ok(), "a comment is not markup");

        let cdata =
            r#"<svg viewBox="0 0 4 4"><desc><![CDATA[<script>alert(1)</script>]]></desc></svg>"#;
        assert!(sanitize(cdata).is_ok(), "CDATA is not markup");

        let real = r#"<svg viewBox="0 0 4 4"><!-- harmless --><script>alert(1)</script></svg>"#;
        let error = sanitize(real).expect_err("a real script element");
        assert!(error.contains("<script>"), "{error}");
    }

    /// Each of these has a comment or an instruction that a reader of our own ended at another
    /// place, so the rest was prose for it and markup for the rasteriser.
    #[test]
    fn the_check_and_the_rasteriser_read_the_same_markup() {
        let hidden = [
            r#"<image width="9" height="9" href="/etc/hostname"/>"#,
            r#"<pattern id="p" patternUnits="userSpaceOnUse" width="400000" height="400000"><rect width="9" height="9"/></pattern><rect width="9" height="9" fill="url(#p)"/>"#,
            "<script>1</script><style>rect{fill:red}</style>",
        ];
        let around = [
            ("<?a > <!-- ?>", "<!-- -->"),
            ("<?a ?>", ""),
            ("<!a > <!-- >", "<!-- -->"),
            ("<!--> -->", "<!-- -->"),
            ("<!-- --!>", "<!-- -->"),
            ("<!-- <!-- -->", "<!-- -->"),
            ("<![CDATA[ <!-- ]]>", "<!-- -->"),
            ("<![cdata[ > <!-- ]]>", "<!-- -->"),
            ("<g id=\"a\" id='\"'/>", "<g class='\"'/>"),
            ("<g id='>'/><!-- ' -->", ""),
            ("<G/>", ""),
            ("<x:g/>", ""),
            ("<g class=a>", "</g>"),
            ("<g class='", "'/>"),
            ("\0", ""),
            ("</svg><svg>", ""),
        ];
        for body in hidden {
            for (before, after) in around {
                let markup = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100">{before}{body}{after}</svg>"#
                );
                assert!(sanitize(&markup).is_err(), "{markup}");
            }
        }
        let prologue = |text: &str| sanitize(&format!("{text}{CLEAN}"));
        assert!(prologue("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- a note -->").is_ok());
        for bad in [
            "<?xml version=\"1.0\"?><?a ?>",
            " <?xml version=\"1.0\"?>",
            "<!doctype svg>",
        ] {
            assert!(prologue(bad).is_err(), "{bad}");
        }
        // What stands before the root says nothing about the picture.
        let other = prologue("<!--<svg viewBox=\"0 0 9000 9000\">-->").unwrap();
        assert_eq!((other.width, other.height), (24.0, 16.0));
        assert!(other.bytes("#000000").starts_with(b"<svg"));
    }

    #[test]
    fn an_unclosed_comment_swallows_the_rest_and_is_refused() {
        let error = sanitize(r#"<svg viewBox="0 0 4 4"><!-- never ends"#).expect_err("unclosed");
        assert!(error.contains("no end"), "{error}");
    }
}
