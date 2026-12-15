//! Literal redaction for a T-SQL statement and its showplan: each literal becomes a `$n`
//! placeholder, the same one everywhere.
//!
//! The reader is made for T-SQL, not shared with PostgreSQL's: `[it's]` is a name, `N'…'` and
//! `$12.50` are literals. A `"…"` can be a name or a string (`QUOTED_IDENTIFIER`), so it is
//! treated as a literal: a name is lost, a string is never kept. In the XML:
//!
//! - an attribute that holds a T-SQL expression ([`EXPRESSIONS`]) has its literals replaced
//! - an attribute that holds one value ([`VALUES`]) becomes one placeholder
//! - any other attribute with a `'` or a `"` is read as an expression
//! - free content is dropped: text between the tags, a comment, a processing instruction and
//!   `InternalInfo`

use std::collections::HashMap;

use quick_xml::events::Event;
use quick_xml::events::attributes::Attribute;
use quick_xml::{Reader, Writer};

use super::xml::local;

const EXPRESSIONS: &[&str] = &[
    "StatementText",
    "ParameterizedText",
    "ScalarString",
    "Expression",
    "QueryStoreStatementHintText",
];

/// `RemoteQuery` is here because it is written in the linked server's dialect, not in T-SQL.
const VALUES: &[&str] = &[
    "ConstValue",
    "ParameterCompiledValue",
    "ParameterRuntimeValue",
    "RemoteQuery",
];

#[derive(Default)]
struct Redactor {
    seen: HashMap<String, usize>,
}

fn name_start(c: char) -> bool {
    c.is_alphabetic() || matches!(c, '_' | '@' | '#')
}

fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '@' | '#' | '$')
}

impl Redactor {
    fn placeholder(&mut self, literal: &str) -> String {
        let next = self.seen.len() + 1;
        let n = *self.seen.entry(literal.to_string()).or_insert(next);
        format!("${n}")
    }

    /// One value, whole. `NULL` is not a literal worth hiding.
    fn value(&mut self, v: &str) -> String {
        let core = v.trim().trim_matches(['(', ')']);
        if core.is_empty() || core.eq_ignore_ascii_case("null") {
            return v.to_string();
        }
        let core = match core.strip_prefix(['N', 'n']) {
            Some(rest) if rest.starts_with('\'') => rest,
            _ => core,
        };
        self.placeholder(core)
    }

