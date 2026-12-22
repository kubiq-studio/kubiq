//! A source that nobody has looked at: the errors name the place, the limits hold, and the SVG of a
//! drawing is well formed.

use std::io::Write as _;
use std::time::{Duration, Instant};

use kubiq_draw::bounded::{self, SHAPES_MAX};
use kubiq_draw::svg::drawing_svg;
use serde_json::{Value, json};

fn scene(elements: Value) -> String {
    json!({"type": "excalidraw", "elements": elements}).to_string()
}

fn refused(source: &str) -> String {
    bounded::excalidraw(source).expect_err("the source is refused")
}

fn cells(cells: &str) -> String {
    format!(
        "<mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>{cells}</root>\
         </mxGraphModel>"
    )
}

fn boxed(id: &str, style: &str, x: f32) -> String {
    format!(
        "<mxCell id=\"{id}\" value=\"{id}\" style=\"{style}\" vertex=\"1\" parent=\"1\">\
         <mxGeometry x=\"{x}\" y=\"0\" width=\"100\" height=\"40\" as=\"geometry\"/></mxCell>"
    )
}

#[test]
fn an_error_names_the_element_and_the_field() {
    let rect = json!({"type": "rectangle", "x": 0, "y": 0, "width": 10, "height": 10});
    for (elements, wanted) in [
        (json!([]), "elements: the list is empty"),
        (json!([rect, 4]), "elements[1]: write an object"),
        (json!([{"x": 1}]), "elements[0].type"),
        (
            json!([{"type": "rectangle", "x": 0, "y": 0, "width": 4}]),
            "elements[0].height: write a number",
        ),
        (
            json!([{"type": "text", "x": 0, "y": 0}]),
            "elements[0].text",
        ),
        (
            json!([{"type": "arrow", "x": 0, "y": 0, "points": [[0, 0], ["a", 1]]}]),
            "elements[0].points",
        ),
    ] {
        let error = refused(&scene(elements));
        assert!(error.contains(wanted), "{error}\n  not {wanted}");
    }
    assert!(refused("{\"type\": \"excalidraw\"}").contains("write a list of elements"));
    assert!(bounded::drawio("<mxfile/>").is_err());
    assert!(
        bounded::drawio(&cells(""))
            .unwrap_err()
            .contains("the diagram is empty")
    );
}

#[test]
fn the_bounds_hold_the_lines_the_texts_and_the_turned_corners() {
    let drawn = bounded::excalidraw(&scene(json!([
        {"type": "arrow", "x": 0, "y": 0, "width": 0, "height": 0, "points": [[0, 0], [300, -200]]},
        {"type": "text", "x": 0, "y": 100, "width": 10, "height": 10, "fontSize": 20,
         "text": "A text that is much wider than the ten units of its box"},
        {"type": "rectangle", "x": 400, "y": 0, "width": 200, "height": 20,
         "angle": std::f32::consts::FRAC_PI_2},
    ])))
    .unwrap();
    let bounds = drawn.drawing.bounds;
    assert!(bounds.min_y <= -200.0, "the end of the arrow: {bounds:?}");
    assert!(bounds.max_x >= 500.0, "the text and the box: {bounds:?}");
    assert!(bounds.max_y >= 110.0, "the turned box: {bounds:?}");
    assert_eq!((drawn.shapes, drawn.lines), (2, 1));
}

#[test]
fn what_is_not_drawn_is_said() {
    let drawn = bounded::excalidraw(&scene(json!([
        {"type": "rectangle", "id": "a", "x": 0, "y": 0, "width": 40, "height": 40},
        {"type": "text", "containerId": "a", "x": 0, "y": 0, "width": 40, "height": 20,
         "text": "Much too long for it"},
        {"type": "embeddable", "x": 0, "y": 0, "width": 40, "height": 40},
        {"type": "image", "fileId": "f", "x": 90, "y": 0, "width": 40, "height": 40},
    ])))
    .unwrap();
    assert!(drawn.findings[0].contains("wider than its shape"));
    let notes = drawn.notes.join("\n");
    assert!(
        notes.contains("1 of type embeddable are not drawn"),
        "{notes}"
    );
    assert!(notes.contains("1 embedded images are not drawn"), "{notes}");
    assert!(drawn.drawing.images.is_empty());

    let edge = "<mxCell id=\"e\" edge=\"1\" parent=\"1\" source=\"a\" target=\"gone\">\
                <mxGeometry relative=\"1\" as=\"geometry\"/></mxCell>";
    let drawn = bounded::drawio(&cells(&format!("{}{edge}", boxed("a", "", 0.0)))).unwrap();
    assert!(
        drawn
            .findings
            .iter()
            .any(|it| it.contains("the edge \"e\"")),
        "{:?}",
        drawn.findings
    );
}

