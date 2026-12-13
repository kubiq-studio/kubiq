//! Literal redaction (`inbox-postgres-advanced.md` §12.2): the string and number literals of a
//! statement and of its plan, replaced by `$n` placeholders before the text leaves the window.
//!
//! A plan holds literals only in its expressions (`Filter`, `Index Cond`, `Output`, …), and its
//! figures (costs, rows, times) are numbers too, so only the value of an expression field is
//! redacted. The plan keeps its format: the reader works line by line on the text, JSON, YAML and
//! XML that `EXPLAIN` writes. A one-line JSON plan is pretty-printed first. One literal gets one
//! placeholder everywhere, and the numbering starts after the highest `$n` already in the text.

use std::collections::HashMap;

use super::read::{Format, detect};

/// The fields whose value is an SQL expression, or a list of them.
const EXPRESSIONS: &[&str] = &[
    "Filter",
    "Index Cond",
    "Recheck Cond",
    "Hash Cond",
    "Merge Cond",
    "Join Filter",
    "One-Time Filter",
    "TID Cond",
    "Run Condition",
    "Cache Key",
    "Output",
    "Sort Key",
    "Presorted Key",
    "Group Key",
    "Group Keys",
    "Hash Key",
    "Hash Keys",
    "Order By",
    "Function Call",
    "Table Function Call",
    "Sampling Parameters",
    "Repeatable Seed",
    "Query Text",
];

/// Replaces literals, one placeholder for each distinct literal.
pub struct Redactor {
    seen: HashMap<String, usize>,
    next: usize,
}

