//! What an `html` page can hold, and what it cannot.

use crate::draw::{Options, draw, help};
use crate::html::{ELEMENTS_MAX, check};
use crate::model::{Format, SOURCE_MAX};

fn error(page: &str) -> String {
    check(page).expect_err(&page.chars().take(200).collect::<String>())
}

/// The refusal names what the agent has to look for.
fn refuses(page: &str, named: &str) {
    let error = error(page);
    assert!(error.contains(named), "{page}\n{error}");
}

fn png(width: u32, height: u32) -> String {
    use std::fmt::Write as _;
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    let table = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in bytes.chunks_exact(3) {
        let bits = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for shift in [18, 12, 6, 0] {
            write!(text, "{}", table[(bits >> shift & 63) as usize] as char).unwrap();
        }
    }
    format!("data:image/png;base64,{text}")
}

#[test]
fn an_ordinary_page_passes() {
    let page = format!(
        "<!DOCTYPE html><html><head><title>T</title><meta charset=utf-8><style>\
         :root{{--gap:12px}} .row:hover>a::before{{content:\"\u{2192} a:b;c\"}}\
         @media (min-width: 100px) {{ .row {{ display:grid; gap:var(--gap); \
         grid-template-columns:repeat(3,minmax(0,1fr)) }} }}\
         .card{{background:linear-gradient(90deg,var(--c1),var(--c2));font:700 14px/1.4 \
         sans-serif;box-shadow:0 1px 3px rgba(0,0,0,.3);width:calc(100% - 2em);margin:-.5px}}\
         </style></head><body><!-- a note --><div class=\"row\"><a href=\"#x\">a &amp; b < c</a>\
         <img src=\"{}\" width=40><table><tr><td colspan=2>1<td>2</table><br/>\
         <p style='color:var(--danger);transform:rotate(3deg)'>x</div></body></html>",
        png(40, 40)
    );
    assert_eq!(check(&page), Ok(()));
    let drawn = draw(Format::Html, &page.clone().into(), &Options::default()).unwrap();
    assert!(drawn.scene.is_none() && drawn.source == page);
}

#[test]
fn what_runs_or_loads_is_refused() {
    for (page, named) in [
        ("<script>1</script>", "script"),
        ("<SCRIPT src=x>", "script"),
        ("<p onclick=\"x()\">", "onclick"),
        ("<p ONLOAD=x>", "onload"),
        ("<iframe src=\"data:text/html,x\"></iframe>", "iframe"),
        ("<object data=x>", "object"),
        ("<embed src=x>", "embed"),
        ("<form action=x>", "form"),
        ("<input value=1>", "input"),
        ("<button>x</button>", "button"),
        ("<svg><image href=x /></svg>", "svg"),
        ("<link rel=stylesheet href=\"https://a.b/c.css\">", "link"),
        ("<base href=\"https://a.b\">", "base"),
        ("<img src=\"https://a.b/c.png\">", "src"),
        ("<img src=\"//a.b/c.png\">", "src"),
        ("<img src=\"file:///etc/passwd\">", "src"),
        ("<img src=\"a.png\">", "src"),
        ("<img src=\"data:image/svg+xml,<svg/>\">", "src"),
        ("<img srcset=\"https://a.b/c.png 2x\">", "srcset"),
        (
            "<meta http-equiv=refresh content=\"0;url=x\">",
            "http-equiv",
        ),
        ("<style>@import 'x.css';</style>", "@import"),
        ("<style>@IMPORT url(x.css);</style>", "@import"),
        ("<style>@font-face{src:url(x)}</style>", "@font-face"),
        ("<p style=\"background:url(https://a.b/c)\">", "url()"),
        ("<p style=\"background:URL( 'https://a.b/c' )\">", "url()"),
        ("<p style='background:url(\"//a.b\")'>", "url()"),
        (
            "<p style='background:image-set(\"a.png\" 1x)'>",
            "image-set",
        ),
        ("<p tw=\"bg-red-500\">", "tw"),
    ] {
        refuses(page, named);
    }
}

