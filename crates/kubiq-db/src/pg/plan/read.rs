//! Every format `EXPLAIN` writes, read into the JSON shape [`super::PgPlan`] reads
//! (`inbox-postgres-advanced.md` §11.6).
//!
//! A paste is cleaned first: the psql `QUERY PLAN` header, the `(n rows)` footer, the `+`
//! continuation marks, table borders and an `auto_explain` log head (pev2 `cleanupSource`). The
//! paste is then cut into chunks, one per plan the cleaning saw, and each chunk is read in its own
//! format. JSON goes to `serde_json`, XML to `quick-xml`, YAML to `serde-saphyr`, and text to
//! [`super::text`]. Every reader gives the same JSON objects (`{"Plan": …, "Planning Time": …}`),
//! so nothing after this module knows the source format.

use serde::Deserialize as _;
use serde_json::{Map, Number, Value};

use super::model::{MAX_JSON_DEPTH, json_depth};

/// The format of one `EXPLAIN` output.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Format {
    #[default]
    Json,
    Xml,
    Yaml,
    Text,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Json, Format::Xml, Format::Yaml, Format::Text];

    /// The word in a `*.pgplan.md` front matter, and in the UI.
    pub fn name(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Xml => "xml",
            Format::Yaml => "yaml",
            Format::Text => "text",
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        Format::ALL.into_iter().find(|f| f.name() == name.trim())
    }
}

/// The largest paste the readers take.
pub const MAX_PASTE: usize = 32 * 1024 * 1024;

/// The format of a cleaned chunk: `[` or `{` is JSON, `<` is XML, a `Node Type:` line is YAML,
/// anything else is text.
pub fn detect(chunk: &str) -> Format {
    let t = chunk.trim_start();
    if t.starts_with('[') || t.starts_with('{') {
        Format::Json
    } else if t.starts_with('<') {
        Format::Xml
    } else if t.lines().any(|l| {
        let l = l.trim_start().trim_start_matches("- ");
        l.starts_with("Node Type:")
    }) {
        Format::Yaml
    } else {
        Format::Text
    }
}

/// Read a paste: every plan it holds, as JSON objects, each with the format of the chunk it came
/// from. `format` overrides the detection for every chunk.
pub fn read(raw: &str, format: Option<Format>) -> Result<Vec<(Format, Value)>, String> {
    if raw.len() > MAX_PASTE {
        return Err(format!("the plan is larger than {} MiB", MAX_PASTE >> 20));
    }
    let chunks = chunks(raw);
    let mut plans = Vec::new();
    let mut error = None;
    for chunk in &chunks {
        let f = format.unwrap_or_else(|| detect(chunk));
        let read = match f {
            Format::Json => read_json(chunk),
            Format::Xml => read_xml(chunk),
            Format::Yaml => read_yaml(chunk),
            Format::Text => super::text::read_text(chunk),
        };
        match read {
            Ok(found) => plans.extend(found.into_iter().map(|v| (f, v))),
            Err(e) => {
                error.get_or_insert(e);
            }
        }
    }
    if plans.is_empty() {
        return Err(error.unwrap_or_else(|| "no plan in the text".into()));
    }
    Ok(plans)
}

// ── cleaning ───────────────────────────────────────────────────────────────────────────────────

const BORDERS: [char; 3] = ['|', '│', '║'];

/// A line made of border characters only: `+----+`, `----`, `├──┤`, `╚══╝`.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 3
        && t.chars().any(|c| matches!(c, '-' | '─' | '═'))
        && t.chars()
            .all(|c| "-─═+├┤╟╢╠╣╞╡└┘╚╝┌┐╔╗┼╪╫╬┬┴╤╧╥╨ |│║".contains(c))
}

/// `(67 rows)`, `(1 row)`, `(8 lignes)`.
fn is_row_count(line: &str) -> bool {
    let t = line.trim();
    let Some(inner) = t.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return false;
    };
    let mut words = inner.split_whitespace();
    let number = words
        .next()
        .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
    let word = words
        .next()
        .is_some_and(|w| w.chars().all(char::is_alphabetic));
    number && word && words.next().is_none()
}

