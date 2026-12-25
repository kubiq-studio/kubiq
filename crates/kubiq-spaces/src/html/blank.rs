//! Pages where no browser can draw them: each one is a picture that says so.
//!
//! `frames` uses the picture when it finds no Chromium. [`Blank`] is the whole host on a system
//! where `frames` does not run yet, because it speaks to the browser over the pipes of Unix. It
//! serves nothing, so no page runs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde_json::Value;

use super::{HtmlHost, HtmlOpen, HtmlSink};
use crate::proto::{ConsoleLine, Event, InstanceId, Level};

#[derive(Default)]
pub struct Blank {
    sink: OnceLock<HtmlSink>,
    tokens: Mutex<BTreeMap<String, String>>,
    /// The clock of each instance, for its one console line.
    clocks: Mutex<HashMap<InstanceId, Instant>>,
    told: Mutex<HashSet<InstanceId>>,
}

impl HtmlHost for Blank {
    fn attach(&self, sink: HtmlSink) {
        let _ = self.sink.set(sink);
    }

    fn open(&self, open: HtmlOpen) -> Result<String, String> {
        let mut clocks = self.clocks.lock().unwrap();
        clocks.insert(open.instance, open.opened);
        Ok("about:blank".into())
    }

    fn emit(&self, _: InstanceId, _: u64, _: &str, _: &str, _: &Value) {}

    fn answer(&self, _: InstanceId, _: u64, _: &str, _: u64, _: Result<Value, String>) {}

    fn close(&self, _: InstanceId, _: u64, _: &str) {}

    fn theme(&self, _: bool, tokens: &BTreeMap<String, String>) {
        *self.tokens.lock().unwrap() = tokens.clone();
    }

    fn size(&self, instance: InstanceId, surface: &str, w: u32, h: u32, _: f32) {
        let Some(sink) = self.sink.get() else { return };
        if self.told.lock().unwrap().insert(instance) {
            let clock = self.clocks.lock().unwrap().get(&instance).copied();
            let line = ConsoleLine {
                level: Level::Error,
                text: "The pages of this space are not drawn. This system has no headless browser mode yet.".into(),
                at: clock.map_or(0, |c| c.elapsed().as_millis() as u64),
                origin: None,
                stack: None,
            };
            sink.event(Event::Console { instance, line });
        }
        let (w, h) = (w.clamp(1, 4096), h.clamp(1, 4096));
        let png = placeholder(w, h, &self.tokens.lock().unwrap());
        sink.event(Event::HtmlFrame {
            instance,
            surface: surface.into(),
            w,
            h,
            png: Arc::new(png),
        });
    }
}

const NOTE: [&str; 7] = [
    "#...#..###.....####..####...###..#...#..####.#####.####.",
    "##..#.#...#....#...#.#...#.#...#.#...#.#.....#.....#...#",
    "#.#.#.#...#....#...#.#...#.#...#.#...#.#.....#.....#...#",
    "#..##.#...#....####..####..#...#.#.#.#..###..####..####.",
    "#...#.#...#....#...#.#.#...#...#.#.#.#.....#.#.....#.#..",
    "#...#.#...#....#...#.#..#..#...#.##.##.....#.#.....#..#.",
    "#...#..###.....####..#...#..###..#...#.####..#####.#...#",
];

/// "NO BROWSER" in the middle, in two colours of the theme, as a PNG of one bit a pixel.
pub(super) fn placeholder(w: u32, h: u32, tokens: &BTreeMap<String, String>) -> Vec<u8> {
    let colour = |name: &str, or: [u8; 3]| {
        tokens
            .get(name)
            .and_then(|t| u32::from_str_radix(t.strip_prefix('#')?, 16).ok())
            .map(|n| [(n >> 16) as u8, (n >> 8) as u8, n as u8])
            .unwrap_or(or)
    };
    let palette = [colour("pane-bg", [0; 3]), colour("text-muted", [0x80; 3])].concat();
    let zoom = 2;
    let (left, top) = (
        (w as i64 - NOTE[0].len() as i64 * zoom) / 2,
        (h as i64 - NOTE.len() as i64 * zoom) / 2,
    );
    let ink = |x: i64, y: i64| {
        let (x, y) = (x - left, y - top);
        x >= 0
            && y >= 0
            && NOTE
                .get((y / zoom) as usize)
                .and_then(|row| row.as_bytes().get((x / zoom) as usize))
                == Some(&b'#')
    };
    let mut raw = Vec::new();
    for y in 0..h as i64 {
        raw.push(0);
        let mut row = vec![0u8; w.div_ceil(8) as usize];
        for x in (0..w as i64).filter(|x| ink(*x, y)) {
            row[x as usize / 8] |= 0x80 >> (x % 8);
        }
        raw.extend(row);
    }

    let crc = |bytes: &[u8]| {
        !bytes.iter().fold(!0u32, |mut c, b| {
            c ^= *b as u32;
            for _ in 0..8 {
                c = (c >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(c & 1));
            }
            c
        })
    };
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut part = |kind: &[u8; 4], data: &[u8]| {
        let body = [kind.as_slice(), data].concat();
        png.extend((data.len() as u32).to_be_bytes());
        png.extend(&body);
        png.extend(crc(&body).to_be_bytes());
    };
    let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
    head.extend([1, 3, 0, 0, 0]);
    part(b"IHDR", &head);
    part(b"PLTE", &palette);
    // Stored blocks: a compressor for one picture that nobody wants to see is not worth a crate.
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        let n = block.len() as u16;
        z.push(blocks.peek().is_none() as u8);
        z.extend(n.to_le_bytes());
        z.extend((!n).to_le_bytes());
        z.extend(block);
    }
    let (a, b) = raw.iter().fold((1u32, 0u32), |(a, b), x| {
        let a = (a + *x as u32) % 65_521;
        (a, (b + a) % 65_521)
    });
    z.extend(((b << 16) | a).to_be_bytes());
    part(b"IDAT", &z);
    part(b"IEND", &[]);
    png
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_of_the_note_are_equal() {
        assert!(NOTE.iter().all(|r| r.len() == NOTE[0].len()));
    }

    /// Without a browser a page is a picture, and no server of it exists.
    #[test]
    fn a_page_without_a_browser_is_a_picture_and_one_line() {
        let (messages, _held) = flume::unbounded();
        let (events, got) = flume::unbounded();
        let blank = Blank::default();
        blank.attach(HtmlSink {
            messages,
            events,
            busy: Arc::new(|_| false),
        });
        blank.size(1, "p", 200, 100, 1.0);
        blank.size(1, "p", 300, 100, 2.0);
        let got: Vec<Event> = got.try_iter().collect();
        assert!(matches!(&got[0], Event::Console { line, .. } if line.level == Level::Error));
        let sizes: Vec<_> = got[1..]
            .iter()
            .map(|e| match e {
                Event::HtmlFrame { w, h, png, .. } if png.starts_with(b"\x89PNG") => (*w, *h),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(sizes, [(200, 100), (300, 100)]);
    }
}
