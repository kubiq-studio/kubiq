//! A JSON body as rows of a tree.
//!
//! The text is validated first, then scanned, so the keys keep their order and a number keeps its
//! spelling. A node holds ranges into the text and no copy of it. The scan runs off the main thread
//! (`state::api::body::prepare`).

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

/// The longest value a row draws. The whole value is one copy away.
const PREVIEW_MAX: usize = 300;
/// A tree with more nodes than this opens with its deeper levels shut.
const OPEN_MAX: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JsonKind {
    Object,
    Array,
    Text,
    Number,
    /// `true`, `false` or `null`.
    Word,
}

#[derive(Clone, Debug)]
pub struct JsonNode {
    pub depth: usize,
    pub kind: JsonKind,
    /// The key with its quotes. `None` for the root and for an array item.
    key: Option<Range<usize>>,
    /// The place in the array, for an item of one.
    index: Option<usize>,
    value: Range<usize>,
    /// The first node after this one and everything in it.
    end: usize,
    /// Direct children.
    pub count: usize,
}

#[derive(Clone, Debug)]
pub struct JsonTree {
    text: Arc<str>,
    pub nodes: Vec<JsonNode>,
}

impl JsonTree {
    /// The tree of a text, or `None` when it is not one JSON value.
    pub fn parse(text: Arc<str>) -> Option<JsonTree> {
        // The check is what lets the scan below trust the text. It also bounds the nesting.
        serde_json::from_str::<serde::de::IgnoredAny>(&text).ok()?;
        let mut scan = Scan {
            bytes: text.as_bytes(),
            at: 0,
            nodes: Vec::new(),
        };
        scan.value(0, None, None);
        let nodes = scan.nodes;
        Some(JsonTree { text, nodes })
    }

    /// The nodes that start shut: none in a short tree, every container under the first level in a
    /// long one.
    pub fn first_shut(&self) -> HashSet<usize> {
        if self.nodes.len() <= OPEN_MAX {
            return HashSet::new();
        }
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.depth >= 2 && node.count > 0)
            .map(|(at, _)| at)
            .collect()
    }

    /// The nodes on screen, with the content of the shut ones left out.
    pub fn rows(&self, shut: &HashSet<usize>) -> Vec<usize> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(node) = self.nodes.get(at) {
            out.push(at);
            at = match shut.contains(&at) {
                true => node.end,
                false => at + 1,
            };
        }
        out
    }

    /// The key, the array index, or nothing for the root.
    pub fn label(&self, at: usize) -> Option<String> {
        let node = self.nodes.get(at)?;
        match (&node.key, node.index) {
            (Some(key), _) => Some(unquoted(&self.text[key.clone()])),
            (None, Some(index)) => Some(index.to_string()),
            (None, None) => None,
        }
    }

    /// What a row draws for the value: a scalar as written, a container as its size.
    pub fn preview(&self, at: usize) -> String {
        let Some(node) = self.nodes.get(at) else {
            return String::new();
        };
        match node.kind {
            JsonKind::Object => format!("{{{}}}", node.count),
            JsonKind::Array => format!("[{}]", node.count),
            _ => {
                let raw = &self.text[node.value.clone()];
                match raw.char_indices().nth(PREVIEW_MAX) {
                    Some((cut, _)) => format!("{}\u{2026}", &raw[..cut]),
                    None => raw.to_string(),
                }
            }
        }
    }

    /// The value for the clipboard: a string without its quotes, anything else as written.
    pub fn value(&self, at: usize) -> String {
        let Some(node) = self.nodes.get(at) else {
            return String::new();
        };
        let raw = &self.text[node.value.clone()];
        match node.kind {
            JsonKind::Text => unquoted(raw),
            _ => raw.to_string(),
        }
    }
}

fn unquoted(raw: &str) -> String {
    serde_json::from_str(raw).unwrap_or_else(|_| raw.to_string())
}

