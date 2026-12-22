//! Mermaid, drawn in the interface: the picture, its size, and the disk tier in front of it.
//!
//! What these assert is what a viewer is handed — bytes, a width and a height it can draw the
//! picture at — and never how merman got there. **Nothing here needs a frame**: the renderer is a
//! plain synchronous function and the cache is a directory, which is exactly what lets the window
//! hand both to a background thread.

use kubiq::state::diagrams::{self, DiagramColours, Disk};
use kubiq::theme::{self, ThemeId};
use tempfile::TempDir;

const FLOWCHART: &str =
    "flowchart TD\n  A[Start] --> B{Ready?}\n  B -->|yes| C[Go]\n  B -->|no| A\n";

const SEQUENCE: &str = "sequenceDiagram\n  Alice->>Bob: Hello\n  Bob-->>Alice: Hi\n";

/// Not a diagram, and not prose either: a flowchart whose arrow is nonsense.
const BROKEN: &str = "flowchart TD\n  A[Start] -%%-> ((( B\n";

fn light() -> DiagramColours {
    DiagramColours::of(&theme::palette_for(ThemeId::LIGHT))
}

fn dark() -> DiagramColours {
    DiagramColours::of(&theme::palette_for(ThemeId::DARK))
}

fn svg_of(image: &diagrams::DiagramImage) -> String {
    String::from_utf8(image.bytes.clone()).expect("the picture is text")
}

/// A throwaway workarea, as the host would hand one over: an absolute path to a directory that is
/// the interface's alone.
fn workarea(root: &TempDir) -> String {
    root.path().to_string_lossy().into_owned()
}

// ── the render ──────────────────────────────────────────────────────

#[test]
fn a_flowchart_renders_to_svg_sized_by_its_view_box() {
    let image = diagrams::render(FLOWCHART, &light()).expect("the flowchart");
    let svg = svg_of(&image);

    assert!(svg.starts_with("<svg"), "{}", &svg[..40.min(svg.len())]);
    assert!(svg.contains("</svg>"));
    // The labels survive: `resvg_safe` resolves `<foreignObject>` into real text and then strips
    // it, so a renderer with no HTML in it still draws the words.
    assert!(svg.contains("Ready?"), "the labels went missing");
    assert!(
        !svg.contains("<foreignObject"),
        "a foreignObject reached a renderer that cannot draw one"
    );

    // The size is the viewBox's, and it is a diagram-shaped number rather than a default.
    assert!(image.width > 50.0 && image.width < 10_000.0, "{image:?}");
    assert!(image.height > 50.0 && image.height < 10_000.0, "{image:?}");
    assert_eq!(
        diagrams::view_box(&svg),
        Some((image.width, image.height)),
        "the size did not come from the viewBox"
    );
}

#[test]
fn a_sequence_diagram_renders_too() {
    let image = diagrams::render(SEQUENCE, &light()).expect("the sequence");
    let svg = svg_of(&image);

    assert!(svg.contains("Alice") && svg.contains("Bob"));
    assert!(image.width > 50.0 && image.height > 50.0, "{image:?}");
}

#[test]
fn the_white_card_is_rewritten_to_the_surface_underneath() {
    // merman hard-codes `background-color: white` in the root style in both themes, which would be
    // a white card in the middle of a dark window.
    for palette in [&light(), &dark()] {
        let svg = svg_of(&diagrams::render(FLOWCHART, palette).expect("the flowchart"));
        let root = svg.split_once('>').expect("a root tag").0;
        let style = root.replace(' ', "");
        assert!(
            style.contains("background-color:transparent"),
            "{palette:?} kept {root}"
        );
        assert!(!root.contains("white"), "{palette:?} kept {root}");
        // Only that declaration: the rest of the style attribute is merman's and stays.
        assert!(style.contains("max-width:"), "{palette:?} lost {root}");
    }
}

#[test]
fn a_broken_source_answers_a_sentence_rather_than_panicking() {
    let reason = diagrams::render(BROKEN, &light()).expect_err("nonsense");
    assert!(!reason.is_empty());
    // A sentence a person can read, not a debug dump: it goes on screen above the source.
    assert!(!reason.starts_with('{'), "{reason}");
}