/// An `auto_explain` head: `… LOG:  duration: 68.307 ms  plan:`. What follows `plan:` on the
/// same line, if anything.
fn log_head(line: &str) -> Option<&str> {
    let at = line.find("duration: ")?;
    let rest = &line[at..];
    let plan = rest.find(" plan:")?;
    Some(rest[plan + " plan:".len()..].trim())
}

/// One whole cell copied from a grid as CSV: `"…"` with every inner quote doubled.
fn unquote_cell(raw: &str) -> Option<String> {
    let t = raw.trim();
    let inner = t.strip_prefix('"')?.strip_suffix('"')?;
    if !inner.contains('\n') {
        return None;
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if chars.peek() != Some(&'"') {
                return None;
            }
            chars.next();
        }
        out.push(c);
    }
    Some(out)
}

/// Clean one line of a paste: the frame `| … |`, and a `+` continuation mark. In psql's aligned
/// output (`marks`), the longest line has its `+` with no space before it.
fn clean_line(line: &str, marks: bool) -> String {
    let mut l = line.trim_end_matches('\r').trim_end();
    if let Some(first) = l.chars().next()
        && BORDERS.contains(&first)
        && l.len() > first.len_utf8()
        && l.ends_with(first)
    {
        l = &l[first.len_utf8()..l.len() - first.len_utf8()];
    } else if let Some(last) = l.chars().last()
        && BORDERS.contains(&last)
        && l.chars().nth_back(1).is_some_and(char::is_whitespace)
    {
        l = &l[..l.len() - last.len_utf8()];
    }
    let l = l.trim_end();
    if let Some(head) = l.strip_suffix('+')
        && (marks || head.ends_with(char::is_whitespace))
    {
        return head.trim_end().to_string();
    }
    l.replace('↵', "\n")
}

/// The fields of each record of a CSV text: `,` between fields, a field in `"…"` with each inner
/// quote doubled, and a line break outside quotes between records.
fn csv_records(raw: &str) -> Vec<Vec<String>> {
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match (quoted, c) {
            (true, '"') if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            (true, '"') => quoted = false,
            (true, _) => field.push(c),
            (false, '"') => quoted = true,
            (false, ',') => record.push(std::mem::take(&mut field)),
            (false, '\n') => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
            }
            (false, '\r') => {}
            (false, _) => field.push(c),
        }
    }
    if !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records
}

/// The plans of a PostgreSQL `csvlog` (`log_destination = csvlog`): the message field of each
/// record that is an `auto_explain` entry, after its `duration: … plan:` head. `None` when the
/// text holds no such field.
fn csv_log(raw: &str) -> Option<Vec<String>> {
    if !raw.contains(",\"duration: ") {
        return None;
    }
    let plans: Vec<String> = csv_records(raw)
        .into_iter()
        .flatten()
        .filter(|f| f.starts_with("duration: "))
        .filter_map(|f| log_head(&f).map(str::to_string))
        .filter(|plan| !plan.is_empty())
        .collect();
    (!plans.is_empty()).then_some(plans)
}

/// Cut a paste into chunks, one per plan the cleaning can see: a psql header or footer ends one,
/// an `auto_explain` head starts one. The lines between two log entries that are not a plan are
/// left out. A `csvlog` gives one chunk for each `auto_explain` record.
pub fn chunks(raw: &str) -> Vec<String> {
    if let Some(plans) = csv_log(raw) {
        return plans;
    }
    let owned;
    let raw = match unquote_cell(raw) {
        Some(inner) => {
            owned = inner;
            owned.as_str()
        }
        None => raw,
    };
    // psql marks a cell's line breaks with `+`: two such lines say the paste is psql output.
    let marks = raw
        .split('\n')
        .filter(|l| {
            let l = l.trim_end_matches(['\r', '|', '│', '║']).trim_end();
            l.ends_with(" +")
        })
        .nth(1)
        .is_some();
    let mut out = Vec::new();
    let mut cur = String::new();
    // Inside a log: `Some(true)` while the lines belong to a plan.
    let mut log: Option<bool> = None;
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if !cur.trim().is_empty() {
            out.push(std::mem::take(cur));
        }
        cur.clear();
    };
    for line in raw.split('\n') {
        if let Some(rest) = log_head(line) {
            flush(&mut cur, &mut out);
            log = Some(true);
            if !rest.is_empty() {
                cur.push_str(rest);
                cur.push('\n');
            }
            continue;
        }
        if let Some(inside) = log {
            // A log entry's plan lines start with a tab; the next entry does not.
            let continues = line.starts_with(char::is_whitespace) || line.trim().is_empty();
            if !(inside && continues) {
                if inside {
                    flush(&mut cur, &mut out);
                }
                log = Some(false);
                continue;
            }
        }
        let trimmed = line.trim();
        if is_rule(line) || is_row_count(line) {
            if is_row_count(line) {
                flush(&mut cur, &mut out);
            }
            continue;
        }
        let cleaned = clean_line(line, marks);
        if cleaned.trim() == "QUERY PLAN" || trimmed == "QUERY PLAN" {
            flush(&mut cur, &mut out);
            continue;
        }
        cur.push_str(&cleaned);
        cur.push('\n');
    }
    flush(&mut cur, &mut out);
    out
}

