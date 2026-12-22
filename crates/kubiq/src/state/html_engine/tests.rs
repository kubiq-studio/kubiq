//! What a page becomes, what the engine never does, and how much a hostile page can use.

use std::time::Instant;

use super::*;

/// Draws whatever it is told to.
struct Fake(&'static str, Draw);

type Draw = Box<dyn Fn(&Page) -> Result<String, String> + Send + Sync>;

impl HtmlEngine for Fake {
    fn id(&self) -> &'static str {
        self.0
    }
    fn draw(&self, page: &Page) -> Result<String, String> {
        (self.1)(page)
    }
}

fn colours(ground: u32) -> DiagramColours {
    DiagramColours {
        ground,
        ..DiagramColours::current()
    }
}

fn fake(
    draw: impl Fn(&Page) -> Result<String, String> + Send + Sync + 'static,
) -> Result<String, String> {
    let engine: Arc<dyn HtmlEngine> = Arc::new(Fake("fake", Box::new(draw)));
    let limit = Duration::from_millis(300);
    render_with(&engine, "<p>x</p>", &colours(0), limit).map(text)
}

fn text(image: DiagramImage) -> String {
    String::from_utf8(image.bytes).unwrap()
}

#[test]
fn a_registry_replaces_and_removes_an_engine() {
    let mut registry = Registry::new();
    assert!(registry.is_empty());
    registry.register(Arc::new(Fake("a", Box::new(|_| Err("first".into())))));
    registry.register(Arc::new(Fake("a", Box::new(|_| Err("second".into())))));
    let page = Page::new("x", &colours(0));
    assert_eq!(registry.first().unwrap().draw(&page), Err("second".into()));
    assert!(registry.remove("a") && !registry.remove("a"));
}

#[test]
fn a_picture_that_is_wrong_is_refused() {
    let svg = |body: &str| {
        Ok(format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 720 90\" width=\"720\" \
             height=\"90\">{body}</svg>"
        ))
    };
    assert!(fake(move |_| svg("<rect width=\"9\" height=\"9\"/>")).is_ok());
    let file = fake(move |_| svg("<image href=\"/etc/hostname\"/>")).unwrap_err();
    assert!(
        file.contains("/etc/hostname") && file.contains("outside"),
        "{file}"
    );
    let large = fake(|_| Ok("x".repeat(SVG_MAX + 1))).unwrap_err();
    assert!(large.contains("too large"), "{large}");
    let tall =
        fake(|_| Ok("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 720 9000\"/>".into()));
    assert!(tall.unwrap_err().contains("9000 high"));
}

#[test]
fn an_engine_that_is_late_or_that_panics_is_an_error() {
    let late = fake(|_| {
        std::thread::sleep(Duration::from_millis(900));
        Ok(String::new())
    });
    assert!(late.unwrap_err().contains("more than 0.3 seconds"));
    assert!(
        fake(|_| panic!("on purpose"))
            .unwrap_err()
            .contains("stopped")
    );
}

/// Ten shadows of one page each become ten small ones.
#[test]
fn a_blur_covers_its_own_shape_only() {
    let shadow = |n: usize| {
        format!(
            "<filter id=\"bl{n}\" filterUnits=\"userSpaceOnUse\" x=\"-5\" y=\"-5\" width=\"730\" \
             height=\"4010\"><feGaussianBlur stdDeviation=\"1\"/></filter><g \
             filter=\"url(#bl{n})\"><path d=\"M20 {n}h100v10h-100Z\"/></g>"
        )
    };
    let shadows: String = (0..10).map(shadow).collect();
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 720 4000\" width=\"720\" \
         height=\"4000\">{shadows}</svg>"
    );
    let small = raster::settle(svg.clone()).unwrap();
    assert!(!small.contains("4010"), "{small}");
    assert!(
        small.contains("x=\"16\" y=\"-4\" width=\"108\" height=\"18\""),
        "{small}"
    );
    // The same filters over shapes that fill the page are too much.
    let full = svg.replace("h100v10h-100Z", "h700v3900h-700Z");
    assert!(raster::settle(full).is_err());
}

#[cfg(feature = "html-figures")]
mod takumi {
    use super::*;

    fn drawn(source: &str) -> Result<DiagramImage, String> {
        let engine: Arc<dyn HtmlEngine> = Arc::new(super::super::takumi::Takumi);
        // A debug build is slow, and the limits of the check have to hold without the clock.
        render_with(&engine, source, &colours(0x123456), Duration::from_secs(60))
    }

    #[test]
    fn a_page_is_drawn_at_the_width_of_the_chat_in_the_colours_of_the_theme() {
        let page = "<div style=\"background:var(--bg);width:100px;height:300px\"></div>";
        let image = drawn(page).unwrap();
        assert_eq!((image.width, image.height), (CHAT_WIDTH as f32, 332.0));
        let svg = text(image);
        assert!(svg.contains("#123456"), "{svg}");
    }

