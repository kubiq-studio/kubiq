//! A [`Drawing`] as SVG text, for a clipboard and a file.
//!
//! The picture is the one that the painter of the interface draws: the same shapes in the same
//! order, the same heads, and text that is neither turned nor wrapped. An embedded image has no
//! bytes here. It is a dashed box, as the painter shows an image that the file does not carry.

use std::fmt::Write as _;

use crate::model::{
    ArrowHead, Drawing, FontFamily, Geometry, Point, Shape, StrokeStyle, TextAlign, TextBox, VAlign,
};
use crate::{Rect, Rgba8};

const SANS: &str = "Inter, Helvetica Neue, Segoe UI, Arial, DejaVu Sans, sans-serif";
const MONO: &str = "Menlo, Consolas, DejaVu Sans Mono, monospace";
/// Where the baseline of a line is, as a part of its font size, from the top of the line.
const BASELINE: f32 = 0.97;
const LEADING: f32 = 1.25;

/// The SVG of `drawing` over its bounds. `faint` is the colour of a placeholder, as SVG writes it.
/// The caller gives it, because it is the one colour that the file does not name.
pub fn drawing_svg(drawing: &Drawing, faint: &str) -> String {
    let b = drawing.bounds;
    let (w, h) = (b.width().max(1.0), b.height().max(1.0));
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{} {} {w} {h}\" width=\"{w}\" \
         height=\"{h}\">",
        b.min_x, b.min_y
    );
    let ground = drawing.background.unwrap_or(Rgba8::DEFAULT_BACKGROUND);
    let _ = write!(
        out,
        "<rect x=\"{}\" y=\"{}\" width=\"{w}\" height=\"{h}\"{}/>",
        b.min_x,
        b.min_y,
        ink("fill", Some(ground), 1.0)
    );
    for shape in drawing.shapes() {
        outline(&mut out, shape, faint);
        if let Some(text) = &shape.text {
            label(&mut out, text, shape.style.opacity);
        }
    }
    out.push_str("</svg>");
    out
}

/// ` fill="#rrggbb" fill-opacity="…"`, or ` fill="none"`.
fn ink(what: &str, colour: Option<Rgba8>, opacity: f32) -> String {
    match colour {
        Some(c) => {
            let alpha = f32::from(c.a) / 255.0 * opacity;
            let mut out = format!(" {what}=\"#{:02x}{:02x}{:02x}\"", c.r, c.g, c.b);
            if alpha < 1.0 {
                let _ = write!(out, " {what}-opacity=\"{alpha}\"");
            }
            out
        }
        None => format!(" {what}=\"none\""),
    }
}

fn outline(out: &mut String, shape: &Shape, faint: &str) {
    let r = shape.frame;
    let style = &shape.style;
    let turn = match shape.rotation == 0.0 {
        true => String::new(),
        false => {
            let c = r.centre();
            let angle = shape.rotation.to_degrees();
            format!(" transform=\"rotate({angle} {} {})\"", c.x, c.y)
        }
    };
    let dash = match style.stroke_style {
        StrokeStyle::Solid => String::new(),
        StrokeStyle::Dashed => " stroke-dasharray=\"10 6\"".to_string(),
        StrokeStyle::Dotted => " stroke-dasharray=\"2 6\"".to_string(),
    };
    let stroke = match style.stroke_width > 0.0 {
        true => format!(
            "{} stroke-width=\"{}\"{dash}{turn}",
            ink("stroke", style.stroke, style.opacity),
            style.stroke_width
        ),
        false => turn.clone(),
    };
    let fill = ink("fill", style.fill, style.opacity);
    // A box from a file can have a negative side.
    let (x, y) = (r.x.min(r.x + r.w), r.y.min(r.y + r.h));
    let (w, h) = (r.w.abs(), r.h.abs());
    let _ = match &shape.geometry {
        Geometry::Rect => write!(
            out,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\"{fill}{stroke}/>"
        ),
        Geometry::RoundedRect { radius } => {
            let radius = radius.min(w / 2.0).min(h / 2.0).max(0.0);
            write!(
                out,
                "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" rx=\"{radius}\"{fill}\
                 {stroke}/>"
            )
        }
        Geometry::Ellipse => write!(
            out,
            "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"{fill}{stroke}/>",
            x + w / 2.0,
            y + h / 2.0,
            w / 2.0,
            h / 2.0
        ),
        Geometry::Diamond => write!(
            out,
            "<polygon points=\"{}\"{fill}{stroke}/>",
            points(&diamond(r))
        ),
        Geometry::Polyline { points: at, closed } => {
            let (tag, fill) = match closed {
                true => ("polygon", fill),
                false => ("polyline", ink("fill", None, 1.0)),
            };
            write!(out, "<{tag} points=\"{}\"{fill}{stroke}/>", points(at))
        }
        Geometry::Freehand { points: at } => write!(
            out,
            "<polyline points=\"{}\" fill=\"none\"{stroke}/>",
            points(at)
        ),
        Geometry::Connector(line) => {
            let _ = write!(
                out,
                "<polyline points=\"{}\" fill=\"none\"{stroke}/>",
                points(&line.points)
            );
            if let [first, second, ..] = line.points[..] {
                head(out, shape, line.start, first, second, &turn);
            }
            if let [.., before, last] = line.points[..] {
                head(out, shape, line.end, last, before, &turn);
            }
            // The fill of a connector is the ground of its label.
            if let (Some(_), Some(text)) = (shape.style.fill, &shape.text) {
                let r = text.rect;
                let _ = write!(
                    out,
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{}/>",
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    ink("fill", shape.style.fill, shape.style.opacity)
                );
            }
            Ok(())
        }
        Geometry::Text => Ok(()),
        Geometry::Image { .. } | Geometry::Placeholder => write!(
            out,
            "<rect x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\" fill=\"none\" \
             stroke=\"{faint}\" stroke-dasharray=\"4 3\"{turn}/>"
        ),
    };
}