#[test]
fn prose_with_no_diagram_in_it_is_a_failure_and_not_a_picture() {
    let reason = diagrams::render("just some words\n", &light())
        .expect_err("there is no diagram here");
    assert!(!reason.is_empty());
}

// ── the size, read off the markup ───────────────────────────────────

#[test]
fn the_view_box_is_its_last_two_numbers_and_nothing_else_is_a_size() {
    // The first two are the origin and are not the size.
    assert_eq!(
        diagrams::view_box("<svg viewBox=\"0 0 320 240\" width=\"100%\">"),
        Some((320.0, 240.0))
    );
    assert_eq!(
        diagrams::view_box("<svg viewBox='-8 -8 320 240'>"),
        Some((320.0, 240.0))
    );
    assert_eq!(
        diagrams::view_box("<svg viewBox=\"0,0,320,240\">"),
        Some((320.0, 240.0))
    );

    // merman's own `width="100%"` is never mistaken for one, and neither is a degenerate box.
    assert_eq!(diagrams::view_box("<svg width=\"100%\">"), None);
    assert_eq!(diagrams::view_box("<svg viewBox=\"0 0 0 240\">"), None);
    assert_eq!(diagrams::view_box("not markup at all"), None);
}

// ── what a picture is filed under ───────────────────────────────────

#[test]
fn the_two_palettes_are_two_keys_and_two_pictures() {
    let key = diagrams::key(FLOWCHART, &light());
    let other = diagrams::key(FLOWCHART, &dark());
    assert_ne!(key, other, "the palette is not in the key");
    // A file name, and a content address rather than anything readable.
    let (set, hash) = key.split_once('-').expect("the colour set stands apart");
    assert_eq!((set.len(), hash.len()), (16, 64));
    assert!(
        format!("{set}{hash}")
            .chars()
            .all(|c| c.is_ascii_hexdigit())
    );
    assert_eq!(diagrams::set_of(&key), Some(set));

    let in_light = diagrams::render(FLOWCHART, &light()).unwrap();
    let in_dark = diagrams::render(FLOWCHART, &dark()).unwrap();
    assert_ne!(
        in_light.bytes, in_dark.bytes,
        "the palette is not reaching the renderer"
    );
}

#[test]
fn two_sources_are_two_keys_and_one_source_is_one() {
    assert_ne!(
        diagrams::key(FLOWCHART, &light()),
        diagrams::key(SEQUENCE, &light())
    );
    // The whole point of a content address: asked for twice, filed once.
    assert_eq!(
        diagrams::key(FLOWCHART, &light()),
        diagrams::key(FLOWCHART, &light())
    );
}

/// The pictures of passed colours go first, and an export stays.
#[test]
fn the_directory_has_a_limit() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));
    for colours in [light(), dark()] {
        for source in [FLOWCHART, SEQUENCE] {
            let answer = diagrams::resolve(source, &colours, Some(dir.clone()));
            answer.result.expect("it draws");
        }
    }
    let export = dir.join(format!("{}.svg", "a".repeat(64)));
    std::fs::write(&export, "<svg/>").unwrap();
    let set = diagrams::colour_set(&light());
    Disk::new(dir.clone()).prune(&set, 2);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.retain(|name| !export.ends_with(name));
    assert!(export.exists());
    assert_eq!(left.len(), 2, "{left:?}");
    assert!(left.iter().all(|name| name.starts_with(&set)), "{left:?}");
}

// ── the disk tier, in the project's workarea ────────────────────────

#[test]
fn a_picture_is_written_into_the_workarea_and_read_back_whole() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));

    let first = diagrams::resolve(FLOWCHART, &light(), Some(dir.clone()));
    let first = first.result.expect("the flowchart");

    // A fresh cache over the same directory — a restart, as far as this tier is concerned.
    let second = Disk::new(dir).read(&diagrams::key(FLOWCHART, &light()));
    let second = second.expect("nothing was written down");
    assert_eq!(first.bytes, second.bytes);
    assert_eq!((first.width, first.height), (second.width, second.height));
}