    /// One T-SQL text. A literal the text ends inside (the server cuts a long statement) is
    /// replaced to the end.
    fn expression(&mut self, s: &str) -> String {
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        // The index past a quoted run that starts at `i`, where a doubled `close` is one.
        let quoted = |from: usize, close: char| {
            let mut k = from + 1;
            while k < chars.len() {
                if chars[k] == close {
                    if chars.get(k + 1) == Some(&close) {
                        k += 2;
                        continue;
                    }
                    return k + 1;
                }
                k += 1;
            }
            chars.len()
        };
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            match c {
                '-' if next == Some('-') => {
                    out.push_str("--");
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if next == Some('*') => {
                    let mut depth = 0usize;
                    while i < chars.len() {
                        match (chars[i], chars.get(i + 1)) {
                            ('/', Some('*')) => {
                                depth += 1;
                                i += 2;
                            }
                            ('*', Some('/')) => {
                                depth -= 1;
                                i += 2;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => i += 1,
                        }
                    }
                    out.push_str("/* */");
                }
                '[' => {
                    let end = quoted(i, ']');
                    out.extend(&chars[i..end]);
                    i = end;
                }
                '\'' | '"' => {
                    let end = quoted(i, c);
                    let text: String = chars[i..end].iter().collect();
                    out.push_str(&self.placeholder(&text));
                    i = end;
                }
                'N' | 'n' if next == Some('\'') => i += 1,
                _ if name_start(c) => {
                    while i < chars.len() && name_char(chars[i]) {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
                // `$action`, `$partition`: a name. `$12.50` is money.
                '$' if next.is_some_and(char::is_alphabetic) => {
                    out.push(c);
                    i += 1;
                }
                _ if c.is_numeric()
                    || (matches!(c, '.' | '$') && next.is_some_and(char::is_numeric)) =>
                {
                    let start = i;
                    i += 1;
                    while i < chars.len() {
                        let exponent = matches!(chars[i], '+' | '-')
                            && matches!(chars[i - 1], 'e' | 'E')
                            && chars[start..i - 1].iter().all(|c| !c.is_alphabetic())
                            && chars.get(i + 1).is_some_and(char::is_ascii_digit);
                        if !(chars[i].is_alphanumeric() || chars[i] == '.' || exponent) {
                            break;
                        }
                        i += 1;
                    }
                    let text: String = chars[start..i].iter().collect();
                    out.push_str(&self.placeholder(&text));
                }
                _ => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        out
    }

    fn attribute(&mut self, name: &str, value: &str) -> String {
        if VALUES.contains(&name) {
            self.value(value)
        } else if EXPRESSIONS.contains(&name) || value.contains(['\'', '"']) {
            self.expression(value)
        } else {
            value.to_string()
        }
    }

    fn xml(&mut self, raw: &str) -> Result<String, String> {
        let bad = |e: &dyn std::fmt::Display| format!("the showplan is not XML: {e}");
        let mut reader = Reader::from_str(raw);
        let mut writer = Writer::new(Vec::new());
        // the depth inside an `InternalInfo`
        let mut dropped = 0usize;
        loop {
            let event = reader.read_event().map_err(|e| bad(&e))?;
            let event = match event {
                Event::Eof => break,
                Event::Start(_) if dropped > 0 => {
                    dropped += 1;
                    continue;
                }
                Event::End(_) if dropped > 0 => {
                    dropped -= 1;
                    continue;
                }
                _ if dropped > 0 => continue,
                Event::Start(s) if local(&s) == "InternalInfo" => {
                    dropped = 1;
                    continue;
                }
                Event::Empty(s) if local(&s) == "InternalInfo" => continue,
                Event::Start(ref s) | Event::Empty(ref s) => {
                    let mut tag = s.to_owned();
                    tag.clear_attributes();
                    for a in s.attributes() {
                        let a = a.map_err(|e| bad(&e))?;
                        let value = a
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .map_err(|e| bad(&e))?;
                        let redacted = self.attribute(a.key.0, &value);
                        tag.push_attribute(Attribute {
                            key: a.key,
                            value: if redacted == *value {
                                a.value.clone()
                            } else {
                                escape(&redacted).into()
                            },
                        });
                    }
                    if matches!(event, Event::Start(_)) {
                        Event::Start(tag)
                    } else {
                        Event::Empty(tag)
                    }
                }
                Event::Text(t) if !t.trim().is_empty() => continue,
                Event::GeneralRef(_)
                | Event::CData(_)
                | Event::Comment(_)
                | Event::PI(_)
                | Event::DocType(_) => continue,
                event => event,
            };
            writer.write_event(event).map_err(|e| bad(&e))?;
        }
        String::from_utf8(writer.into_inner()).map_err(|e| bad(&e))
    }
}

/// An attribute value as XML, its line breaks kept as the server writes them.
fn escape(text: &str) -> String {
    quick_xml::escape::escape(text)
        .replace('\r', "&#xd;")
        .replace('\n', "&#xa;")
        .replace('\t', "&#x9;")
}

/// What stands for a plan that cannot be redacted. It names no reason: the XML reader's message
/// can quote the text.
pub const LEFT_OUT: &str = "The plan cannot be read, so it was not redacted. It is left out.";

/// Redact a statement and its showplan together. The text before the showplan goes. A showplan
/// that does not read comes back as [`LEFT_OUT`], never as it was.
pub fn redact(sql: &str, plan: &str) -> (String, String) {
    let mut r = Redactor::default();
    let sql = r.expression(sql);
    let out = r
        .xml(super::xml::document(plan).unwrap_or(plan))
        .unwrap_or_default();
    if out.trim().is_empty() && !plan.trim().is_empty() {
        return (sql, LEFT_OUT.into());
    }
    (sql, out)
}
