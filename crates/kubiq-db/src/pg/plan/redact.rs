//! Literal redaction (`inbox-postgres-advanced.md` §12.2): the string and number literals of a
//! statement and of its plan, replaced by `$n` placeholders before the text leaves the window.
//!
//! A plan holds literals only in its expressions (`Filter`, `Index Cond`, `Output`, …), and its
//! figures (costs, rows, times) are numbers too, so only the value of an expression field is
//! redacted. The plan keeps its format: the reader works line by line on the text, JSON, YAML and
//! XML that `EXPLAIN` writes. A one-line JSON plan is pretty-printed first. One literal gets one
//! placeholder everywhere, and the numbering starts after the highest `$n` already in the text.
//! A value that ends inside a literal, a quoted name or a comment takes the next lines with it
//! until that closes, so a literal with a line break is one placeholder.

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
    "Conflict Filter",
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
    "Remote SQL",
];

/// Replaces literals, one placeholder for each distinct literal.
pub struct Redactor {
    seen: HashMap<String, usize>,
    next: usize,
}

/// Redact a statement and its plan together, so a literal gets the same placeholder in both.
/// A showplan and its T-SQL go to [`crate::mssql::plan::redact`]. So does any other text that
/// names `ShowPlanXML`, unless it is a PostgreSQL plan with that word in a literal.
pub fn redact(sql: &str, plan: &str) -> (String, String) {
    if crate::mssql::plan::is_showplan(plan)
        || (plan.contains("ShowPlanXML") && super::read::read(plan, None).is_err())
    {
        return crate::mssql::plan::redact::redact(sql, plan);
    }
    let mut r = Redactor::new(&[sql, plan]);
    (r.expression(sql), r.plan(plan))
}

