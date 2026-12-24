//! The pure half of the data components: a property read in place, rows in order, a tree laid flat.
//!
//! **A property is read without a copy when it can be.** A table's `rows` can be ten thousand
//! objects in the data model, so [`resolve`] borrows what a pointer finds and copies only what it
//! has to compute. What a pointer finds is data: it is never searched for more bindings.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;

use serde_json::{Map, Value};

use super::{Dynamic, Scope, value};

/// A property as it reads now: a literal, a pointer, a function call, or a literal list or object
/// that holds any of them.
pub fn resolve<'a>(raw: &'a Value, model: &'a Value, scope: Scope<'_>) -> Cow<'a, Value> {
    if let Value::Object(object) = raw {
        if let (1, Some(Value::String(path))) = (object.len(), object.get("path")) {
            return match value::get(model, &scope.resolve(path)) {
                Some(found) => Cow::Borrowed(found),
                None => Cow::Owned(Value::Null),
            };
        }
        if object.get("call").is_some_and(Value::is_string) {
            let call = serde_json::from_value::<Dynamic>(raw.clone());
            return Cow::Owned(call.map_or(Value::Null, |call| call.eval(model, scope)));
        }
    }
    if !bound(raw) {
        return Cow::Borrowed(raw);
    }
    let inner = |value: &Value| resolve(value, model, scope).into_owned();
    Cow::Owned(match raw {
        Value::Array(items) => Value::Array(items.iter().map(inner).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), inner(value)))
                .collect(),
        ),
        other => other.clone(),
    })
}

/// Whether a literal holds a binding somewhere inside it.
fn bound(raw: &Value) -> bool {
    let is_binding = |value: &Value| {
        value.as_object().is_some_and(|object| {
            (object.len() == 1 && object.get("path").is_some_and(Value::is_string))
                || object.get("call").is_some_and(Value::is_string)
        })
    };
    match raw {
        Value::Array(items) => items.iter().any(|item| is_binding(item) || bound(item)),
        Value::Object(map) => map.values().any(|item| is_binding(item) || bound(item)),
        _ => false,
    }
}

/// Whether a list that a component kept is still the one of a property. A property with no list is
/// an empty one.
pub fn same_list(held: &[Value], now: &Value) -> bool {
    held == now.as_array().map(Vec::as_slice).unwrap_or_default()
}

/// How any value reads as text. Null is blank. An object with a `text` reads as that text.
pub fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Object(object) if object.contains_key("text") => text(&object["text"]),
        other => other.to_string(),
    }
}

/// The largest number a component gets. Two of them still have a finite distance and a finite sum,
/// so no arithmetic on a payload ends in an infinity.
const LARGEST: f64 = 1e200;

/// How any value reads as a number, a numeric string included. It is always finite, and one that
/// is too large for a picture is cut to the largest that is not.
pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|number| number.is_finite())
    .map(|number| number.clamp(-LARGEST, LARGEST))
}

/// The key of a row: the field `row_key` names, or else its position. With no name given, the field
/// is `key`, and then `id`.
pub fn row_key(row: &Value, row_key: &str, index: usize) -> String {
    let given = [row_key];
    let fields: &[&str] = match row_key.is_empty() {
        true => &["key", "id"],
        false => &given,
    };
    fields
        .iter()
        .find_map(|field| row.get(field).filter(|key| !key.is_null()))
        .map_or_else(|| index.to_string(), text)
}

/// What a cell sorts by: its own `sort`, or what it shows. A cell that is `{value, tone}` with no
/// text shows its value.
fn sort_value(cell: Option<&Value>) -> &Value {
    let Some(cell) = cell else {
        return &Value::Null;
    };
    match cell {
        Value::Object(object) => object
            .get("sort")
            .or_else(|| object.get("text"))
            .or_else(|| object.get("value"))
            .unwrap_or(cell),
        _ => cell,
    }
}

/// The order of the rows under one sort, as indices into `rows`. The sort is stable, a blank cell
/// is last in both directions, and a column that no row has keeps the given order. A cell with a
/// `sort` of its own is put in order by that and not by its text.
pub fn sort_rows(rows: &[Value], sort: Option<(&str, bool)>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    let Some((key, desc)) = sort else {
        return order;
    };
    let blank = |value: &Value| text(value).is_empty();
    order.sort_by(|a, b| {
        let (a, b) = (sort_value(rows[*a].get(key)), sort_value(rows[*b].get(key)));
        match (blank(a), blank(b)) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let order = compare(a, b);
                if desc { order.reverse() } else { order }
            }
        }
    });
    order
}

