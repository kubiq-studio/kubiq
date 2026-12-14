//! The `EXPLAIN` text format, read into the JSON shape: a port of pev2's `fromText`
//! (`src/services/plan-service.ts` l.675-1204) and `splitIntoLines` (l.616), written again for this
//! model.
//!
//! The text holds what JSON holds, written for a person: one node per line with its costs and
//! times, then its details indented under it. A detail line holds one or more `Key: value` pairs,
//! two spaces apart. `InitPlan`, `SubPlan` and `CTE` headings name the node under them. The reader
//! keeps a stack of what each indentation opened, the way pev2 does. Some fields JSON carries
//! have no text form (for example the per-worker figures of a node without a `Worker` line), so a
//! text plan can be missing them.

use serde_json::{Map, Number, Value};

use super::model::MAX_JSON_DEPTH;

/// One node being built.
#[derive(Default)]
struct Node {
    fields: Map<String, Value>,
    kids: Vec<usize>,
    workers: Vec<Map<String, Value>>,
}

/// One plan being built: its root node and the top-level fields.
#[derive(Default)]
struct Plan {
    root: Option<usize>,
    top: Map<String, Value>,
}

/// What an indentation level opened.
#[derive(Clone)]
enum Frame {
    Node(usize),
    Worker(usize, usize),
    /// An `InitPlan`, `SubPlan` or `CTE` heading: the node under it is a child of `parent`.
    Sub {
        parent: Option<usize>,
        relationship: &'static str,
        name: String,
    },
    /// A top-level group: `Planning:`, `JIT:`.
    Top(String),
}

struct Reader {
    nodes: Vec<Node>,
    plans: Vec<Plan>,
    stack: Vec<(usize, Frame)>,
    /// Lines of a multi-line `Query Text` (`auto_explain`), until the first node.
    query_text: bool,
}

/// The largest text chunk the reader takes. A real text plan of this size has tens of thousands
/// of nodes.
pub const MAX_TEXT: usize = 4 * 1024 * 1024;

/// Read a text chunk: every plan in it.
pub fn read_text(chunk: &str) -> Result<Vec<Value>, String> {
    if chunk.len() > MAX_TEXT {
        return Err(format!(
            "the text plan is larger than {} MiB",
            MAX_TEXT >> 20
        ));
    }
    let lines: Vec<String> = chunk.lines().map(unquote).collect();
    let lines = join_wrapped(lines);
    let mut r = Reader {
        nodes: Vec::new(),
        plans: vec![Plan::default()],
        stack: Vec::new(),
        query_text: false,
    };
    for line in &lines {
        r.line(line)?;
    }
    let out: Vec<Value> = r
        .plans
        .iter()
        .filter_map(|p| {
            let root = p.root?;
            let mut top = p.top.clone();
            top.insert("Plan".into(), r.build(root));
            Some(Value::Object(order_top(top)))
        })
        .collect();
    if out.is_empty() {
        return Err("no plan node in the text".into());
    }
    Ok(out)
}

/// `Plan` first, then the rest in their order: the shape `EXPLAIN (FORMAT JSON)` writes.
fn order_top(top: Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    if let Some(plan) = top.get("Plan") {
        out.insert("Plan".into(), plan.clone());
    }
    for (k, v) in top {
        if k != "Plan" {
            out.insert(k, v);
        }
    }
    out
}

/// A line copied from a grid can be quoted (`"…"`, inner quotes doubled). Tabs count as four
/// spaces.
fn unquote(line: &str) -> String {
    let mut l = line.trim_end().replace('\t', "    ");
    let lead = l.len() - l.trim_start().len();
    let quoted = l.trim_start().starts_with('"') && l.ends_with('"') && l.trim_start().len() >= 2;
    if quoted {
        let inner = &l[lead + 1..l.len() - 1];
        l = format!("{}{}", &l[..lead], inner.replace("\"\"", "\""));
    }
    l
}

/// The lines that start something: a node, a heading, a top-level field.
fn starts_something(line: &str) -> bool {
    let t = line.trim_start();
    const TOP: &[&str] = &[
        "Planning",
        "Execution Time",
        "Total runtime",
        "Settings",
        "JIT",
        "Trigger",
        "Query Text",
        "Query Identifier",
        "Serialization",
        "InitPlan",
        "SubPlan",
        "CTE ",
        "Worker ",
    ];
    t.starts_with("->") || metrics_at(t).is_some() || TOP.iter().any(|k| t.starts_with(k))
}

/// The parentheses a line leaves open, outside `'…'` literals and `"…"` names.
#[derive(Clone, Copy, Default)]
struct Balance {
    depth: i64,
    quote: Option<char>,
}