#[test]
fn the_directory_is_made_only_when_there_is_something_to_put_in_it() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));
    assert!(!dir.exists(), "a window that drew nothing left a directory");

    diagrams::resolve(SEQUENCE, &dark(), Some(dir.clone()))
        .result
        .expect("the sequence");
    assert!(dir.is_dir());
}

#[test]
fn a_cache_that_cannot_be_read_is_a_re_render_rather_than_an_error() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));
    diagrams::resolve(FLOWCHART, &light(), Some(dir.clone()))
        .result
        .unwrap();

    // Whatever was written down is now rubbish — a half-written file, or somebody else's. The next
    // ask still answers a picture, and one with a real size.
    for entry in std::fs::read_dir(&dir).unwrap() {
        std::fs::write(entry.unwrap().path(), b"<svg width=\"100%\"").unwrap();
    }
    let image = diagrams::resolve(FLOWCHART, &light(), Some(dir))
        .result
        .expect("a re-render, not an error");
    assert!(image.width > 50.0);
}

#[test]
fn a_source_that_will_not_render_is_never_written_down() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));

    // Tried again each time, because the next ask may follow the edit that fixed it.
    assert!(
        diagrams::resolve(BROKEN, &light(), Some(dir.clone()))
            .result
            .is_err()
    );
    assert!(
        diagrams::resolve(BROKEN, &light(), Some(dir.clone()))
            .result
            .is_err()
    );

    let written = std::fs::read_dir(&dir).map(Iterator::count).unwrap_or(0);
    assert_eq!(written, 0, "a failure was cached");
}

#[test]
fn a_render_answers_the_key_it_will_be_filed_under() {
    let answer = diagrams::resolve(SEQUENCE, &dark(), None);
    assert_eq!(answer.key, diagrams::key(SEQUENCE, &dark()));
    assert!(answer.result.is_ok());
}

#[test]
fn a_window_with_no_workarea_yet_still_draws() {
    // The frames before the catalogue has arrived: no disk tier, and a picture all the same.
    let image = diagrams::resolve(FLOWCHART, &light(), None)
        .result
        .expect("the flowchart");
    assert!(image.width > 50.0 && image.height > 50.0);
}

#[test]
fn no_leftover_temp_file_survives_a_write() {
    let root = TempDir::new().unwrap();
    let dir = diagrams::cache_dir(&workarea(&root));
    diagrams::resolve(FLOWCHART, &light(), Some(dir.clone()))
        .result
        .unwrap();

    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(names[0].ends_with(".svg"), "{names:?}");
    assert!(!names[0].starts_with('.'), "{names:?}");
}

// ── the corpus ──────────────────────────────────────────────────────
//
// One source for each family people draw most. The facts below are read off the picture as the
// painter resolves it, so they fail when a change to merman, to the site config or to the CSS pass
// makes a diagram say something else.

/// Each source under `tests/assets/mermaid/`, by name.
fn corpus() -> Vec<(String, String)> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/assets/mermaid");
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .expect("the corpus")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "mmd"))
        .map(|path| {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(&path).expect("a source"))
        })
        .collect();
    found.sort();
    assert!(found.len() >= 6, "the corpus lost its sources");
    found
}

fn source(name: &str) -> String {
    let found = corpus().into_iter().find(|(held, _)| held == name);
    found.expect("a corpus source").1
}

/// The fonts of this machine, as GPUI's SVG renderer loads them.
fn painter() -> resvg::usvg::Options<'static> {
    let mut options = resvg::usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    options
}

fn paths<'a>(group: &'a resvg::usvg::Group, out: &mut Vec<&'a resvg::usvg::Path>) {
    for node in group.children() {
        match node {
            resvg::usvg::Node::Group(group) => paths(group, out),
            resvg::usvg::Node::Path(path) => out.push(path),
            _ => {}
        }
    }
}

#[test]
fn the_corpus_has_no_figure_findings() {
    for (name, source) in corpus() {
        for colours in [light(), dark()] {
            let image = diagrams::render(&source, &colours)
                .unwrap_or_else(|error| panic!("{name} does not draw: {error}"));
            let found = diagrams::findings(&svg_of(&image));
            assert!(found.is_empty(), "{name}, {:?}: {found:#?}", colours.palette);
        }
    }
}

