//! Draw figure sources to SVG and PNG files, in light and in dark.
//!
//! `cargo run -p kubiq-figure --features draw --example render -- <out folder> <source>...`
//!
//! The format is in the file name, such as `flow.graph.json` or `cost.chart.json`.

use std::path::Path;

use kubiq_archify::svg::{scene_to_svg, svg_to_png};
use kubiq_archify::tokens::{Mode, Token, classic};
use kubiq_figure::{Format, Options, draw};

fn main() {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("an output folder");
    std::fs::create_dir_all(&out).expect("the output folder");
    for file in args {
        let name = Path::new(&file).file_name().unwrap().to_string_lossy();
        let mut parts = name.split('.');
        let stem = parts.next().unwrap_or("figure").to_string();
        let format = parts
            .next()
            .and_then(Format::parse)
            .unwrap_or(Format::Graph);
        let source = std::fs::read_to_string(&file).expect("a source file");
        let drawn = match draw(format, &source.into(), &Options::default()) {
            Ok(drawn) => drawn,
            Err(error) => {
                println!("{stem}: {error}");
                continue;
            }
        };
        println!(
            "{stem}: {}, {}x{}, findings {:?}, notes {:?}",
            drawn.counts, drawn.width, drawn.height, drawn.findings, drawn.notes
        );
        let Some(scene) = drawn.scene else { continue };
        for (mode, tag) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
            // The interface paints the ground and the masks in one colour.
            let colour = |token: Token| {
                let token = if token == Token::Bg {
                    Token::Mask
                } else {
                    token
                };
                classic(mode).resolve(token).css()
            };
            // The interface uses a face with a fixed advance.
            let svg =
                scene_to_svg(&scene, &colour, None).replacen("Inter,", "'DejaVu Sans Mono',", 1);
            let path = format!("{out}/{stem}-{tag}");
            std::fs::write(format!("{path}.svg"), &svg).expect("the SVG file");
            let png = svg_to_png(&svg, 2.0).expect("a picture");
            std::fs::write(format!("{path}.png"), png).expect("the PNG file");
        }
    }
}