#[test]
fn hostile_sources_end_in_an_error_and_soon() {
    let start = Instant::now();
    let rect = |x: f64| json!({"type": "rectangle", "x": x, "y": 0, "width": 10, "height": 10});
    assert!(refused(&scene(json!([rect(0.0), rect(1.0), rect(1e30)]))).contains("too far"));
    let many: Vec<Value> = (0..=SHAPES_MAX).map(|_| rect(0.0)).collect();
    assert!(refused(&scene(json!(many))).contains("the limit is"));
    let dash = json!({"type": "line", "x": 0, "y": 0, "strokeStyle": "dotted",
        "points": (0..500).map(|n| [n % 2 * 9000, n]).collect::<Vec<_>>()});
    assert!(refused(&scene(json!([dash]))).contains("dashed line"));
    let deep = format!("{}{}", "[".repeat(60_000), "]".repeat(60_000));
    assert!(bounded::excalidraw(&format!("{{\"elements\": {deep}}}")).is_err());

    let entities = "<!DOCTYPE x [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]><mxGraphModel/>";
    assert!(bounded::drawio(entities).unwrap_err().contains("entities"));
    // The quote in the comment hid the elements after it from the count of the depth.
    let elements = "<a>".repeat(20_000);
    let hidden = format!("<!DOCTYPE mxGraphModel [ <!-- ' --> ]><mxGraphModel>{elements}");
    assert!(bounded::drawio(&hidden).unwrap_err().contains("entities"));
    for open in ["<a b='", "<!-- ", "<![CDATA[", "<?a "] {
        let source = format!("<mxGraphModel>{open}{elements}");
        assert!(
            bounded::drawio(&source).unwrap_err().contains("no end"),
            "{open}"
        );
    }
    // A few kilobytes that expand to 64 MB.
    let mut zip = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    zip.write_all(&vec![b' '; 64 << 20]).unwrap();
    let packed = base64(&zip.finish().unwrap());
    let page = format!("<mxfile><diagram id=\"p\">{packed}</diagram></mxfile>");
    assert!(
        bounded::drawio(&page)
            .unwrap_err()
            .contains("could not be decompressed")
    );
    // A label of `&` was read in the square of its length.
    let label = "&amp;".repeat(12_000);
    let cell = boxed("a", "html=1", 0.0).replace("value=\"a\"", &format!("value=\"{label}\""));
    let _ = bounded::drawio(&cells(&cell));
    let nested = "<mxCell>".repeat(8_000) + &"</mxCell>".repeat(8_000);
    assert!(
        bounded::drawio(&cells(&nested))
            .unwrap_err()
            .contains("too deep")
    );
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
}

/// The codec of the crate only reads base64.
fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    bytes
        .chunks(3)
        .map(|chunk| {
            let get = |at: usize| u32::from(chunk.get(at).copied().unwrap_or(0));
            let bits = get(0) << 16 | get(1) << 8 | get(2);
            (0..4)
                .map(|at| match at <= chunk.len() {
                    true => SET[(bits >> (18 - 6 * at) & 63) as usize] as char,
                    false => '=',
                })
                .collect::<String>()
        })
        .collect()
}

#[test]
fn the_svg_is_well_formed_and_holds_every_shape() {
    let drawn = bounded::excalidraw(&scene(json!([
        {"type": "rectangle", "x": 0, "y": 0, "width": 40, "height": 40, "strokeStyle": "dashed",
         "roundness": {"type": 3}},
        {"type": "ellipse", "x": 0, "y": 0, "width": 40, "height": 40, "angle": 1},
        {"type": "diamond", "x": 0, "y": 0, "width": -40, "height": -40},
        {"type": "text", "x": 0, "y": 0, "text": "<a> & \u{1}\"b\"\nsecond"},
        {"type": "arrow", "x": 0, "y": 0, "points": [[0, 0], [90, 0]], "endArrowhead": "arrow"},
        {"type": "image", "fileId": "f", "x": 0, "y": 0, "width": 40, "height": 40},
    ])))
    .unwrap();
    let svg = drawing_svg(&drawn.drawing, "#888888");
    let doc = roxmltree::Document::parse(&svg).unwrap_or_else(|why| panic!("{why}\n{svg}"));
    let count = |tag: &str| doc.descendants().filter(|n| n.has_tag_name(tag)).count();
    assert_eq!((count("ellipse"), count("text")), (1, 2));
    // The ground, the box and the place of the image.
    assert_eq!(count("rect"), 3);
    let text = doc.descendants().find(|n| n.has_tag_name("text")).unwrap();
    assert_eq!(text.text(), Some("<a> & \"b\""));
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
}