/// A browser reads these as one of the above, so the reader must not lose its place.
#[test]
fn a_disguise_does_not_help() {
    for page in [
        "<p style=\"background:u\\72l(https://a.b)\">",
        "<style>@\\69mport 'x'</style>",
        "<p style=\"background:url&#40;https://a.b)\">",
        "<img src=\"&#104;ttps://a.b\">",
        "<p style=\"background:u/**/rl(x);background:url(https://a.b)\">",
        "<style>a{content:\"}</style><img src=https://a.b/c>",
        "<!-- --!><script>1</script>",
        "<img/src=https://a.b/c>",
        "<p title='>' onclick=x>",
        "<style>a{color:red}/*</style><img src=https://a.b/c>",
        "<!-- --!><p title=\"--><button>x</button>\">",
        // A browser ends the end tag at the last `>`, and an engine at the first.
        "<style></style a=\"><p title=\"><script>1</script>\">",
        "<title></title a='><p title='><img src=https://a.b/c>'>",
        "<!--><script>1</script>-->",
        "<!---><script>1</script>-->",
        "<![CDATA[><script>1</script>]]>",
        "<?a ><script>1</script>?>",
        "<p title=\"a\"title='><script>1</script>'><script>",
        "<x:script>1</x:script>",
        "<p>\0</p>",
        "<style media=\"all{} a{grid-template-columns:repeat(9999999,1px)} @media all\">b{}</style>",
        // The parser reads `&#44;` as a comma, so the image is another one.
    ] {
        error(page);
    }
    let small = png(3, 3);
    let (_, small) = small.split_once(',').unwrap();
    for kind in ["image/png;a&#44;%89PNG", "image/png;a=b", "image/svg+xml"] {
        error(&format!("<img src=\"data:{kind};base64,{small}\">"));
    }
}

#[test]
fn a_number_that_makes_a_large_picture_is_refused() {
    for (page, named) in [
        ("<p style=\"font-size:99999px\">", "font-size"),
        ("<p style=\"width:1e9px\">", "width"),
        ("<p style=\"height:calc(1px * 99999999)\">", "height"),
        ("<p style=\"font-size:1000em\">", "font-size"),
        ("<p style=\"padding:99999%\">", "padding"),
        ("<p style=\"filter:blur(99999px)\">", "filter"),
        ("<p style=\"zoom:5000\">", "zoom"),
        (
            "<p style=\"grid-template-columns:repeat(100000,1px)\">",
            "grid-template",
        ),
        ("<p style=\"grid-row:99999\">", "grid-row"),
        ("<table width=99999999>", "width"),
        ("<td colspan=5000>", "colspan"),
        (
            "<p style=\"box-shadow:0 0 red,0 0 red,0 0 red,0 0 red,0 0 red,0 0 red,0 0 red,0 0 red,0 0 red\">",
            "8 parts",
        ),
        ("<style>a{b{color:red}}</style>", "inside another rule"),
    ] {
        refuses(page, named);
    }
}

#[test]
fn custom_properties_cannot_multiply() {
    let chain = |n: usize| -> String {
        (1..n)
            .map(|at| format!("--a{at}:var(--a{});", at - 1))
            .collect()
    };
    let page = |vars: String| format!("<style>:root{{--a0:red;{vars}}}</style><p>x");
    assert_eq!(check(&page(chain(20))), Ok(()));
    let doubled: String = (1..20)
        .map(|at| format!("--a{at}:var(--a{0}) var(--a{0});", at - 1))
        .collect();
    refuses(&page(doubled), "var()");
    refuses(&page(chain(80)), "chain");
    // A cycle has no value, and the reader ends.
    let _ = check("<style>:root{--a:var(--b);--b:var(--a)}</style><p>x");
}

#[test]
fn the_sizes_of_a_page_are_limited() {
    refuses(&"x".repeat(SOURCE_MAX + 1), "the limit is");
    refuses(&"<b></b>".repeat(ELEMENTS_MAX + 1), "elements");
    refuses(&"<div>".repeat(200), "deep");
    refuses(" \n ", "empty");
    assert_eq!(check(&format!("<img src=\"{}\">", png(2000, 2000))), Ok(()));
    refuses(&format!("<img src=\"{}\">", png(20_000, 20_000)), "pixels");
    let two = format!("<img src=\"{}\">", png(2000, 2500)).repeat(2);
    refuses(&two, "pixels");
}

/// Any cut of a page is an answer, not a panic.
#[test]
fn a_page_that_ends_early_is_an_answer() {
    let page =
        "<style>a{b:url(\"data:image/png;base64,iVBO\") \u{2192}}</style><p style='x:\"\\'>\u{e9}";
    for end in (0..=page.len()).filter(|end| page.is_char_boundary(*end)) {
        let _ = check(&page[..end]);
    }
}

#[test]
fn the_help_example_passes() {
    let text = help(Format::Html);
    let block = text.split("```").nth(1).expect("an example");
    assert_eq!(check(block.split_once('\n').unwrap().1), Ok(()));
}