#[test]
fn no_stroke_in_the_corpus_is_a_gradient() {
    let options = painter();
    for (name, source) in corpus() {
        let svg = svg_of(&diagrams::render(&source, &dark()).expect("a picture"));
        let tree = resvg::usvg::Tree::from_str(&svg, &options).expect("a readable SVG");
        let mut found = Vec::new();
        paths(tree.root(), &mut found);
        assert!(!found.is_empty(), "{name} has no shape");
        for path in found {
            if let Some(stroke) = path.stroke() {
                assert!(
                    matches!(stroke.paint(), resvg::usvg::Paint::Color(_)),
                    "{name} strokes with a gradient"
                );
            }
        }
    }
}

/// Aggregation and inheritance have an empty marker. Composition has a filled one. The painter
/// drops a rule that it cannot parse, so this reads what it resolved and not what the CSS says.
#[test]
fn class_markers_state_the_relation_they_stand_for() {
    let colours = dark();
    let svg = svg_of(&diagrams::render(&source("class"), &colours).expect("a picture"));
    assert!(!svg.contains("[id$="), "a selector the painter cannot read");
    let tree = resvg::usvg::Tree::from_str(&svg, &painter()).expect("a readable SVG");

    // A marker becomes a group at the end of its edge, so its paths are the ones filled or stroked
    // in the line colour outside a node. Their fills say which relation it is.
    let line = colours.line;
    let is_line = |paint: &resvg::usvg::Paint| match paint {
        resvg::usvg::Paint::Color(c) => {
            (u32::from(c.red) << 16 | u32::from(c.green) << 8 | u32::from(c.blue)) == line
        }
        _ => false,
    };
    let mut found = Vec::new();
    paths(tree.root(), &mut found);
    let closed = |path: &resvg::usvg::Path| {
        path.data()
            .segments()
            .any(|part| matches!(part, resvg::usvg::tiny_skia_path::PathSegment::Close))
    };
    let lined = |path: &&&resvg::usvg::Path| {
        closed(path) && path.stroke().is_some_and(|stroke| is_line(stroke.paint()))
    };
    let hollow = found
        .iter()
        .filter(lined)
        .filter(|path| !path.fill().is_some_and(|fill| is_line(fill.paint())))
        .count();
    let filled = found
        .iter()
        .filter(lined)
        .filter(|path| path.fill().is_some_and(|fill| is_line(fill.paint())))
        .count();
    // Hollow: two inheritance triangles and one aggregation diamond. Filled: one composition
    // diamond and one dependency arrow.
    assert_eq!((hollow, filled), (3, 2));
}

#[test]
fn a_finding_names_the_text_that_does_not_fit() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 300 100" width="300" height="100">
        <g class="node" id="a"><rect x="80" y="10" width="40" height="30" fill="none" stroke="black"/>
        <text x="100" y="30" text-anchor="middle" font-size="14">Much too long</text></g>
        <g class="node" id="b"><rect x="90" y="20" width="200" height="30" fill="none" stroke="black"/>
        <text x="190" y="40" text-anchor="middle" font-size="14">Second</text></g>
        <text x="290" y="90" font-size="14">Past the edge</text></svg>"#;
    assert_eq!(
        diagrams::findings(svg),
        [
            "text \"Much too long\" is wider than its box",
            "box \"Much too long\" is over box \"Second\"",
            "text \"Past the edge\" is cut at the edge of the picture",
        ]
    );
}