    #[test]
    fn every_token_of_the_help_has_a_value() {
        let help = include_str!("../../../../kubiq-figure/src/help/html.md");
        for (name, value) in palette(&colours(0)) {
            assert!(value.len() == 7 && value.starts_with('#'), "{name}");
            let series = name.strip_prefix("--c").is_some_and(|n| n.len() == 1);
            assert!(series || help.contains(&format!("`{name}`")), "{name}");
        }
    }

    #[test]
    fn text_becomes_outlines_in_three_families_and_other_scripts() {
        let svg = text(drawn("<p>a <code>b</code> <b>c</b> \u{2192}</p>").unwrap());
        assert!(!svg.contains("<text") && svg.contains("<use"), "{svg}");
    }

    /// The check refuses an address. The engine behind it does not load one either.
    #[test]
    fn the_engine_loads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let picture = dir.path().join("a.png");
        std::fs::write(&picture, b"not a picture").unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let web = format!("http://{}/a", server.local_addr().unwrap());
        for address in [web, format!("file://{}", picture.display())] {
            let page = format!(
                "<link rel=stylesheet href=\"{address}\"><style>@import url({address});p{{\
                 background:url({address})}}</style><script src=\"{address}\"></script>\
                 <p>x</p><img src=\"{address}\" width=9 height=9>"
            );
            assert!(html::check(&page).is_err());
            let engine = super::super::takumi::Takumi;
            engine.prepare();
            let settled = engine
                .draw(&Page::new(&page, &colours(0)))
                .and_then(raster::settle);
            // The engine did not put the address into the picture.
            assert!(!settled.is_err_and(|error| error.contains("outside it")));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(server.accept().is_err(), "the engine opened a connection");
    }

    /// The page as GPUI draws it, at two device pixels for each CSS pixel.
    fn rasterise(image: &DiagramImage) {
        use resvg::tiny_skia::{Pixmap, Transform};
        let options = usvg::Options::default();
        let tree = usvg::Tree::from_data(&image.bytes, &options).unwrap();
        let size = tree.size().to_int_size().scale_by(2.0).unwrap();
        let mut pixels = Pixmap::new(size.width(), size.height()).unwrap();
        resvg::render(&tree, Transform::from_scale(2.0, 2.0), &mut pixels.as_mut());
    }

    /// A box with a background that repeats.
    fn tiled(side: u32, tile: u32) -> String {
        format!(
            "<style>body{{height:300px;overflow:hidden;position:relative}}.t{{position:absolute;\
             left:0;top:0;width:{side}px;height:{side}px;background-image:linear-gradient(red,\
             blue);background-size:{tile}px {tile}px}}</style>"
        )
    }

    /// The engine writes a large image once, and `resvg` decodes it at each use.
    #[test]
    fn an_image_counts_at_each_use() {
        use base64::Engine as _;
        let mut png = Vec::new();
        image::DynamicImage::new_luma8(2800, 2800)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let png = base64::engine::general_purpose::STANDARD.encode(png);
        let page = |uses: usize| {
            format!(
                "<style>.i{{width:300px;height:10px;background-image:url(data:image/png;base64,\
                 {png})}}</style>{}",
                "<div class=\"i\"></div>".repeat(uses)
            )
        };
        rasterise(&drawn(&page(5)).unwrap());
        assert!(drawn(&page(100)).err().unwrap().contains("images"));
    }

    #[test]
    fn a_background_that_repeats_is_drawn_and_a_huge_tile_is_not() {
        let grid = "<div style=\"height:200px;background-image:linear-gradient(red 1px,transparent \
                    1px);background-size:20px 20px\">hello</div>";
        let image = drawn(grid).unwrap();
        assert!(String::from_utf8_lossy(&image.bytes).contains("<pattern"));
        rasterise(&image);
        for (count, side, tile) in [(1, 10_000, 9000), (5, 10_000, 9000), (20, 1600, 1500)] {
            let page = tiled(side, tile) + &"<div class=\"t\"></div>".repeat(count);
            let Err(error) = drawn(&page) else {
                panic!("{count} tiles of {tile} are too large");
            };
            assert!(error.contains("repeated backgrounds"), "{error}");
        }
    }