/// Redact a statement and its plan together, so a literal gets the same placeholder in both.
pub fn redact(sql: &str, plan: &str) -> (String, String) {
    let mut r = Redactor::new(&[sql, plan]);
    (r.expression(sql), r.plan(plan))
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

impl Redactor {
    /// A redactor whose first placeholder follows the highest `$n` in `texts`.
    pub fn new(texts: &[&str]) -> Self {
        let mut top = 0;
        for t in texts {
            let mut rest = *t;
            while let Some(at) = rest.find('$') {
                rest = &rest[at + 1..];
                let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
                top = top.max(digits.parse::<usize>().unwrap_or(0));
            }
        }
        Self {
            seen: HashMap::new(),
            next: top + 1,
        }
    }

    fn placeholder(&mut self, literal: &str) -> String {
        let n = match self.seen.get(literal) {
            Some(n) => *n,
            None => {
                let n = self.next;
                self.next += 1;
                self.seen.insert(literal.to_string(), n);
                n
            }
        };
        format!("${n}")
    }

    /// One SQL text: every `'…'` literal and every number that is not part of a name, a `$n`
    /// parameter or a `SubPlan n` / `InitPlan n` reference. Quoted names and `--` comments are
    /// copied as they are.
    pub fn expression(&mut self, s: &str) -> String {
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            match c {
                '\\' => {
                    out.push(c);
                    if let Some(n) = chars.get(i + 1) {
                        out.push(*n);
                    }
                    i += 2;
                }
                '-' if chars.get(i + 1) == Some(&'-') => {
                    while i < chars.len() && chars[i] != '\n' {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
                '"' => {
                    out.push(c);
                    i += 1;
                    while i < chars.len() {
                        out.push(chars[i]);
                        i += 1;
                        if chars[i - 1] == '"' {
                            break;
                        }
                    }
                }
                '\'' => {
                    let start = i;
                    i += 1;
                    while i < chars.len() {
                        if chars[i] == '\'' {
                            if chars.get(i + 1) == Some(&'\'') {
                                i += 2;
                                continue;
                            }
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                    let literal: String = chars[start..i].iter().collect();
                    out.push_str(&self.placeholder(&literal));
                }
                '$' => {
                    out.push(c);
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
                _ if c.is_ascii_digit()
                    && !out.chars().last().is_some_and(|p| ident(p) || p == '.') =>
                {
                    let start = i;
                    while i < chars.len()
                        && (chars[i].is_ascii_digit()
                            || chars[i] == '.'
                            || ((chars[i] == 'e' || chars[i] == 'E')
                                && chars.get(i + 1).is_some_and(|n| {
                                    n.is_ascii_digit() || *n == '-' || *n == '+'
                                })))
                    {
                        if matches!(chars[i], 'e' | 'E') {
                            i += 1;
                        }
                        i += 1;
                    }
                    let literal: String = chars[start..i].iter().collect();
                    let word = out.trim_end().rsplit(' ').next().unwrap_or("");
                    let reference = word.ends_with("SubPlan") || word.ends_with("InitPlan");
                    if reference || chars.get(i).is_some_and(|n| ident(*n)) {
                        out.push_str(&literal);
                    } else {
                        out.push_str(&self.placeholder(&literal));
                    }
                }
                _ => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        out
    }

    /// A value: a quoted JSON or YAML string, or a JSON list of them, is redacted inside its
    /// quotes. Anything else is an expression.
    fn value(&mut self, v: &str) -> String {
        let t = v.trim_start();
        let lead = &v[..v.len() - t.len()];
        if !(t.starts_with('"') || t.starts_with('[')) {
            return format!("{lead}{}", self.expression(t));
        }
        let mut out = String::from(lead);
        let mut rest = t;
        while let Some(open) = rest.find('"') {
            out.push_str(&rest[..=open]);
            let inner = &rest[open + 1..];
            let mut end = inner.len();
            let mut escaped = false;
            for (i, c) in inner.char_indices() {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            out.push_str(&self.expression(&inner[..end]));
            rest = &inner[end..];
            if let Some(close) = rest.strip_prefix('"') {
                out.push('"');
                rest = close;
            }
        }
        out.push_str(rest);
        out
    }

    /// One plan, in the format `EXPLAIN` wrote it.
    pub fn plan(&mut self, raw: &str) -> String {
        let pretty;
        let raw = if detect(raw) == Format::Json && raw.trim().lines().count() < 3 {
            pretty = serde_json::from_str::<serde_json::Value>(raw.trim())
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok());
            pretty.as_deref().unwrap_or(raw)
        } else {
            raw
        };
        let mut out = String::with_capacity(raw.len());
        let mut in_list = false;
        for line in raw.split_inclusive('\n') {
            let body = line.trim_end_matches(['\n', '\r']);
            let end = &line[body.len()..];
            let t = body.trim_start();
            if in_list {
                let item = (t.starts_with('"') && !t.contains("\": "))
                    || t.starts_with('[')
                    || t.starts_with("- ")
                    || t.starts_with("<Item>");
                if item {
                    let lead = &body[..body.len() - t.len()];
                    out.push_str(lead);
                    match t.strip_prefix("- ") {
                        Some(rest) => {
                            out.push_str("- ");
                            out.push_str(&self.value(rest));
                        }
                        None => out.push_str(&self.value(t)),
                    }
                    out.push_str(end);
                    continue;
                }
                in_list = false;
            }
            match expression_at(body) {
                Some(at) => {
                    let rest = &body[at..];
                    let r = rest.trim();
                    in_list = r.is_empty() || r == "[" || r.ends_with('>') && !r.contains("</");
                    out.push_str(&body[..at]);
                    out.push_str(&self.value(rest));
                }
                None => out.push_str(body),
            }
            out.push_str(end);
        }
        out
    }
}

/// Where the value of an expression field starts on a plan line, in any format: `Filter: …`
/// (text, YAML), `"Filter": …` (JSON) or `<Filter>…` (XML).
fn expression_at(line: &str) -> Option<usize> {
    let t = line.trim_start();
    let lead = line.len() - t.len();
    let (t, lead) = match t.strip_prefix("- ") {
        Some(rest) => (rest, lead + 2),
        None => (t, lead),
    };
    for key in EXPRESSIONS {
        let xml = format!("<{}>", key.replace(' ', "-"));
        for form in [format!("{key}:"), format!("\"{key}\":"), xml] {
            if t.starts_with(form.as_str()) {
                return Some(lead + form.len());
            }
        }
    }
    None
}