/// A scan of a text that is known to be valid.
struct Scan<'a> {
    bytes: &'a [u8],
    at: usize,
    nodes: Vec<JsonNode>,
}

impl Scan<'_> {
    fn peek(&self) -> u8 {
        self.bytes.get(self.at).copied().unwrap_or(0)
    }

    fn space(&mut self) {
        while matches!(self.peek(), b' ' | b'\n' | b'\r' | b'\t') {
            self.at += 1;
        }
    }

    fn string(&mut self) -> Range<usize> {
        let start = self.at;
        self.at += 1;
        while self.at < self.bytes.len() && self.peek() != b'"' {
            self.at += if self.peek() == b'\\' { 2 } else { 1 };
        }
        self.at += 1;
        start..self.at
    }

    fn value(&mut self, depth: usize, key: Option<Range<usize>>, index: Option<usize>) {
        self.space();
        let start = self.at;
        let own = self.nodes.len();
        let kind = match self.peek() {
            b'{' => JsonKind::Object,
            b'[' => JsonKind::Array,
            b'"' => JsonKind::Text,
            b'-' | b'0'..=b'9' => JsonKind::Number,
            _ => JsonKind::Word,
        };
        self.nodes.push(JsonNode {
            depth,
            kind,
            key,
            index,
            value: start..start,
            end: own + 1,
            count: 0,
        });
        let mut count = 0;
        match kind {
            JsonKind::Object | JsonKind::Array => {
                self.at += 1;
                loop {
                    self.space();
                    match self.peek() {
                        b'}' | b']' => {
                            self.at += 1;
                            break;
                        }
                        b',' => self.at += 1,
                        0 => break,
                        _ if kind == JsonKind::Object => {
                            let key = self.string();
                            self.space();
                            // The colon.
                            self.at += 1;
                            self.value(depth + 1, Some(key), None);
                            count += 1;
                        }
                        _ => {
                            self.value(depth + 1, None, Some(count));
                            count += 1;
                        }
                    }
                }
            }
            JsonKind::Text => {
                self.string();
            }
            JsonKind::Number | JsonKind::Word => {
                while !matches!(
                    self.peek(),
                    0 | b',' | b'}' | b']' | b' ' | b'\n' | b'\r' | b'\t'
                ) {
                    self.at += 1;
                }
            }
        }
        let end = self.nodes.len();
        let node = &mut self.nodes[own];
        node.value = start..self.at;
        node.end = end;
        node.count = count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_keeps_order_spelling_and_depth() {
        let text = r#" {"b": 1.50, "a": [true, {"k\"q": "x\ny"}], "e": {}} "#;
        let tree = JsonTree::parse(text.into()).unwrap();
        let seen: Vec<(usize, Option<String>, String)> = (0..tree.nodes.len())
            .map(|at| (tree.nodes[at].depth, tree.label(at), tree.preview(at)))
            .collect();
        let row = |depth, label: Option<&str>, value: &str| {
            (depth, label.map(str::to_string), value.to_string())
        };
        assert_eq!(
            seen,
            [
                row(0, None, "{3}"),
                row(1, Some("b"), "1.50"),
                row(1, Some("a"), "[2]"),
                row(2, Some("0"), "true"),
                row(2, Some("1"), "{1}"),
                row(3, Some("k\"q"), r#""x\ny""#),
                row(1, Some("e"), "{0}"),
            ]
        );
        assert_eq!(tree.value(5), "x\ny");
        // The array shut: its two items and what is in them are off screen.
        assert_eq!(tree.rows(&HashSet::from([2])), [0, 1, 2, 6]);
    }

    #[test]
    fn what_is_not_json_has_no_tree() {
        assert!(JsonTree::parse("{\"a\": }".into()).is_none());
        assert!(JsonTree::parse("".into()).is_none());
        // Nested deeper than the parser allows: refused, not a stack overflow.
        assert!(JsonTree::parse("[".repeat(100_000).into()).is_none());
    }
}
