//! Block-style YAML text for a value. `block` allows `|` scalars for text with line breaks.

use serde_yaml::{Mapping, Value};

/// The top-level keys Bruno puts a blank line before.
pub(crate) const SPACED: &[&str] = &[
    "info",
    "http",
    "graphql",
    "grpc",
    "websocket",
    "runtime",
    "settings",
    "examples",
    "docs",
    "request",
];

/// A whole file.
pub(crate) fn document(map: &Mapping) -> String {
    let mut lines: Vec<String> = Vec::new();
    for (key, value) in map {
        if !lines.is_empty() && key.as_str().is_some_and(|k| SPACED.contains(&k)) {
            lines.push(String::new());
        }
        lines.extend(entry(key, value, 0, true));
    }
    lines.push(String::new());
    lines.join("\n")
}

/// `key: value` at `indent`, one string for each line.
pub(crate) fn entry(key: &Value, value: &Value, indent: usize, block: bool) -> Vec<String> {
    let head = format!("{}{}:", " ".repeat(indent), scalar(key));
    node(head, value, indent, block)
}

/// `- value` with the dash at `indent`.
pub(crate) fn item(value: &Value, indent: usize, block: bool) -> Vec<String> {
    let pad = " ".repeat(indent);
    match value {
        Value::Mapping(map) if !map.is_empty() => {
            let mut lines: Vec<String> = map
                .iter()
                .flat_map(|(k, v)| entry(k, v, indent + 2, block))
                .collect();
            lines[0].replace_range(indent..indent + 1, "-");
            lines
        }
        Value::Sequence(list) if !list.is_empty() => {
            let mut lines = vec![format!("{pad}-")];
            lines.extend(list.iter().flat_map(|v| item(v, indent + 2, block)));
            lines
        }
        other => node(format!("{pad}-"), other, indent, block),
    }
}

fn node(head: String, value: &Value, indent: usize, block: bool) -> Vec<String> {
    match value {
        Value::Mapping(map) if !map.is_empty() => {
            let mut lines = vec![head];
            lines.extend(map.iter().flat_map(|(k, v)| entry(k, v, indent + 2, block)));
            lines
        }
        Value::Sequence(list) if !list.is_empty() => {
            let mut lines = vec![head];
            lines.extend(list.iter().flat_map(|v| item(v, indent + 2, block)));
            lines
        }
        Value::String(s) if block && literal_fits(s) => literal(head, s, indent + 2),
        Value::Tagged(tagged) => node(
            format!("{head} {}", tagged.tag),
            &tagged.value,
            indent,
            block,
        ),
        other => vec![format!("{head} {}", scalar(other))],
    }
}

fn literal_fits(s: &str) -> bool {
    s.contains('\n')
        && !s.ends_with("\n\n")
        && !s.trim_matches('\n').is_empty()
        && !s.chars().any(|c| c != '\n' && c != '\t' && unprintable(c))
}

fn literal(head: String, s: &str, indent: usize) -> Vec<String> {
    let (body, chomp) = match s.strip_suffix('\n') {
        Some(body) => (body, ""),
        None => (s, "-"),
    };
    // Text that starts with blank space needs the indentation said.
    let first = body.split('\n').find(|line| !line.is_empty()).unwrap_or("");
    let indicator = if first.starts_with([' ', '\t']) || body.starts_with('\n') {
        "2"
    } else {
        ""
    };
    let mut lines = vec![format!("{head} |{indicator}{chomp}")];
    let pad = " ".repeat(indent);
    lines.extend(body.split('\n').map(|line| {
        if line.is_empty() {
            String::new()
        } else {
            format!("{pad}{line}")
        }
    }));
    lines
}

fn unprintable(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{feff}' | '\u{fffe}' | '\u{ffff}'
        )
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if plain_fits(s) => s.clone(),
        Value::String(s) => quoted(s),
        Value::Sequence(_) => "[]".to_string(),
        Value::Mapping(_) => "{}".to_string(),
        Value::Tagged(tagged) => format!("{} {}", tagged.tag, scalar(&tagged.value)),
    }
}

fn plain_fits(s: &str) -> bool {
    let Some(first) = s.chars().next() else {
        return false;
    };
    if "-?:,[]{}#&*!|>'\"%@` ".contains(first)
        || s.ends_with([' ', ':'])
        || s.contains(": ")
        || s.contains(" #")
        || s.chars().any(unprintable)
    {
        return false;
    }
    // What YAML 1.1 reads as a boolean, and anything that starts as a number does.
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "y" | "n" | "yes" | "no" | "on" | "off" | "true" | "false" | "null" | "~"
    ) {
        return false;
    }
    if (first.is_ascii_digit() || matches!(first, '+' | '.'))
        && s.chars().all(|c| c.is_ascii_hexdigit() || "+-._:xXoOinfaN".contains(c))
        // A version like 1.0.0 is text to every reader.
        && s.matches('.').count() < 2
    {
        return false;
    }
    matches!(serde_yaml::from_str::<Value>(s), Ok(Value::String(read)) if read == s)
}

fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if unprintable(c) => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