/// Two cells in order: numbers by value, everything else by text with its digits read as numbers,
/// so `web-2` is before `web-10`. A list, such as a sparkline, is compared by its last value.
pub fn compare(a: &Value, b: &Value) -> Ordering {
    let measure = |value: &Value| match value {
        Value::Array(items) => items.last().and_then(number),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        other => number(other),
    };
    if let (Some(a), Some(b)) = (measure(a), measure(b)) {
        return a.total_cmp(&b);
    }
    natural(&text(a), &text(b))
}

fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    let run = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        let mut digits = String::new();
        while let Some(digit) = chars.next_if(char::is_ascii_digit) {
            digits.push(digit);
        }
        let digits = digits.trim_start_matches('0').to_string();
        (digits.len(), digits)
    };
    loop {
        let order = match (a.peek(), b.peek()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                run(&mut a).cmp(&run(&mut b))
            }
            _ => {
                let lower = |c: Option<char>| c.map(|c| c.to_lowercase().to_string());
                lower(a.next()).cmp(&lower(b.next()))
            }
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

/// The sort a click on a column's header asks for: ascending, then descending, then none.
pub fn next_sort(now: Option<(&str, bool)>, key: &str) -> Value {
    let desc = match now {
        Some((held, false)) if held == key => true,
        Some((held, true)) if held == key => return Value::Null,
        _ => false,
    };
    serde_json::json!({ "key": key, "desc": desc })
}

/// A sort as the model carries it.
pub fn read_sort(value: &Value) -> Option<(String, bool)> {
    let key = value.get("key")?.as_str()?.to_string();
    let desc = value.get("desc").and_then(Value::as_bool).unwrap_or(false);
    (!key.is_empty()).then_some((key, desc))
}

/// One visible line of a tree.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub id: String,
    pub depth: usize,
    /// `Some` for a node with children: whether they show.
    pub open: Option<bool>,
    /// Where the node is, from the roots down.
    pub at: Vec<usize>,
}

/// The most levels of a tree. Its data can hold no cycle, but each level is a step of recursion.
const TREE_DEPTH: usize = 64;

/// The visible lines of a tree, top down. A node with no `id` is known by its position.
pub fn flatten(nodes: &Value, expanded: &HashSet<String>) -> Vec<Line> {
    fn walk(nodes: &Value, expanded: &HashSet<String>, at: &mut Vec<usize>, lines: &mut Vec<Line>) {
        if at.len() > TREE_DEPTH {
            return;
        }
        for (index, node) in nodes.as_array().into_iter().flatten().enumerate() {
            at.push(index);
            let id = match node.get("id") {
                Some(id) if !id.is_null() => text(id),
                _ => at
                    .iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join("."),
            };
            // An empty list is a node that can have children and has none yet, so it can open.
            let children = node.get("children").filter(|children| children.is_array());
            let open = children.is_some() && expanded.contains(&id);
            lines.push(Line {
                id,
                depth: at.len() - 1,
                open: children.is_some().then_some(open),
                at: at.clone(),
            });
            if let (true, Some(children)) = (open, children) {
                walk(children, expanded, at, lines);
            }
            at.pop();
        }
    }
    let mut lines = Vec::new();
    walk(nodes, expanded, &mut Vec::new(), &mut lines);
    lines
}

/// The node a line stands for.
pub fn node_at<'a>(nodes: &'a Value, at: &[usize]) -> Option<&'a Value> {
    let (first, rest) = at.split_first()?;
    let mut node = nodes.get(*first)?;
    for index in rest {
        node = node.get("children")?.get(*index)?;
    }
    Some(node)
}

/// A set of ids with one id added, or taken out when it is there. The order is kept.
pub fn toggled(held: &[String], id: &str) -> Vec<String> {
    let mut next: Vec<String> = held.iter().filter(|one| *one != id).cloned().collect();
    if next.len() == held.len() {
        next.push(id.to_string());
    }
    next
}

/// An event's own context over what the component adds to it. The author's keys win: they were
/// written for this action.
pub fn merge(own: Map<String, Value>, extra: Map<String, Value>) -> Map<String, Value> {
    let mut merged = extra;
    merged.extend(own);
    merged
}

/// How many of a grid's columns a cell takes when the grid is `width` pixels wide.
///
/// A payload says one span, for a wide window. In a narrow one a cell keeps a readable width: a
/// quarter becomes a half, and in the width of a side panel everything larger takes the whole row,
/// so no cell is left alone beside a hole.
pub fn span_at(width: f32, span: u16, columns: u16) -> u16 {
    let columns = columns.max(1);
    let span = span.clamp(1, columns);
    let small = f32::from(span) / f32::from(columns) <= 0.26;
    let half = columns.div_ceil(2);
    match width {
        w if w <= 0.0 || w >= 720.0 => span,
        w if w >= 560.0 => match small {
            true => half,
            false => span,
        },
        w if w >= 300.0 && small => half,
        _ => columns,
    }
}