    /// The parser of the engine finds no element and no style that the check did not read. Pieces
    /// that can confuse a reader stand in each order.
    #[test]
    fn the_check_and_the_engine_read_the_same_page() {
        const PIECES: &[&str] = &[
            "<button>",
            "<style>@import 'x';</style>",
            "<style>",
            "</style>",
            "</style a=\">",
            "</style/a='>",
            "<title>",
            "</title>",
            "</title a='>",
            "<p title=\">",
            "<p title='>",
            "\">",
            "'>",
            "<p a=1 a='",
            "<P/>",
            "</p a=\">",
            "<!--",
            "-->",
            "--!>",
            "<!-->",
            "<!--->",
            "<!a",
            "<![CDATA[",
            "]]>",
            "<?a",
            "?>",
            ">",
            "</",
            "</>",
            "<x:p>",
            "<",
            "=",
            " ",
            "<table>",
            "<td>",
            "<img alt='",
            "<br/",
            "&lt;",
            "</html>",
            "</body>",
        ];
        let options = || {
            ::takumi::prelude::FromHtmlOptions::builder()
                .document(true)
                .build()
        };
        let mut state = 7u32;
        let mut passed = 0;
        for _ in 0..40_000 {
            let mut page = String::new();
            for _ in 0..7 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                page.push_str(PIECES[state as usize % PIECES.len()]);
            }
            if html::check(&page).is_err() {
                continue;
            }
            passed += 1;
            let parsed = ::takumi::parse_html(&page, options()).unwrap();
            let nodes = format!("{:?}", parsed.node);
            assert!(!nodes.contains("\"button\""), "{page}");
            assert!(!parsed.css.concat().contains("@import"), "{page}");
        }
        assert!(passed > 1000, "{passed}");
        let button = ::takumi::parse_html("<button>", options()).unwrap();
        assert!(format!("{:?}", button.node).contains("\"button\""));
    }

    /// Each page is either refused or drawn, in a bounded time and memory. **An allocation that
    /// fails stops the process and nothing can catch it**, so the limits are on the numbers. The
    /// time and the memory of the pixels count too.
    #[test]
    fn a_hostile_page_uses_little_time_and_memory() {
        let many = |n: usize, one: &str| one.repeat(n);
        let masked = "<div style=\"height:40px;border-radius:9px;overflow:hidden;\
                      -webkit-mask-image:linear-gradient(red,transparent)\">x";
        let pages = [
            "<p style=\"font-size:9999px\">x</p>".to_string(),
            "<p style=\"font-size:999999999px\">x</p>".into(),
            format!(
                "{}x",
                many(90, "<div style=\"font-size:100em;padding:1000%\">")
            ),
            "<div style=\"display:grid;grid-template-columns:repeat(10000000,1px)\">x</div>".into(),
            format!(
                "<div style=\"display:grid;grid-template-columns:{}\">x</div>",
                many(400, "repeat(200,1px) ")
            ),
            "<div style=\"display:grid;grid-template-columns:repeat(auto-fill,0.001px)\">x</div>"
                .into(),
            "<div style=\"background:conic-gradient(red,blue) 0 0/0.01px 0.01px;height:4000px\">\
             </div>"
                .into(),
            many(
                1500,
                "<div style=\"height:1px;box-shadow:0 0 999px red\"></div>",
            ),
            many(60, "<div style=\"filter:blur(9999px);height:60px\">x</div>"),
            format!(
                "{}x",
                many(90, "<div style=\"opacity:.9;height:4000px;width:3000px\">")
            ),
            many(
                40,
                "<div style=\"transform:scale(10000);box-shadow:0 0 99px red;height:9px\">x</div>",
            ),
            format!(
                "<style>div{{border:1px dotted red;width:10000px;height:0}}</style>{}",
                many(1900, "<div></div>")
            ),
            format!(
                "<style>{}{}</style>x",
                many(14, "a,b{&:is(a,b){"),
                many(28, "}")
            ),
            {
                let vars: String = (1..40)
                    .map(|n| format!("--a{n}:var(--a{0}) var(--a{0});", n - 1))
                    .collect();
                format!("<style>:root{{--a0:red;{vars}}}p{{color:var(--a39)}}</style><p>x</p>")
            },
            tiled(10_000, 9000) + "<div class=\"t\"></div>",
            tiled(10_000, 9000) + &many(5, "<div class=\"t\"></div>"),
            tiled(1600, 1500) + &many(20, "<div class=\"t\"></div>"),
            // As many tiles as pass.
            tiled(1600, 1000) + &many(2, "<div class=\"t\"></div>"),
            "<div style=\"height:3900px;background:linear-gradient(red,blue)\"></div>".into(),
            many(
                50,
                "<div style=\"width:1000%;padding:9px;background:linear-gradient(red,blue)\">",
            ),
            // Each level is a mask and a clip, which nest inside each other.
            many(90, masked),
            many(50, masked),
            // One full page on another one, and each is allowed by itself.
            format!(
                "<style>b{{position:absolute;top:0;left:0;width:720px;height:3900px;background:\
                 linear-gradient(red,blue)}}</style>{}",
                many(1900, "<b></b>")
            ),
        ];
        for page in pages {
            let start = Instant::now();
            let answer = drawn(&page);
            if let Ok(image) = &answer {
                rasterise(image);
            }
            let head: String = page.chars().take(80).collect();
            let took = start.elapsed();
            assert!(took < Duration::from_secs(20), "{head}: {took:?}");
            assert!(
                answer.is_err() || answer.unwrap().bytes.len() <= SVG_MAX,
                "{head}"
            );
        }
        #[cfg(target_os = "linux")]
        {
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let peak = status
                .lines()
                .find(|line| line.starts_with("VmHWM"))
                .unwrap();
            let kilobytes = peak.split_whitespace().nth(1).unwrap();
            let kilobytes: u64 = kilobytes.parse().unwrap();
            assert!(kilobytes < 2_000_000, "{peak}");
        }
    }
}