// ── JSON ───────────────────────────────────────────────────────────────────────────────────────

/// Every plan object in a JSON chunk: the arrays `EXPLAIN` returns, one after the other, or bare
/// objects.
fn read_json(chunk: &str) -> Result<Vec<Value>, String> {
    if json_depth(chunk) > MAX_JSON_DEPTH {
        return Err(format!(
            "plan is nested deeper than {MAX_JSON_DEPTH} JSON levels"
        ));
    }
    let mut de = serde_json::Deserializer::from_str(chunk.trim());
    de.disable_recursion_limit();
    let mut out = Vec::new();
    loop {
        match Value::deserialize(&mut de) {
            Ok(v) => plans_of(v, &mut out),
            Err(e) if e.is_eof() && !out.is_empty() => break,
            Err(e) => return Err(format!("plan is not JSON: {e}")),
        }
    }
    Ok(out)
}

/// The plan objects in one value: an array's items, or the object itself.
fn plans_of(v: Value, out: &mut Vec<Value>) {
    match v {
        Value::Array(items) => {
            for item in items {
                plans_of(item, out);
            }
        }
        Value::Object(map) if map.contains_key("Plan") => out.push(Value::Object(map)),
        _ => {}
    }
}

// ── YAML ───────────────────────────────────────────────────────────────────────────────────────

/// A YAML chunk, read under limits: a pasted plan is untrusted text, so nesting, node count and
/// alias expansion are bounded (an alias bomb fails, it does not expand).
fn read_yaml(chunk: &str) -> Result<Vec<Value>, String> {
    let mut budget = serde_saphyr::Budget::default();
    budget.max_depth = MAX_JSON_DEPTH;
    budget.max_aliases = 1_000;
    let mut options = serde_saphyr::Options::default();
    options.budget = Some(budget);
    options.alias_limits.max_total_replayed_events = 100_000;
    let v: Value = serde_saphyr::from_str_with_options(chunk, options)
        .map_err(|e| format!("plan is not YAML: {}", first_line(&e.to_string())))?;
    let mut out = Vec::new();
    plans_of(drop_nulls(v), &mut out);
    if out.is_empty() {
        return Err("no plan in the YAML".into());
    }
    Ok(out)
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s)
}

/// YAML writes an empty list as nothing (`Triggers:`), which reads as null. JSON never holds one.
fn drop_nulls(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k, drop_nulls(v)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(drop_nulls).collect()),
        other => other,
    }
}

// ── XML ────────────────────────────────────────────────────────────────────────────────────────

/// The JSON keys whose XML tag is not the key with `-` for each space: PostgreSQL writes every
/// character outside `[A-Za-z0-9-_.]` as `-`.
const DASHED_KEYS: &[&str] = &[
    "I/O Read Time",
    "I/O Write Time",
    "Shared I/O Read Time",
    "Shared I/O Write Time",
    "Local I/O Read Time",
    "Local I/O Write Time",
    "Temp I/O Read Time",
    "Temp I/O Write Time",
    "One-Time Filter",
    "Full-sort Groups",
    "Pre-sorted Groups",
];

/// The tags whose children are a list (each child one item), even with one child or none.
const LIST_TAGS: &[&str] = &[
    "Plans",
    "Workers",
    "Triggers",
    "Grouping-Sets",
    "Group-Keys",
];

/// The JSON key of an XML tag.
fn json_key(tag: &str) -> String {
    DASHED_KEYS
        .iter()
        .find(|k| {
            k.chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || "-_.".contains(c) {
                        c
                    } else {
                        '-'
                    }
                })
                .eq(tag.chars())
        })
        .map_or_else(|| tag.replace('-', " "), |k| k.to_string())
}