impl Balance {
    /// Read `s` on from this state. Answers the first parenthesis outside a quote.
    fn feed(&mut self, s: &str) -> Option<char> {
        let mut first = None;
        for c in s.chars() {
            match (self.quote, c) {
                (Some(q), _) if c == q => self.quote = None,
                (Some(_), _) => {}
                (None, '\'' | '"') => self.quote = Some(c),
                (None, '(') => {
                    self.depth += 1;
                    first.get_or_insert(c);
                }
                (None, ')') => {
                    self.depth -= 1;
                    first.get_or_insert(c);
                }
                _ => {}
            }
        }
        first
    }

    fn open(&self) -> bool {
        self.depth > 0
    }
}

/// Mend lines that something force-wrapped (pev2 `splitIntoLines`): a line that closes a
/// parenthesis it never opened, a line after one that left a parenthesis open, and a line at
/// column 0 that starts nothing, each continue the line before. A parenthesis inside a literal
/// (`'a(b'`) does not count. A line that starts a node, a heading or a worker continues one only
/// when it closes a parenthesis first. The balance of the line being built is kept as it grows,
/// so the time is linear.
fn join_wrapped(lines: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut balance = Balance::default();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        if out.is_empty() {
            balance.feed(&line);
            out.push(line);
            continue;
        }
        let open_before = balance.open();
        let mut after = balance;
        let closes_first = after.feed(&line) == Some(')');
        let at_zero = !line.starts_with(char::is_whitespace);
        let starts = starts_something(&line);
        let joins = (closes_first && open_before) || (!starts && (open_before || at_zero));
        if joins {
            balance = after;
            if let Some(prev) = out.last_mut() {
                prev.push_str(&line);
            }
        } else {
            balance = Balance::default();
            balance.feed(&line);
            out.push(line);
        }
    }
    out
}

/// Whether a line without figures (`COSTS OFF`) starts with a node type's first word: only a
/// root can be such a line, and only this tells it from junk.
fn node_word(t: &str) -> bool {
    const FIRST: &[&str] = &[
        "Aggregate",
        "Append",
        "Async",
        "Bitmap",
        "BitmapAnd",
        "BitmapOr",
        "CTE",
        "Custom",
        "Delete",
        "Finalize",
        "Foreign",
        "Function",
        "Gather",
        "Group",
        "GroupAggregate",
        "Hash",
        "HashAggregate",
        "HashSetOp",
        "Incremental",
        "Index",
        "Insert",
        "Limit",
        "LockRows",
        "Materialize",
        "Memoize",
        "Merge",
        "MixedAggregate",
        "Named",
        "Nested",
        "Parallel",
        "Partial",
        "ProjectSet",
        "Recursive",
        "Result",
        "Sample",
        "Seq",
        "SetOp",
        "Simple",
        "Sort",
        "Subquery",
        "Table",
        "Tid",
        "Unique",
        "Update",
        "Values",
        "WindowAgg",
        "WorkTable",
    ];
    t.split_whitespace()
        .next()
        .is_some_and(|w| FIRST.contains(&w))
}

/// Where a node's figures start: `(cost=`, `(actual`, `(never executed)`.
fn metrics_at(t: &str) -> Option<usize> {
    ["(cost=", "(actual ", "(never executed)"]
        .iter()
        .filter_map(|m| t.find(m))
        .min()
}

/// The number at the start of `s`.
fn lead_number(s: &str) -> Option<f64> {
    let end = s
        .char_indices()
        .find(|(_, c)| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .map_or(s.len(), |(i, _)| i);
    s[..end].trim_end_matches('.').parse().ok()
}

fn num(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9e15 {
        Value::Number((v as i64).into())
    } else {
        Number::from_f64(v).map_or(Value::Null, Value::Number)
    }
}

/// `key=number` in `s`.
fn after(s: &str, key: &str) -> Option<f64> {
    let at = s.find(key)?;
    lead_number(&s[at + key.len()..])
}

/// `key=a..b` in `s`.
fn range(s: &str, key: &str) -> Option<(f64, f64)> {
    let at = s.find(key)? + key.len();
    let rest = &s[at..];
    let dots = rest.find("..")?;
    Some((lead_number(&rest[..dots])?, lead_number(&rest[dots + 2..])?))
}

/// The paren group that starts at `from` in `s`.
fn group(s: &str, from: usize) -> &str {
    let rest = &s[from..];
    &rest[..rest.find(')').map_or(rest.len(), |e| e + 1)]
}

/// The actual figures (`actual time=a..b rows=r loops=l`, or `never executed`) into `m`.
fn actuals(s: &str, m: &mut Map<String, Value>) {
    if s.contains("never executed") {
        m.insert("Actual Rows".into(), num(0.0));
        m.insert("Actual Loops".into(), num(0.0));
        return;
    }
    if let Some((a, b)) = range(s, "time=") {
        m.insert("Actual Startup Time".into(), num(a));
        m.insert("Actual Total Time".into(), num(b));
    }
    if let Some(r) = after(s, "rows=") {
        m.insert("Actual Rows".into(), num(r));
    }
    if let Some(l) = after(s, "loops=") {
        m.insert("Actual Loops".into(), num(l));
    }
}

/// Split at `", "` outside parentheses, brackets and quotes.
fn split_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut quote, mut cur) = (0i32, None::<char>, String::new());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => depth -= 1,
            (None, ',') if depth == 0 && chars.peek() == Some(&' ') => {
                chars.next();
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.is_empty() || !out.is_empty() {
        out.push(cur);
    }
    out
}

