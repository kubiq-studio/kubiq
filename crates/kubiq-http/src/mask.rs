//! Secret values replaced in a text.

use std::ops::Range;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};

const MASK: &str = "•••";
const SHORTEST: usize = 4;

/// Replaces each secret value, and its Base64, URL-encoded and JSON-escaped forms, by `•••`.
/// Longest first, so a secret inside another leaves nothing behind. A value shorter than 4
/// characters is not masked: it would hide half of the text.
#[derive(Clone, Default)]
pub struct Masker {
    needles: Vec<String>,
}

impl Masker {
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut needles = Vec::new();
        for value in values {
            if value.chars().count() < SHORTEST {
                continue;
            }
            needles.push(value.to_string());
            for engine in [STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD] {
                needles.push(engine.encode(value));
            }
        }
        needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        needles.dedup();
        Self { needles }
    }

    pub fn mask(&self, text: &str) -> String {
        if self.needles.is_empty() {
            return text.to_string();
        }
        // The URL and JSON forms are many: any byte can be encoded or not, in either case. So
        // the text is decoded and searched, and the match is mapped back to where it came from.
        let mut found = Vec::new();
        self.search(&View::plain(text), &mut found);
        if text.contains('%') {
            self.search(&View::percent(text, false), &mut found);
        }
        if text.contains('+') {
            self.search(&View::percent(text, true), &mut found);
        }
        if text.contains('\\') {
            self.search(&View::json(text), &mut found);
        }
        if found.is_empty() {
            return text.to_string();
        }
        found.sort_by_key(|r| (r.start, r.end));
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        let mut open: Option<Range<usize>> = None;
        for range in found.into_iter().map(Some).chain([None]) {
            match (&mut open, range) {
                (Some(open), Some(next)) if next.start < open.end => {
                    open.end = open.end.max(next.end);
                }
                (_, next) => {
                    if let Some(done) = std::mem::replace(&mut open, next) {
                        out.push_str(&text[at..done.start]);
                        out.push_str(MASK);
                        at = done.end;
                    }
                }
            }
        }
        out.push_str(&text[at..]);
        out
    }

    fn search(&self, view: &View<'_>, found: &mut Vec<Range<usize>>) {
        let hay = &view.bytes;
        for needle in self.needles.iter().map(|n| n.as_bytes()) {
            let mut at = 0;
            while at + needle.len() <= hay.len() {
                let Some(start) = hay[at..=hay.len() - needle.len()]
                    .iter()
                    .position(|&b| b == needle[0])
                    .map(|i| at + i)
                else {
                    break;
                };
                if hay[start..start + needle.len()] == *needle {
                    let source = view.source(start..start + needle.len());
                    // A match can end inside an encoded character. Keep whole ones.
                    found.push(floor(view.text, source.start)..ceil(view.text, source.end));
                }
                at = start + 1;
            }
        }
    }
}

fn floor(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn ceil(text: &str, mut at: usize) -> usize {
    while !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// The text decoded one way, with where each byte of it starts and ends in the text.
struct View<'a> {
    text: &'a str,
    bytes: std::borrow::Cow<'a, [u8]>,
    spans: Option<Vec<(usize, usize)>>,
}

impl<'a> View<'a> {
    fn plain(text: &'a str) -> Self {
        Self {
            text,
            bytes: text.as_bytes().into(),
            spans: None,
        }
    }

    fn decoded(text: &'a str, step: impl Fn(&[u8], &mut Vec<u8>) -> usize) -> Self {
        let source = text.as_bytes();
        let mut bytes = Vec::with_capacity(source.len());
        let mut spans = Vec::with_capacity(source.len());
        let mut at = 0;
        while at < source.len() {
            let before = bytes.len();
            let used = step(&source[at..], &mut bytes);
            spans.extend((before..bytes.len()).map(|_| (at, at + used)));
            at += used;
        }
        Self {
            text,
            bytes: bytes.into(),
            spans: Some(spans),
        }
    }

    fn percent(text: &'a str, plus: bool) -> Self {
        Self::decoded(text, |rest, out| {
            if rest[0] == b'%'
                && let Some(byte) = hex(rest.get(1..3))
            {
                out.push(byte as u8);
                return 3;
            }
            out.push(if plus && rest[0] == b'+' {
                b' '
            } else {
                rest[0]
            });
            1
        })
    }

    fn json(text: &'a str) -> Self {
        Self::decoded(text, |rest, out| {
            if rest[0] != b'\\' || rest.len() < 2 {
                out.push(rest[0]);
                return 1;
            }
            let byte = match rest[1] {
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'b' => 8,
                b'f' => 12,
                b'"' | b'\\' | b'/' => rest[1],
                b'u' => {
                    if let Some(high) = hex(rest.get(2..6)) {
                        let low = (rest.get(6..8) == Some(b"\\u"))
                            .then(|| hex(rest.get(8..12)))
                            .flatten()
                            .filter(|low| (0xdc00..0xe000).contains(low));
                        let (code, used) = match low {
                            Some(low) if (0xd800..0xdc00).contains(&high) => {
                                (0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00), 12)
                            }
                            _ => (high, 6),
                        };
                        let c = char::from_u32(code).unwrap_or('\u{fffd}');
                        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                        return used;
                    }
                    out.push(b'\\');
                    return 1;
                }
                _ => {
                    out.push(b'\\');
                    return 1;
                }
            };
            out.push(byte);
            2
        })
    }

    fn source(&self, range: Range<usize>) -> Range<usize> {
        match &self.spans {
            Some(spans) => spans[range.start].0..spans[range.end - 1].1,
            None => range,
        }
    }
}

fn hex(digits: Option<&[u8]>) -> Option<u32> {
    digits?
        .iter()
        .try_fold(0, |n, &b| Some(n * 16 + (b as char).to_digit(16)?))
}