fn diamond(r: Rect) -> [Point; 4] {
    let c = r.centre();
    [
        Point::new(c.x, r.y),
        Point::new(r.x + r.w, c.y),
        Point::new(c.x, r.y + r.h),
        Point::new(r.x, c.y),
    ]
}

fn points(at: &[Point]) -> String {
    let mut out = String::new();
    for p in at {
        let _ = write!(out, "{},{} ", p.x, p.y);
    }
    out.truncate(out.trim_end().len());
    out
}

/// The head of a line at `tip`, on the side away from `from`.
fn head(out: &mut String, shape: &Shape, kind: ArrowHead, tip: Point, from: Point, turn: &str) {
    let (dx, dy) = (tip.x - from.x, tip.y - from.y);
    let length = dx.hypot(dy);
    if kind == ArrowHead::None || length < 0.001 {
        return;
    }
    let size = 9.0 + shape.style.stroke_width * 1.5;
    let (ux, uy) = (dx / length * size, dy / length * size);
    let barbs = [
        Point::new(tip.x - ux - uy * 0.45, tip.y - uy + ux * 0.45),
        tip,
        Point::new(tip.x - ux + uy * 0.45, tip.y - uy - ux * 0.45),
    ];
    let (stroke, opacity) = (shape.style.stroke, shape.style.opacity);
    let _ = match kind {
        ArrowHead::Open => write!(
            out,
            "<polyline points=\"{}\" fill=\"none\"{} stroke-width=\"{}\"{turn}/>",
            points(&barbs),
            ink("stroke", stroke, opacity),
            shape.style.stroke_width
        ),
        _ => write!(
            out,
            "<polygon points=\"{}\"{}{turn}/>",
            points(&barbs),
            ink("fill", stroke, opacity)
        ),
    };
}

fn label(out: &mut String, text: &TextBox, opacity: f32) {
    if text.colour.is_none() || text.text.is_empty() {
        return;
    }
    let (r, size) = (text.rect, text.font_size);
    let (left, top) = (r.x.min(r.x + r.w), r.y.min(r.y + r.h));
    let lines: Vec<&str> = text.text.split('\n').collect();
    let block = size * LEADING * lines.len() as f32;
    let drop = match text.valign {
        VAlign::Top => 0.0,
        VAlign::Middle => (r.h.abs() - block) / 2.0,
        VAlign::Bottom => r.h.abs() - block,
    };
    let (x, anchor) = match text.align {
        TextAlign::Left => (left, "start"),
        TextAlign::Center => (left + r.w.abs() / 2.0, "middle"),
        TextAlign::Right => (left + r.w.abs(), "end"),
    };
    let family = match text.family {
        FontFamily::Code => MONO,
        _ => SANS,
    };
    for (row, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let y = top + drop + size * (LEADING * row as f32 + BASELINE);
        let _ = write!(
            out,
            "<text x=\"{x}\" y=\"{y}\" font-size=\"{size}\" font-family=\"{family}\" \
             text-anchor=\"{anchor}\"{}>{}</text>",
            ink("fill", text.colour, opacity),
            escape(line)
        );
    }
}

/// A text as XML holds it. XML has no place for a control character.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push(' '),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}
