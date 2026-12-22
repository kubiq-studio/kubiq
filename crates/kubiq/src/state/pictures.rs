//! The pictures that a window holds in memory, limited by count and by bytes.
//!
//! The diagram cache and the pictures of the figures are the same kind of thing, so both are a
//! [`Pictures`]. A frame **uses** what it draws, and [`Pictures::trim`] ends the frame: past a limit
//! it drops what no frame used for the longest time. It never drops what the last frame drew, or a
//! screen that is over the limit would read its pictures again in each frame.
//!
//! GPUI keeps the pixels of an image until it is told. So `trim` hands back what it drops, and the
//! caller gives the textures back (`AppState::drain_diagram_asks`).

use std::collections::HashMap;

/// The most pictures that one cache holds.
pub const COUNT_MAX: usize = 256;

/// The most memory that they can take together, by [`raster_bytes`] and the size of the sources.
pub const BYTES_MAX: usize = 256 * 1024 * 1024;

/// What an SVG of this size takes when it is drawn: GPUI rasterises it at two times its size, and
/// each pixel is four bytes. One picture never counts for more than half of [`BYTES_MAX`].
pub fn raster_bytes(width: f32, height: f32) -> usize {
    ((width * height * 16.0) as usize).min(BYTES_MAX / 2)
}

struct Slot<V> {
    value: V,
    bytes: usize,
    /// The last frame that drew it.
    used: u64,
}

/// Pictures by key.
pub struct Pictures<V> {
    held: HashMap<String, Slot<V>>,
    frame: u64,
    /// How many entries have a weight, and the weight of all of them.
    count: usize,
    bytes: usize,
}

impl<V> Default for Pictures<V> {
    fn default() -> Self {
        Self {
            held: HashMap::new(),
            frame: 0,
            count: 0,
            bytes: 0,
        }
    }
}

impl<V> Pictures<V> {
    /// The picture under `key`, for a frame that draws it.
    pub fn get(&mut self, key: &str) -> Option<&V> {
        let slot = self.held.get_mut(key)?;
        slot.used = self.frame;
        Some(&slot.value)
    }

    /// The picture under `key`, for a caller that does not draw it.
    pub fn peek(&self, key: &str) -> Option<&V> {
        self.held.get(key).map(|slot| &slot.value)
    }

    /// Keep a picture that takes `bytes`. Zero is an entry that nothing here can make again, or
    /// that is not made yet: it has no limit and it stays.
    pub fn insert(&mut self, key: String, value: V, bytes: usize) {
        self.remove(&key);
        self.count += usize::from(bytes > 0);
        self.bytes += bytes;
        let used = self.frame;
        self.held.insert(key, Slot { value, bytes, used });
    }

    pub fn remove(&mut self, key: &str) -> Option<V> {
        let slot = self.held.remove(key)?;
        self.count -= usize::from(slot.bytes > 0);
        self.bytes -= slot.bytes;
        Some(slot.value)
    }

    /// Drop each entry whose key `keeps` refuses, and hand them back.
    pub fn drop_unless(&mut self, keeps: impl Fn(&str) -> bool) -> Vec<V> {
        let gone: Vec<String> = self
            .held
            .keys()
            .filter(|key| !keeps(key))
            .cloned()
            .collect();
        gone.iter().filter_map(|key| self.remove(key)).collect()
    }

    /// End a frame, and hand back what goes because of the limits.
    pub fn trim(&mut self, count: usize, bytes: usize) -> Vec<V> {
        let frame = self.frame;
        self.frame += 1;
        if self.count <= count && self.bytes <= bytes {
            return Vec::new();
        }
        let mut old: Vec<(u64, String)> = self
            .held
            .iter()
            .filter(|(_, slot)| slot.bytes > 0 && slot.used < frame)
            .map(|(key, slot)| (slot.used, key.clone()))
            .collect();
        old.sort();
        let mut gone = Vec::new();
        for (_, key) in old {
            if self.count <= count && self.bytes <= bytes {
                break;
            }
            gone.extend(self.remove(&key));
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(entries: &[(&'static str, usize)]) -> Pictures<&'static str> {
        let mut held = Pictures::default();
        for (key, bytes) in entries {
            held.insert(key.to_string(), *key, *bytes);
            held.trim(usize::MAX, usize::MAX);
        }
        held
    }

    #[test]
    fn the_oldest_goes_first_and_what_is_on_screen_stays() {
        let mut pictures = held(&[("a", 10), ("b", 10), ("c", 10)]);
        pictures.get("a");
        assert_eq!(pictures.trim(2, 100), ["b"], "the frame drew `a` again");
        // Two on screen, and only one allowed: both stay until a frame does not draw them.
        pictures.get("a");
        pictures.get("c");
        assert!(pictures.trim(1, 100).is_empty());
        pictures.get("c");
        assert_eq!(pictures.trim(1, 100), ["a"]);
    }

    #[test]
    fn the_bytes_have_a_limit_too() {
        let mut pictures = held(&[("a", 60), ("b", 30), ("c", 30)]);
        assert_eq!(pictures.trim(9, 70), ["a"]);
        assert!(pictures.trim(9, 70).is_empty());
        // The same key again does not count two times.
        pictures.insert("b".into(), "b", 40);
        pictures.trim(9, 70);
        assert!(pictures.trim(9, 70).is_empty());
        assert_eq!((pictures.count, pictures.bytes), (2, 70));
    }

    #[test]
    fn an_entry_with_no_weight_stays() {
        let mut pictures = held(&[("export", 0), ("a", 10)]);
        assert_eq!(pictures.trim(0, 0), ["a"]);
        assert!(pictures.peek("export").is_some());
        assert_eq!(pictures.drop_unless(|key| key != "export"), ["export"]);
    }
}
