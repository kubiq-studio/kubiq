//! The showplan's XML as a tree with attributes, the indented display text, and one statement cut
//! out of a showplan that holds several.

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, Writer};

/// The deepest element nesting a showplan may have. One operator is two to four levels.
pub const MAX_DEPTH: usize = 1000;

/// One element: its local name, its attributes with the entities decoded, and its children.
#[derive(Clone, Debug, Default)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// A figure. A value that is not a finite number is none.
    pub fn num(&self, name: &str) -> Option<f64> {
        self.attr(name)?
            .trim()
            .parse()
            .ok()
            .filter(|v: &f64| v.is_finite())
    }

    /// An `xsd:boolean`: `1` or `true`.
    pub fn flag(&self, name: &str) -> bool {
        matches!(self.attr(name), Some("1" | "true"))
    }

    pub fn child(&self, tag: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.tag == tag)
    }

    pub fn all<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.tag == tag)
    }
}

fn bad(e: &dyn std::fmt::Display) -> String {
    format!("the showplan is not XML: {e}")
}

/// A tag's name without its namespace prefix.
pub fn local(e: &BytesStart) -> String {
    let name: &str = e.name().0;
    name.rsplit(':').next().unwrap_or(name).to_string()
}

fn element(e: &BytesStart) -> Result<Element, String> {
    let mut out = Element {
        tag: local(e),
        ..Element::default()
    };
    for a in e.attributes() {
        let a = a.map_err(|e| bad(&e))?;
        let value = a
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|e| bad(&e))?
            .into_owned();
        out.attrs.push((a.key.0.to_string(), value));
    }
    Ok(out)
}

/// The text from its first `<ShowPlanXML` tag, with or without a prefix. What stands before it is
/// left out: a byte order mark, the XML declaration, or the column heading `sqlcmd` prints.
/// `None` when there is no such tag. A tag after a quote on its line is inside a literal of
/// another server's plan, so it is not one.
pub fn document(raw: &str) -> Option<&str> {
    raw.match_indices("ShowPlanXML").find_map(|(at, _)| {
        let from = raw[..at].rfind('<')?;
        let prefix = &raw[from + 1..at];
        let tag = prefix.is_empty()
            || prefix.strip_suffix(':').is_some_and(|p| {
                p.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
            });
        let line = raw[..from].rsplit('\n').next().unwrap_or_default();
        let line = line.rsplit("?>").next().unwrap_or_default();
        (tag && !line.contains(['\'', '"'])).then(|| &raw[from..])
    })
}

/// A plan file's bytes as text. SSMS saves a `.sqlplan` as UTF-16 with a byte order mark. Any
/// other file is UTF-8.
pub fn decode(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.chunks_exact(2).map(|b| unit([b[0], b[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Read one showplan document, or several one after the other. The documents are the children of
/// the element this answers.
pub fn parse(raw: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(document(raw).unwrap_or(raw).trim());
    let mut stack = vec![Element::default()];
    loop {
        match reader.read_event().map_err(|e| bad(&e))? {
            Event::Start(s) => {
                if stack.len() > MAX_DEPTH {
                    return Err(format!(
                        "the showplan is nested deeper than {MAX_DEPTH} XML levels"
                    ));
                }
                stack.push(element(&s)?);
            }
            Event::Empty(s) => {
                let e = element(&s)?;
                stack
                    .last_mut()
                    .ok_or_else(|| bad(&"no root"))?
                    .children
                    .push(e);
            }
            Event::End(_) => {
                let done = stack.pop().ok_or_else(|| bad(&"unbalanced tags"))?;
                let parent = stack.last_mut().ok_or_else(|| bad(&"unbalanced tags"))?;
                parent.children.push(done);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    stack
        .pop()
        .filter(|_| stack.is_empty())
        .ok_or_else(|| bad(&"unclosed tags"))
}

/// The showplan with one element on each line, indented, for display only. The server writes it
/// on one line. The attributes stay as they are. A text that is not XML comes back unchanged.
pub fn pretty(raw: &str) -> String {
    let mut reader = Reader::from_str(raw);
    let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Text(t)) if t.trim().is_empty() => continue,
            Ok(event) => event,
            Err(_) => return raw.to_string(),
        };
        if writer.write_event(event).is_err() {
            return raw.to_string();
        }
    }
    String::from_utf8(writer.into_inner())
        .map(|s| s.trim_start_matches('\n').to_string())
        .unwrap_or_else(|_| raw.to_string())
}

/// The statement at `index` (its place among the statements with a plan) as a showplan of its
/// own: the document's and the statement's start tags as they came, and the plan between them.
/// `None` when the text has no such statement.
pub fn one_statement(raw: &str, index: usize) -> Option<String> {
    // The reader skips a byte order mark and does not count it, so the offsets need a text
    // without one.
    let raw = document(raw)?;
    let mut reader = Reader::from_str(raw);
    // the start tags that are open: (name, the tag's text)
    let mut open: Vec<(String, &str)> = Vec::new();
    // the `QueryPlan` being read: where it starts, its depth, and whether it has an operator
    let mut plan: Option<(usize, usize, bool)> = None;
    let mut seen = 0;
    loop {
        let from = usize::try_from(reader.buffer_position()).ok()?;
        let event = reader.read_event().ok()?;
        let to = usize::try_from(reader.buffer_position()).ok()?;
        match event {
            Event::Start(s) => {
                let name = local(&s);
                let depth = open.len();
                match &mut plan {
                    Some((_, at, found)) => *found |= name == "RelOp" && depth == *at + 1,
                    None if name == "QueryPlan" => plan = Some((from, depth, false)),
                    None => {}
                }
                open.push((name, raw.get(from..to)?));
            }
            Event::End(_) => {
                open.pop()?;
                let Some((start, depth, found)) = plan.filter(|(_, d, _)| *d == open.len()) else {
                    continue;
                };
                plan = None;
                if !found {
                    continue;
                }
                if seen < index {
                    seen += 1;
                    continue;
                }
                let root = open.first()?.1;
                let statement = open[..depth]
                    .iter()
                    .rev()
                    .find(|(n, _)| n.starts_with("Stmt"))?;
                let prefix = |tag: &str| {
                    let name = tag.trim_start_matches('<');
                    let name = &name[..name.find([' ', '>', '\n', '\r', '\t']).unwrap_or(0)];
                    name.rsplit_once(':').map(|(p, _)| format!("{p}:"))
                };
                let p = prefix(root).unwrap_or_default();
                return Some(format!(
                    "{root}<{p}BatchSequence><{p}Batch><{p}Statements>{}{}</{p}{}></{p}Statements>\
                     </{p}Batch></{p}BatchSequence></{p}{}>",
                    statement.1,
                    raw.get(start..to)?,
                    statement.0,
                    open.first()?.0,
                ));
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}