#[test]
fn a_gantt_chart_is_as_wide_as_its_dates_need() {
    let image = diagrams::render(&source("gantt"), &light()).expect("a picture");
    assert!(image.width > 800.0, "the dates overlap at {}", image.width);

    // The axis starts again at a month, so 31 January and 1 February are one day apart. One of the
    // two dates goes, and the picture keeps the line of both.
    let svg = svg_of(&image);
    assert!(svg.contains("2026-01-31") && !svg.contains(">2026-02-01<"));
    assert!(
        !svg.contains(r#"<line stroke="currentColor""#),
        "a grid line has no token colour"
    );

    let short = "gantt\n  dateFormat YYYY-MM-DD\n  axisFormat %d\n  section A\n  One :2026-01-01, 3d\n";
    let image = diagrams::render(short, &light()).expect("a picture");
    assert!(image.width <= 800.0, "{}", image.width);
}

/// A theme token is a value in the picture, so a change to one is a new cache entry.
#[test]
fn a_token_value_enters_the_key() {
    let one = light();
    let other = DiagramColours {
        accent: one.accent ^ 1,
        ..one
    };
    assert_ne!(
        diagrams::key(FLOWCHART, &one),
        diagrams::key(FLOWCHART, &other)
    );
}

/// `just mermaid-sheet`: the corpus in light and dark, as PNG files and one page that shows them.
/// A person reviews it, so it asserts nothing about how a picture looks.
#[test]
#[ignore = "writes a review sheet: run `just mermaid-sheet`"]
fn mermaid_sheet() {
    use resvg::tiny_skia::{Color, Pixmap, Transform};
    const SCALE: f32 = 2.0;

    let dir = std::env::var("KUBIQ_MERMAID_SHEET").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/mermaid-sheet").to_string()
    });
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the sheet directory");
    let options = painter();

    let mut page = String::from("<!doctype html><meta charset=utf-8><title>Mermaid corpus</title>");
    for (name, source) in corpus() {
        page.push_str(&format!("<h2>{name}</h2><div style=\"display:flex;gap:16px\">"));
        for (mode, colours) in [("light", light()), ("dark", dark())] {
            let started = std::time::Instant::now();
            let image = diagrams::render(&source, &colours).expect("a picture");
            eprintln!("{name} {mode}: {:?}", started.elapsed());
            let svg = svg_of(&image);
            std::fs::write(dir.join(format!("{name}-{mode}.svg")), &svg).expect("the SVG");

            let tree = resvg::usvg::Tree::from_str(&svg, &options).expect("a readable SVG");
            let size = tree.size();
            let mut map = Pixmap::new(
                (size.width() * SCALE).ceil() as u32,
                (size.height() * SCALE).ceil() as u32,
            )
            .expect("a pixmap");
            let [_, r, g, b] = colours.ground.to_be_bytes();
            map.fill(Color::from_rgba8(r, g, b, 255));
            resvg::render(
                &tree,
                Transform::from_scale(SCALE, SCALE),
                &mut map.as_mut(),
            );
            let file = format!("{name}-{mode}.png");
            map.save_png(dir.join(&file)).expect("the PNG");
            page.push_str(&format!(
                "<img src=\"{file}\" style=\"max-width:48%;align-self:flex-start\">"
            ));
        }
        page.push_str("</div>");
    }
    std::fs::write(dir.join("index.html"), page).expect("the page");
    println!("the sheet is {}", dir.join("index.html").display());
}

/// A frame asks about each fence of a transcript, so a source keeps its key for each set of colours.
#[test]
fn a_source_makes_its_key_once_for_each_set_of_colours() {
    let source = diagrams::Keyed::new(FLOWCHART);
    let first = source.key(&light());
    assert_eq!(*first, diagrams::key(FLOWCHART, &light()));
    let other = source.key(&dark());
    assert_eq!(*other, diagrams::key(FLOWCHART, &dark()));
    assert!(std::rc::Rc::ptr_eq(&first, &source.key(&light())));
}

/// Deep nesting must end in a refusal, because the parser of the rasteriser recurses and an
/// overflow ends the process.
#[test]
fn a_deep_svg_is_refused_before_the_parser_reads_it() {
    let nested = |depth: usize| {
        let (open, close) = ("<g>".repeat(depth), "</g>".repeat(depth));
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9">{open}<path d="M0 0h9"/>{close}</svg>"#)
    };
    // The stack of a thread that Rust starts, which is where the pictures are read.
    let run = std::thread::Builder::new().stack_size(2 * 1024 * 1024);
    let done = run.spawn(move || {
        use kubiq::state::a2ui::svg::sanitize;
        for depth in [1_000, 10_000, 100_000] {
            assert!(sanitize(&nested(depth)).is_err(), "{depth}");
        }
        let deepest = (1..200).take_while(|depth| sanitize(&nested(*depth)).is_ok());
        let deepest = nested(deepest.last().unwrap());
        kubiq_archify::svg::svg_to_png(&deepest, 1.0).unwrap();
    });
    done.unwrap().join().unwrap();
}