fn ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The index just past the `tag` that starts at or after `from`, or the end of `chars`.
fn past(chars: &[char], from: usize, tag: &[char]) -> (usize, bool) {
    let mut k = from;
    while k + tag.len() <= chars.len() {
        if chars[k..k + tag.len()] == *tag {
            return (k + tag.len(), true);
        }
        k += 1;
    }
    (chars.len(), false)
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

    /// One SQL text: every `'…'`, `E'…'` and `$tag$…$tag$` literal and every number (decimal,
    /// `0x`, `0o`, `0b`, with `_`) that is not part of a name, a `$n` parameter or a `SubPlan n` /
    /// `InitPlan n` reference. Quoted names are copied. A comment keeps its marks and loses its
    /// words.
    pub fn expression(&mut self, s: &str) -> String {
        self.scan(s, true).0
    }

    /// [`Self::expression`] when `emit`, else only the scan. Answers the text and whether it ends
    /// inside a literal, a quoted name or a comment.
    fn scan(&mut self, s: &str, emit: bool) -> (String, bool) {
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut open = false;
        let mut i = 0;
        let literal = |me: &mut Self, out: &mut String, text: String| {
            if emit {
                out.push_str(&me.placeholder(&text));
            } else {
                out.push_str(&text);
            }
        };
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            open = false;
            match c {
                '\\' => {
                    out.push(c);
                    if let Some(n) = next {
                        out.push(n);
                    }
                    i += 2;
                }
                '-' if next == Some('-') => {
                    out.push_str("--");
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                }
                '/' if next == Some('*') => {
                    let mut depth = 0usize;
                    while i < chars.len() {
                        if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                            depth += 1;
                            i += 2;
                        } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        } else {
                            i += 1;
                        }
                    }
                    open = depth > 0;
                    out.push_str("/* */");
                }
                '"' => {
                    out.push(c);
                    i += 1;
                    open = true;
                    while i < chars.len() {
                        out.push(chars[i]);
                        i += 1;
                        if chars[i - 1] == '"' {
                            open = false;
                            break;
                        }
                    }
                }
                '\'' => {
                    // `E'…'` takes backslash escapes, and the `E` goes with the literal.
                    let mut tail = out.chars().rev();
                    let escapes = tail.next().is_some_and(|p| p == 'E' || p == 'e')
                        && !tail.next().is_some_and(ident);
                    let mut text = String::new();
                    if escapes {
                        out.pop();
                        text.push('E');
                    }
                    let start = i;
                    i += 1;
                    open = true;
                    while i < chars.len() {
                        if escapes && chars[i] == '\\' {
                            i += 2;
                            continue;
                        }
                        if chars[i] == '\'' {
                            if chars.get(i + 1) == Some(&'\'') {
                                i += 2;
                                continue;
                            }
                            i += 1;
                            open = false;
                            break;
                        }
                        i += 1;
                    }
                    i = i.min(chars.len());
                    text.extend(&chars[start..i]);
                    literal(self, &mut out, text);
                }
                '$' if next.is_some_and(|n| n.is_ascii_digit()) => {
                    out.push(c);
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        out.push(chars[i]);
                        i += 1;
                    }
                }
                '$' if !out.chars().last().is_some_and(ident) => {
                    let mut j = i + 1;
                    if chars.get(j).is_some_and(|n| n.is_alphabetic() || *n == '_') {
                        j += 1;
                        while chars
                            .get(j)
                            .is_some_and(|n| n.is_alphanumeric() || *n == '_')
                        {
                            j += 1;
                        }
                    }
                    if chars.get(j) == Some(&'$') {
                        let tag: Vec<char> = chars[i..=j].to_vec();
                        let (end, closed) = past(&chars, j + 1, &tag);
                        open = !closed;
                        let text: String = chars[i..end].iter().collect();
                        i = end;
                        literal(self, &mut out, text);
                    } else {
                        out.push(c);
                        i += 1;
                    }
                }
                _ if c.is_ascii_digit()
                    && !out.chars().last().is_some_and(|p| ident(p) || p == '.') =>
                {
                    let start = i;
                    let radix = c == '0'
                        && next.is_some_and(|n| matches!(n, 'x' | 'X' | 'o' | 'O' | 'b' | 'B'))
                        && chars
                            .get(i + 2)
                            .is_some_and(|n| n.is_ascii_hexdigit() || *n == '_');
                    if radix {
                        i += 2;
                        while i < chars.len() && (chars[i].is_ascii_hexdigit() || chars[i] == '_') {
                            i += 1;
                        }
                    } else {
                        while i < chars.len()
                            && (chars[i].is_ascii_digit()
                                || chars[i] == '.'
                                || chars[i] == '_'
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
                    }
                    let text: String = chars[start..i].iter().collect();
                    let word = out.trim_end().rsplit(' ').next().unwrap_or("");
                    let reference = word.ends_with("SubPlan") || word.ends_with("InitPlan");
                    if reference || chars.get(i).is_some_and(|n| ident(*n)) {
                        out.push_str(&text);
                    } else {
                        literal(self, &mut out, text);
                    }
                }
                _ => {
                    out.push(c);
                    i += 1;
                }
            }
        }
        (out, open)
    }

    /// A value: a quoted JSON or YAML string, or a JSON list of them, is redacted inside its
    /// quotes. Anything else is an expression.
    fn value(&mut self, v: &str) -> String {
        self.value_scan(v, true).0
    }

    /// [`Self::value`] when `emit`, else only the scan. Answers the text and whether it ends
    /// open: inside a literal, a quoted name, a comment or an unclosed quoted string.
    fn value_scan(&mut self, v: &str, emit: bool) -> (String, bool) {
        let t = v.trim_start();
        let lead = &v[..v.len() - t.len()];
        if !(t.starts_with('"') || t.starts_with('[')) {
            let (text, open) = self.scan(t, emit);
            return (format!("{lead}{text}"), open);
        }
        let mut out = String::from(lead);
        let mut open = false;
        let mut rest = t;
        // The text between the strings is scanned too: a text plan's `Output: "a", 'x'` is one.
        while let Some(at) = rest.find('"') {
            let (between, _) = self.scan(&rest[..at], emit);
            out.push_str(&between);
            out.push('"');
            let inner = &rest[at + 1..];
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
            let (text, inside) = self.scan(&inner[..end], emit);
            out.push_str(&text);
            open = inside || end == inner.len();
            rest = &inner[end..];
            if let Some(close) = rest.strip_prefix('"') {
                out.push('"');
                rest = close;
            }
        }
        if !rest.is_empty() {
            let (tail, inside) = self.scan(rest, emit);
            out.push_str(&tail);
            open |= inside;
        }
        (out, open)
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
        // A value that ends open, with the lines that follow it, until it closes.
        let mut pending: Option<String> = None;
        for line in raw.split_inclusive('\n') {
            if let Some(mut held) = pending.take() {
                held.push_str(line);
                if self.value_scan(&held, false).1 {
                    pending = Some(held);
                } else {
                    let body = held.trim_end_matches(['\n', '\r']);
                    out.push_str(&self.value(body));
                    out.push_str(&held[body.len()..]);
                }
                continue;
            }
            let body = line.trim_end_matches(['\n', '\r']);
            let end = &line[body.len()..];
            let t = body.trim_start();
            // The head of the line kept as it is, and the value to redact.
            let mut split = None;
            if in_list {
                let item = (t.starts_with('"') && !t.contains("\": "))
                    || t.starts_with('[')
                    || t.starts_with("- ")
                    || t.starts_with("<Item>");
                if item {
                    let lead = body.len() - t.len() + if t.starts_with("- ") { 2 } else { 0 };
                    split = Some(lead);
                } else {
                    in_list = false;
                }
            }
            if split.is_none()
                && let Some(at) = expression_at(body)
            {
                let r = body[at..].trim();
                in_list = r.is_empty() || r == "[" || r.ends_with('>') && !r.contains("</");
                split = Some(at);
            }
            let Some(at) = split else {
                out.push_str(line);
                continue;
            };
            out.push_str(&body[..at]);
            let rest = &body[at..];
            if self.value_scan(rest, false).1 {
                pending = Some(format!("{rest}{end}"));
                in_list = false;
                continue;
            }
            out.push_str(&self.value(rest));
            out.push_str(end);
        }
        if let Some(held) = pending {
            let body = held.trim_end_matches(['\n', '\r']);
            out.push_str(&self.value(body));
            out.push_str(&held[body.len()..]);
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
