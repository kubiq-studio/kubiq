//! Text in a picture: its width, its lines, and the scene items that show it.

use kubiq_archify::scene::{Anchor, Detail, Shape, TextShape};
use kubiq_archify::text;
use kubiq_archify::tokens::Token;

/// The width of a text. The painter uses a face with a fixed advance, so this is exact.
pub fn width(line: &str, size: f64) -> f64 {
    text::render_width(line, size)
}

/// How many characters of the source an error repeats.
const SHORT: usize = 80;

/// A part of the source, for an error. A long one is cut.
pub fn short(text: &str) -> String {
    cut(text, SHORT)
}

/// At most `most` characters of a text.
pub fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// The width of the widest line.
pub fn widest(lines: &[String], size: f64) -> f64 {
    lines.iter().map(|l| width(l, size)).fold(0.0, f64::max)
}

/// A line of text with its middle at `y`.
pub fn line(text: &str, x: f64, y: f64, size: f64, style: (u16, Anchor, Token, Detail)) -> Shape {
    let (weight, anchor, token, detail) = style;
    Shape::Text(TextShape {
        at: [x, y + size * 0.35],
        text: text.to_string(),
        size,
        weight,
        anchor,
        token,
        detail,
    })
}

/// Break a text into lines of at most `most` units. The lines get about the same length. A long
/// word breaks after a separator, or anywhere if it has none, so no text is ever cut.
pub fn wrap(text: &str, most: u32) -> Vec<String> {
    text.split('\n')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .flat_map(|part| {
            let lines = fill(part, most);
            // The narrowest width with the same number of lines.
            (1..most)
                .map(|narrow| fill(part, narrow))
                .find(|even| even.len() == lines.len() && !broken(part, even, &lines))
                .unwrap_or(lines)
        })
        .collect()
}

/// Whether `even` breaks a word that `lines` keeps whole.
fn broken(part: &str, even: &[String], lines: &[String]) -> bool {
    let words = |lines: &[String]| lines.iter().flat_map(|l| l.split_whitespace()).count();
    words(even) > words(lines).max(part.split_whitespace().count())
}

fn fill(text: &str, most: u32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let joined = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if text::units(&joined) <= most {
            line = joined;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        let mut rest = word;
        while text::units(rest) > most {
            let at = break_at(rest, most);
            lines.push(rest[..at].to_string());
            rest = &rest[at..];
        }
        line = rest.to_string();
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The byte at which a word breaks: after the last separator that fits, else at the limit.
fn break_at(word: &str, most: u32) -> usize {
    let (mut limit, mut soft) = (0, None);
    for (at, c) in word.char_indices() {
        let end = at + c.len_utf8();
        if text::units(&word[..end]) > most && limit > 0 {
            break;
        }
        limit = end;
        if matches!(c, '/' | '\\' | '.' | '_' | '-' | ':' | ',') && end < word.len() {
            soft = Some(end);
        }
    }
    soft.filter(|at| *at * 3 >= limit).unwrap_or(limit)
}