/// Split a detail line into its `Key: value` pairs: two spaces before a capitalised `Key:` start
/// the next pair. A key holds no two spaces, so its `: ` is looked for only up to the next gap:
/// each part of the line is read a fixed number of times.
fn pairs(line: &str) -> Vec<(String, String)> {
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while let Some(i) = line[at..].find("  ") {
        let gap = at + i;
        let next = line[gap..].trim_start();
        let next_at = line.len() - next.len();
        let word = &next[..next.find("  ").unwrap_or(next.len())];
        let is_key = next.chars().next().is_some_and(|c| c.is_ascii_uppercase())
            && word.find(": ").is_some_and(|k| {
                next[..k]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || " -/".contains(c))
            });
        if is_key && gap > start {
            parts.push(&line[start..gap]);
            start = next_at;
        }
        at = next_at.max(gap + 2);
    }
    parts.push(&line[start..]);
    parts
        .into_iter()
        .map(|p| match p.split_once(": ") {
            Some((k, v)) => (k.trim().to_string(), v.trim().to_string()),
            None => (p.trim().trim_end_matches(':').to_string(), String::new()),
        })
        .collect()
}

/// A value in its JSON type: a boolean, a number (a trailing ` ms` or `kB` dropped), or text.
fn typed(v: &str) -> Value {
    match v {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    let bare = v
        .strip_suffix(" ms")
        .or_else(|| v.strip_suffix("kB"))
        .unwrap_or(v)
        .trim();
    let numeric = !bare.is_empty()
        && bare
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
        && bare.chars().any(|c| c.is_ascii_digit());
    match bare.parse::<f64>() {
        Ok(n) if numeric => num(n),
        _ => Value::String(v.to_string()),
    }
}

/// `shared hit=1 read=2, local …, temp read=3 written=4` into `{Shared,Local,Temp} {…} Blocks`.
fn buffers(v: &str, m: &mut Map<String, Value>) {
    for part in v.split(", ") {
        let mut words = part.split_whitespace();
        let Some(kind) = words.next() else { continue };
        let kind = match kind {
            "shared" => "Shared",
            "local" => "Local",
            "temp" => "Temp",
            _ => continue,
        };
        for w in words {
            if let Some((k, n)) = w.split_once('=')
                && let Some(n) = lead_number(n)
            {
                let what = match k {
                    "hit" => "Hit",
                    "read" => "Read",
                    "dirtied" => "Dirtied",
                    "written" => "Written",
                    _ => continue,
                };
                m.insert(format!("{kind} {what} Blocks"), num(n));
            }
        }
    }
}

/// `shared read=1.2 write=0.3, temp read=…` (17+), `shared/local read=…` or `read=…` (older).
fn io_timings(v: &str, m: &mut Map<String, Value>) {
    for part in v.split(", ") {
        let (scope, figures) = match part.split_once(' ') {
            Some((s, f)) if !s.contains('=') => (s, f),
            _ => ("", part),
        };
        let prefix = match scope {
            "shared" => "Shared I/O",
            "local" => "Local I/O",
            "temp" => "Temp I/O",
            _ => "I/O",
        };
        for w in figures.split_whitespace() {
            if let Some((k, n)) = w.split_once('=')
                && let Some(n) = lead_number(n)
            {
                let what = if k == "read" { "Read" } else { "Write" };
                m.insert(format!("{prefix} {what} Time"), num(n));
            }
        }
    }
}

/// `word=number …` pairs, each into `name(word)`.
fn words(v: &str, m: &mut Map<String, Value>, name: impl Fn(&str) -> Option<&'static str>) {
    for w in v.split_whitespace() {
        if let Some((k, n)) = w.split_once('=')
            && let (Some(key), Some(n)) = (name(k), lead_number(n))
        {
            m.insert(key.into(), num(n));
        }
    }
}

/// `2048 (originally 1024)`: the value and the original.
fn originally(v: &str) -> (Option<f64>, Option<f64>) {
    let now = lead_number(v.trim());
    let was = v
        .find("originally ")
        .and_then(|at| lead_number(&v[at + 11..]));
    (now, was.or(now))
}

/// A key list: `a, b` is `["a", "b"]`, and `()` (the empty grouping set) is `[]`.
fn key_list(v: &str) -> Value {
    if v.trim() == "()" {
        return Value::Array(Vec::new());
    }
    Value::Array(split_list(v).into_iter().map(Value::String).collect())
}

/// A key line of an Aggregate. One `Group Key` is the plain `Group Key`. A second one, a `()`, a
/// `Hash Key` or a `Sort Key` make the node's `Grouping Sets`, as JSON writes them: each `Hash
/// Key` is a set of its own (`Hash Keys`), a `Sort Key` starts a sorted set, and a `Group Key`
/// joins the last sorted set (`Group Keys`).
fn grouping(key: &str, v: &str, m: &mut Map<String, Value>) {
    let keys = key_list(v);
    let plain = key == "Group Key" && v.trim() != "()";
    if plain && !m.contains_key("Grouping Sets") && !m.contains_key("Group Key") {
        m.insert(key.into(), keys);
        return;
    }
    let mut sets = match m.remove("Grouping Sets") {
        Some(Value::Array(sets)) => sets,
        _ => Vec::new(),
    };
    let set = |k: &str, v: Value| {
        let mut s = Map::new();
        s.insert(k.into(), v);
        s
    };
    if let Some(first) = m.remove("Group Key") {
        sets.push(Value::Object(set("Group Keys", Value::Array(vec![first]))));
    }
    match key {
        "Hash Key" => sets.push(Value::Object(set("Hash Keys", Value::Array(vec![keys])))),
        "Sort Key" => {
            let mut s = set("Sort Key", keys);
            s.insert("Group Keys".into(), Value::Array(Vec::new()));
            sets.push(Value::Object(s));
        }
        _ => match sets
            .last_mut()
            .and_then(|s| s.get_mut("Group Keys"))
            .and_then(Value::as_array_mut)
        {
            Some(group) => group.push(keys),
            None => sets.push(Value::Object(set("Group Keys", Value::Array(vec![keys])))),
        },
    }
    m.insert("Grouping Sets".into(), Value::Array(sets));
}

/// One `Key: value` pair of a node (or a worker) into its JSON fields.
fn field(key: &str, v: &str, node_type: Option<&str>, m: &mut Map<String, Value>) {
    match key {
        "Buffers" => buffers(v, m),
        "I/O Timings" => io_timings(v, m),
        "WAL" => words(v, m, |k| match k {
            "records" => Some("WAL Records"),
            "fpi" => Some("WAL FPI"),
            "bytes" => Some("WAL Bytes"),
            _ => None,
        }),
        "Heap Blocks" => words(v, m, |k| match k {
            "exact" => Some("Exact Heap Blocks"),
            "lossy" => Some("Lossy Heap Blocks"),
            _ => None,
        }),
        "Memory" | "Disk" if m.contains_key("Sort Method") => {
            m.insert("Sort Space Used".into(), typed(v));
            m.insert("Sort Space Type".into(), Value::String(key.into()));
        }
        "Memory Usage" => {
            m.insert("Peak Memory Usage".into(), typed(v));
        }
        "Buckets" => {
            let (now, was) = originally(v);
            now.map(|n| m.insert("Hash Buckets".into(), num(n)));
            was.map(|n| m.insert("Original Hash Buckets".into(), num(n)));
        }
        "Batches" if node_type == Some("Hash") => {
            let (now, was) = originally(v);
            now.map(|n| m.insert("Hash Batches".into(), num(n)));
            was.map(|n| m.insert("Original Hash Batches".into(), num(n)));
        }
        "Batches" => {
            m.insert("HashAgg Batches".into(), typed(v));
        }
        "Hits" | "Misses" | "Evictions" | "Overflows" => {
            m.insert(format!("Cache {key}"), typed(v));
        }
        "Group Key" | "Hash Key" | "Sort Key" if node_type == Some("Aggregate") => {
            grouping(key, v, m)
        }
        "Output" | "Sort Key" | "Group Key" | "Presorted Key" | "Hash Key" => {
            let items = split_list(v).into_iter().map(Value::String).collect();
            m.insert(key.into(), Value::Array(items));
        }
        "Filter" | "Index Cond" | "Recheck Cond" | "Hash Cond" | "Merge Cond" | "Join Filter"
        | "One-Time Filter" | "Cache Key" | "TID Cond" | "Sort Method" => {
            m.insert(key.into(), Value::String(v.into()));
        }
        _ => {
            m.insert(key.into(), typed(v));
        }
    }
}

/// One detail line's pairs into a node's (or a worker's) fields. An Incremental Sort's
/// `Full-sort Groups: 5  Sort Methods: quicksort  Average Memory: 26kB  Peak Memory: 26kB` is one
/// object, as JSON writes it.
fn fields(ps: Vec<(String, String)>, node_type: Option<&str>, m: &mut Map<String, Value>) {
    if let Some((group, count)) = ps.first()
        && matches!(group.as_str(), "Full-sort Groups" | "Pre-sorted Groups")
    {
        let mut g = Map::new();
        g.insert("Group Count".into(), typed(count));
        for (k, v) in &ps[1..] {
            if matches!(k.as_str(), "Sort Method" | "Sort Methods") {
                let used = split_list(v).into_iter().map(Value::String).collect();
                g.insert("Sort Methods Used".into(), Value::Array(used));
                continue;
            }
            let (figure, space) = match k.split_once(' ') {
                Some(("Average", s)) => ("Average Sort Space Used", s),
                Some(("Peak", s)) => ("Peak Sort Space Used", s),
                _ => continue,
            };
            if let Value::Object(s) = g
                .entry(format!("Sort Space {space}"))
                .or_insert_with(|| Value::Object(Map::new()))
            {
                s.insert(figure.into(), typed(v));
            }
        }
        m.insert(group.clone(), Value::Object(g));
        return;
    }
    for (k, v) in ps {
        field(&k, &v, node_type, m);
    }
}

/// The node type line, without its figures, into the JSON fields: `Parallel Seq Scan on
/// public.orders o`, `Index Scan Backward using idx on t`, `Hash Left Join`, `HashAggregate`.
/// A text node name's JSON form: the node type, an extra field, and the strategy.
type Renamed = (
    &'static str,
    Option<(&'static str, String)>,
    Option<&'static str>,
);

fn head(text: &str, m: &mut Map<String, Value>) {
    let mut t = text.trim();
    for mode in ["Finalize ", "Partial ", "Simple "] {
        if let Some(rest) = t.strip_prefix(mode) {
            m.insert("Partial Mode".into(), Value::String(mode.trim().into()));
            t = rest;
        }
    }
    if let Some(rest) = t.strip_prefix("Parallel ") {
        m.insert("Parallel Aware".into(), Value::Bool(true));
        t = rest;
    }
    if let Some(rest) = t.strip_prefix("Async ") {
        m.insert("Async Capable".into(), Value::Bool(true));
        t = rest;
    }
    let (mut kind, index, target) = match t.split_once(" using ") {
        Some((k, rest)) => match rest.split_once(" on ") {
            Some((i, on)) => (k.to_string(), Some(i), Some(on)),
            None => (k.to_string(), Some(rest), None),
        },
        None => match t.split_once(" on ") {
            Some((k, on)) => (k.to_string(), None, Some(on)),
            None => (t.to_string(), None, None),
        },
    };
    if let Some(k) = kind.strip_suffix(" Backward") {
        m.insert("Scan Direction".into(), Value::String("Backward".into()));
        kind = k.to_string();
    }
    let s = |v: &str| Value::String(v.to_string());
    if let Some(i) = index {
        m.insert("Index Name".into(), s(i));
    }
    // Joins: `Hash Left Join`, `Nested Loop Semi Join`, `Merge Full Join`.
    for base in ["Hash", "Merge", "Nested Loop"] {
        if let Some(rest) = kind.strip_prefix(base) {
            let rest = rest.trim();
            let join = rest.strip_suffix("Join").map(str::trim);
            if rest.is_empty() || join.is_some() {
                let jt = join.filter(|j| !j.is_empty()).unwrap_or("Inner");
                let node = if base == "Nested Loop" {
                    base.to_string()
                } else {
                    format!("{base} Join")
                };
                if rest.is_empty() && base != "Nested Loop" {
                    break; // `Hash` alone is the Hash node
                }
                m.insert("Join Type".into(), s(jt));
                kind = node;
                break;
            }
        }
    }
    let renamed: Option<Renamed> = match kind.as_str() {
        "HashAggregate" => Some(("Aggregate", None, Some("Hashed"))),
        "GroupAggregate" => Some(("Aggregate", None, Some("Sorted"))),
        "MixedAggregate" => Some(("Aggregate", None, Some("Mixed"))),
        "Aggregate" => Some(("Aggregate", None, Some("Plain"))),
        "Insert" | "Update" | "Delete" | "Merge" => {
            Some(("ModifyTable", Some(("Operation", kind.clone())), None))
        }
        k => {
            if let Some(cmd) = k.strip_prefix("HashSetOp ") {
                Some(("SetOp", Some(("Command", cmd.to_string())), Some("Hashed")))
            } else if let Some(cmd) = k.strip_prefix("SetOp ") {
                Some(("SetOp", Some(("Command", cmd.to_string())), Some("Sorted")))
            } else {
                k.strip_prefix("Custom Scan (").map(|p| {
                    let p = p.trim_end_matches(')').to_string();
                    ("Custom Scan", Some(("Custom Plan Provider", p)), None)
                })
            }
        }
    };
    if let Some((new, extra, strategy)) = renamed {
        if let Some((k, v)) = extra {
            m.insert(k.into(), Value::String(v));
        }
        if let Some(st) = strategy {
            m.insert("Strategy".into(), s(st));
        }
        kind = new.to_string();
    }
    if let Some(on) = target {
        let mut parts = on.split_whitespace();
        let name = parts.next().unwrap_or_default();
        let alias = parts.next();
        let (schema, bare) = match name.split_once('.') {
            Some((sc, b)) if !name.starts_with('"') => (Some(sc), b),
            _ => (None, name),
        };
        // A quoted name (`"*VALUES*"`) is the name without its quotes, as in JSON.
        let unquoted = |n: &str| match n.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
            Some(inner) => inner.replace("\"\"", "\""),
            None => n.to_string(),
        };
        let bare = &unquoted(bare);
        let alias = alias.map(unquoted);
        let name_key = match kind.as_str() {
            "Bitmap Index Scan" => Some("Index Name"),
            "CTE Scan" | "WorkTable Scan" => Some("CTE Name"),
            "Function Scan" => Some("Function Name"),
            "Subquery Scan"
            | "Values Scan"
            | "Table Function Scan"
            | "Named Tuplestore Scan"
            | "Result" => None,
            _ => Some("Relation Name"),
        };
        if let Some(key) = name_key {
            m.insert(key.into(), s(bare));
            if let Some(sc) = schema {
                m.insert("Schema".into(), s(sc));
            }
        }
        if kind != "Bitmap Index Scan" {
            m.insert("Alias".into(), s(alias.as_deref().unwrap_or(bare)));
        }
    }
    m.insert("Node Type".into(), Value::String(kind));
}

/// A node line into its fields.
fn node_fields(t: &str) -> Map<String, Value> {
    let mut m = Map::new();
    let at = metrics_at(t).unwrap_or(t.len());
    head(&t[..at], &mut m);
    let figures = &t[at..];
    if let Some(c) = figures.find("(cost=") {
        let g = group(figures, c);
        if let Some((a, b)) = range(g, "cost=") {
            m.insert("Startup Cost".into(), num(a));
            m.insert("Total Cost".into(), num(b));
        }
        if let Some(r) = after(g, "rows=") {
            m.insert("Plan Rows".into(), num(r));
        }
        if let Some(w) = after(g, "width=") {
            m.insert("Plan Width".into(), num(w));
        }
    }
    if let Some(a) = figures
        .find("(actual ")
        .or_else(|| figures.find("(never executed)"))
    {
        actuals(group(figures, a), &mut m);
    }
    m
}

impl Reader {
    fn plan(&mut self) -> &mut Plan {
        self.plans.last_mut().expect("one plan at least")
    }

    fn pop_to(&mut self, level: usize) {
        while self.stack.last().is_some_and(|(l, _)| *l >= level) {
            self.stack.pop();
        }
    }

    fn line(&mut self, line: &str) -> Result<(), String> {
        let t = line.trim_start();
        if t.is_empty() {
            return Ok(());
        }
        let indent = line.len() - t.len();
        let (level, t) = match t.strip_prefix("->") {
            Some(rest) => (indent, rest.trim_start()),
            None => (indent, t),
        };
        let arrow = line.trim_start().starts_with("->");
        let no_root = self.plan().root.is_none();
        let is_node = arrow
            || metrics_at(t).is_some()
            || (no_root && !self.query_text && !t.contains(": ") && node_word(t));
        if is_node {
            self.query_text = false;
            return self.node(level, t);
        }
        if self.query_text && no_root {
            if let Some(Value::String(q)) = self.plan().top.get_mut("Query Text") {
                q.push('\n');
                q.push_str(line.trim_end());
            }
            return Ok(());
        }
        // `InitPlan 2 (returns $2)`, `SubPlan 3`, `CTE big`
        let sub = if t.starts_with("InitPlan") || t.starts_with("SubPlan") {
            Some(if t.starts_with("InitPlan") {
                "InitPlan"
            } else {
                "SubPlan"
            })
        } else if t.starts_with("CTE ") && t.split_whitespace().count() == 2 {
            Some("InitPlan")
        } else {
            None
        };
        if let Some(relationship) = sub {
            self.pop_to(level);
            let parent = self.owner();
            self.stack.push((
                level,
                Frame::Sub {
                    parent,
                    relationship,
                    name: t.to_string(),
                },
            ));
            return Ok(());
        }
        self.pop_to(level);
        if let Some(rest) = t.strip_prefix("Worker ")
            && let Some((n, rest)) = rest.split_once(':')
            && let Ok(n) = n.trim().parse::<i64>()
            && let Some(node) = self.owner()
        {
            let mut w = Map::new();
            w.insert("Worker Number".into(), Value::Number(n.into()));
            let rest = rest.trim();
            let rest = if rest.starts_with("actual ") || rest.starts_with("never executed") {
                actuals(rest, &mut w);
                rest.find("  ").map_or("", |at| rest[at..].trim())
            } else {
                rest
            };
            let kind = self.nodes[node]
                .fields
                .get("Node Type")
                .and_then(Value::as_str)
                .map(str::to_string);
            if !rest.is_empty() {
                fields(pairs(rest), kind.as_deref(), &mut w);
            }
            self.nodes[node].workers.push(w);
            let at = self.nodes[node].workers.len() - 1;
            self.stack.push((level, Frame::Worker(node, at)));
            return Ok(());
        }
        let frame = self.stack.last().map(|(_, f)| f.clone());
        match frame {
            Some(Frame::Node(i)) => self.node_pairs(i, None, t),
            Some(Frame::Worker(i, w)) => self.node_pairs(i, Some(w), t),
            Some(Frame::Sub {
                parent: Some(i), ..
            }) => self.node_pairs(i, None, t),
            Some(Frame::Top(group)) => {
                let mut m = match self.plan().top.remove(&group) {
                    Some(Value::Object(m)) => m,
                    _ => Map::new(),
                };
                top_pairs(&group, t, &mut m);
                self.plan().top.insert(group, Value::Object(m));
            }
            Some(Frame::Sub { parent: None, .. }) | None => self.top_line(level, t),
        }
        Ok(())
    }

    /// The node the next sub-heading or worker belongs to.
    fn owner(&self) -> Option<usize> {
        self.stack.iter().rev().find_map(|(_, f)| match f {
            Frame::Node(i) | Frame::Worker(i, _) => Some(*i),
            _ => None,
        })
    }

    fn node(&mut self, level: usize, t: &str) -> Result<(), String> {
        self.pop_to(level);
        // A second root: the paste holds another plan.
        if self.stack.is_empty() && self.plan().root.is_some() {
            self.plans.push(Plan::default());
        }
        if self.stack.len() > MAX_JSON_DEPTH / 2 {
            return Err(format!(
                "plan is nested deeper than {} levels",
                MAX_JSON_DEPTH / 2
            ));
        }
        let mut fields = node_fields(t);
        let parent = match self.stack.last().map(|(_, f)| f.clone()) {
            Some(Frame::Node(i)) | Some(Frame::Worker(i, _)) => Some(i),
            Some(Frame::Sub {
                parent,
                relationship,
                name,
            }) => {
                fields.insert(
                    "Parent Relationship".into(),
                    Value::String(relationship.into()),
                );
                fields.insert("Subplan Name".into(), Value::String(name));
                parent
            }
            _ => None,
        };
        let id = self.nodes.len();
        self.nodes.push(Node {
            fields,
            ..Node::default()
        });
        match parent {
            Some(p) => self.nodes[p].kids.push(id),
            None => {
                let plan = self.plan();
                if plan.root.is_none() {
                    plan.root = Some(id);
                } else {
                    self.plans.push(Plan {
                        root: Some(id),
                        ..Plan::default()
                    });
                }
            }
        }
        self.stack.push((level, Frame::Node(id)));
        Ok(())
    }

    fn node_pairs(&mut self, i: usize, worker: Option<usize>, t: &str) {
        let kind = self.nodes[i]
            .fields
            .get("Node Type")
            .and_then(Value::as_str)
            .map(str::to_string);
        let n = &mut self.nodes[i];
        let m = match worker.and_then(|w| n.workers.get_mut(w)) {
            Some(w) => w,
            None => &mut n.fields,
        };
        fields(pairs(t), kind.as_deref(), m);
    }

    /// A line outside every node: the summary of the plan.
    fn top_line(&mut self, level: usize, t: &str) {
        let (key, v) = t
            .split_once(':')
            .map_or((t, ""), |(k, v)| (k.trim(), v.trim()));
        let top = &mut self.plan().top;
        match key {
            "Planning" | "JIT" if v.is_empty() => {
                top.insert(key.into(), Value::Object(Map::new()));
                self.stack.push((level, Frame::Top(key.into())));
            }
            "Planning Time" | "Execution Time" => {
                top.insert(key.into(), typed(v));
            }
            "Total runtime" => {
                top.insert("Execution Time".into(), typed(v));
            }
            "Settings" => {
                let map = split_list(v)
                    .into_iter()
                    .filter_map(|s| {
                        let (k, v) = s.split_once(" = ")?;
                        Some((
                            k.trim().to_string(),
                            Value::String(v.trim().trim_matches('\'').to_string()),
                        ))
                    })
                    .collect();
                top.insert(key.into(), Value::Object(map));
            }
            "Query Text" => {
                top.insert(key.into(), Value::String(v.into()));
                self.query_text = true;
            }
            _ if key.starts_with("Trigger ") && v.contains("time=") => {
                let name = key.trim_start_matches("Trigger ");
                let mut m = Map::new();
                let (name, relation) = match name.split_once(" on ") {
                    Some((n, r)) => (n, Some(r)),
                    None => (name.split(" for constraint ").next().unwrap_or(name), None),
                };
                m.insert("Trigger Name".into(), Value::String(name.into()));
                if let Some(r) = relation {
                    m.insert("Relation".into(), Value::String(r.into()));
                }
                words(v, &mut m, |k| match k {
                    "time" => Some("Time"),
                    "calls" => Some("Calls"),
                    _ => None,
                });
                match top
                    .entry("Triggers")
                    .or_insert_with(|| Value::Array(Vec::new()))
                {
                    Value::Array(list) => list.push(Value::Object(m)),
                    other => *other = Value::Array(vec![Value::Object(m)]),
                }
            }
            _ => {
                for (k, v) in pairs(t) {
                    top.insert(k, typed(&v));
                }
            }
        }
    }

    /// The node `i` as JSON, its children under `Plans` and its workers under `Workers`. A child
    /// that no `InitPlan`, `SubPlan` or `CTE` heading named gets the `Parent Relationship` JSON
    /// gives it: `Member` under an Append, a Merge Append, a BitmapAnd, a BitmapOr or a Custom
    /// Scan, `Subquery` under a Subquery Scan, else `Outer` for the first and `Inner` for the
    /// second.
    fn build(&self, i: usize) -> Value {
        let n = &self.nodes[i];
        let mut m = n.fields.clone();
        if !n.workers.is_empty() {
            m.insert(
                "Workers".into(),
                Value::Array(n.workers.iter().cloned().map(Value::Object).collect()),
            );
        }
        if !n.kids.is_empty() {
            let kind = m
                .get("Node Type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = kind.as_str();
            let members = matches!(
                kind,
                "Append" | "Merge Append" | "BitmapAnd" | "BitmapOr" | "Custom Scan"
            );
            let mut slot = 0;
            let kids = n
                .kids
                .iter()
                .map(|k| {
                    let mut kid = self.build(*k);
                    if let Value::Object(km) = &mut kid
                        && !km.contains_key("Parent Relationship")
                    {
                        let rel = match (members, kind, slot) {
                            (true, _, _) => "Member",
                            (_, "Subquery Scan", _) => "Subquery",
                            (_, _, 0) => "Outer",
                            _ => "Inner",
                        };
                        slot += 1;
                        km.insert("Parent Relationship".into(), Value::String(rel.into()));
                    }
                    kid
                })
                .collect();
            m.insert("Plans".into(), Value::Array(kids));
        }
        Value::Object(m)
    }
}

/// A line inside `Planning:` or `JIT:`.
fn top_pairs(group: &str, t: &str, m: &mut Map<String, Value>) {
    let (key, v) = t
        .split_once(':')
        .map_or((t, ""), |(k, v)| (k.trim(), v.trim()));
    match (group, key) {
        // `Options: Inlining false, Optimization false, …` and `Timing: Generation 1.2 ms, …`
        ("JIT", "Options" | "Timing") => {
            let mut inner = Map::new();
            for part in split_list(v) {
                let mut words = part.split_whitespace();
                if let (Some(name), Some(value)) = (words.next(), words.next()) {
                    inner.insert(name.into(), typed(value));
                }
            }
            m.insert(key.into(), Value::Object(inner));
        }
        ("Planning", "Buffers") => buffers(v, m),
        _ => {
            for (k, v) in pairs(t) {
                m.insert(k, typed(&v));
            }
        }
    }
}