/// One XML element, read.
#[derive(Default)]
struct Element {
    tag: String,
    text: String,
    children: Vec<Element>,
}

/// A leaf's text as a JSON value: a boolean, a number, or the text.
fn scalar(text: &str) -> Value {
    let t = text.trim();
    match t {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    let numeric = !t.is_empty()
        && t.chars().all(|c| c.is_ascii_digit() || "-+.eE".contains(c))
        && t.chars().any(|c| c.is_ascii_digit());
    if numeric {
        if let Ok(i) = t.parse::<i64>() {
            return Value::Number(i.into());
        }
        if let Some(n) = t.parse::<f64>().ok().and_then(Number::from_f64) {
            return Value::Number(n);
        }
    }
    Value::String(t.to_string())
}

fn object(e: &Element) -> Map<String, Value> {
    let mut map = Map::new();
    for c in &e.children {
        let key = json_key(&c.tag);
        let value = if key == "Settings" {
            // A setting's name is the tag, and its value stays text, as in JSON.
            Value::Object(
                c.children
                    .iter()
                    .map(|s| (s.tag.clone(), Value::String(s.text.trim().to_string())))
                    .collect(),
            )
        } else {
            value(c)
        };
        map.insert(key, value);
    }
    map
}

fn value(e: &Element) -> Value {
    let items = !e.children.is_empty() && e.children.iter().all(|c| c.tag == "Item");
    if LIST_TAGS.contains(&e.tag.as_str()) || items {
        return Value::Array(
            e.children
                .iter()
                .map(|c| match c.children.is_empty() {
                    // An item is text, as in JSON (`Output`, `Sort Key`), never a number.
                    true if c.tag == "Item" => Value::String(c.text.trim().to_string()),
                    true => scalar(&c.text),
                    false if c.children.iter().all(|i| i.tag == "Item") => value(c),
                    false => Value::Object(object(c)),
                })
                .collect(),
        );
    }
    if e.children.is_empty() {
        scalar(&e.text)
    } else {
        Value::Object(object(e))
    }
}

/// Every `<Query>` in an XML chunk, as a plan object.
fn read_xml(chunk: &str) -> Result<Vec<Value>, String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(chunk.trim());
    let mut stack: Vec<Element> = vec![Element::default()];
    let bad = |e: &dyn std::fmt::Display| format!("plan is not XML: {e}");
    loop {
        match reader.read_event().map_err(|e| bad(&e))? {
            Event::Start(s) => {
                if stack.len() > MAX_JSON_DEPTH {
                    return Err(format!(
                        "plan is nested deeper than {MAX_JSON_DEPTH} XML levels"
                    ));
                }
                let tag = AsRef::<str>::as_ref(&s.local_name()).to_string();
                stack.push(Element {
                    tag,
                    ..Element::default()
                });
            }
            Event::Empty(s) => {
                let tag = AsRef::<str>::as_ref(&s.local_name()).to_string();
                if let Some(top) = stack.last_mut() {
                    top.children.push(Element {
                        tag,
                        ..Element::default()
                    });
                }
            }
            Event::End(_) => {
                let done = stack.pop().ok_or_else(|| bad(&"unbalanced tags"))?;
                let parent = stack.last_mut().ok_or_else(|| bad(&"unbalanced tags"))?;
                parent.children.push(done);
            }
            Event::Text(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(r) => {
                let entity = format!("&{};", &*r.xml10_content());
                let text = quick_xml::escape::unescape(&entity).map_err(|e| bad(&e))?;
                if let Some(top) = stack.last_mut() {
                    top.text.push_str(&text);
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let root = stack
        .pop()
        .filter(|_| stack.is_empty())
        .ok_or_else(|| bad(&"unclosed tags"))?;
    let mut out = Vec::new();
    collect_queries(&root, &mut out);
    if out.is_empty() {
        return Err("no plan in the XML".into());
    }
    Ok(out)
}

fn collect_queries(e: &Element, out: &mut Vec<Value>) {
    for c in &e.children {
        if c.tag == "Query" {
            out.push(Value::Object(object(c)));
        } else {
            collect_queries(c, out);
        }
    }
}
