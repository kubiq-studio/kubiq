//! A table that a notebook printed: a data frame's `text/html` or its
//! `application/vnd.dataresource+json`, read into columns and rows of text. Then the operations of
//! the grid that draws it: the order, the filter and the copy.
//!
//! The reader keeps what the output says about itself. pandas prints a part of a large frame, with
//! a row of `...` in place of the others and the real shape under the table.

use std::cmp::Ordering;
use std::rc::Rc;

use crate::html::{self, Token};
use crate::json::{self, Json, Style};

/// The largest text that is read as a table. A larger one keeps its plain text.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_ROWS: usize = 20_000;
pub const MAX_COLUMNS: usize = 500;
/// Cells in one table, whatever its shape.
pub const MAX_CELLS: usize = 400_000;
/// The most characters of one cell.
pub const MAX_CELL: usize = 4_000;
/// The most text in all cells together. A span repeats its text in each cell that it covers, so a
/// small output can become a very large table.
pub const MAX_TEXT: usize = 2 * MAX_BYTES;
/// The most text that can stand beside the table in an output that is still one table.
const MAX_ASIDE: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// The header. The levels of a multi-level header are joined with ` / `.
    pub name: String,
    /// The type, when the output has one (`i64`, `number`).
    pub kind: Option<String>,
    /// A column of the index, not of the data.
    pub index: bool,
    /// Each value that is present is a number.
    pub numeric: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<String>,
    /// This row stands for rows that the output left out.
    pub gap: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: Vec<Row>,
    /// Rows and columns of the original, as the output reports them.
    pub shape: Option<(u64, u64)>,
    pub caption: Option<String>,
    /// The reader stopped at one of its limits.
    pub cut: bool,
}

/// Which rows are drawn, and in what order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    /// The column, and whether the order is descending.
    pub sort: Option<(usize, bool)>,
    pub filter: String,
}

impl Table {
    /// The table of an output's MIME bundle: the data resource, else the HTML when it is one
    /// table.
    pub fn of(bundle: &[(String, String)]) -> Option<Table> {
        let get = |mime: &str| {
            let found = bundle.iter().find(|(m, _)| m == mime);
            found.map(|(_, text)| text.as_str())
        };
        let mut table = get("application/vnd.dataresource+json")
            .and_then(from_resource)
            .or_else(|| get("text/html").and_then(from_html))?;
        if table.shape.is_none() {
            table.shape = get("text/plain").and_then(shape);
        }
        Some(table)
    }

    /// The rows that hold data.
    pub fn held(&self) -> usize {
        self.rows.iter().filter(|row| !row.gap).count()
    }

    /// Whether the original has more than this table.
    pub fn partial(&self) -> bool {
        let data = self.columns.iter().filter(|c| !c.index).count() as u64;
        self.cut
            || self.rows.iter().any(|row| row.gap)
            || self
                .shape
                .is_some_and(|(rows, columns)| rows > self.held() as u64 || columns > data)
    }

    /// One line on the size: `1,000 rows × 12 columns · partial output, 6 rows here`.
    pub fn facts(&self) -> String {
        let data = self.columns.iter().filter(|c| !c.index).count() as u64;
        let held = self.held() as u64;
        let (rows, columns) = self.shape.unwrap_or((held, data));
        let plural =
            |n: u64, one: &str| format!("{} {one}{}", grouped(n), if n == 1 { "" } else { "s" });
        let mut out = format!("{} × {}", plural(rows, "row"), plural(columns, "column"));
        if self.partial() {
            out.push_str(&format!(" · partial output, {} here", plural(held, "row")));
        }
        out
    }

    /// The rows to draw under `view`, as indexes. An order or a filter leaves out the row that
    /// stands for other rows, because its place says nothing then.
    pub fn view(&self, view: &View) -> Vec<usize> {
        let needle = view.filter.trim().to_lowercase();
        let plain = view.sort.is_none() && needle.is_empty();
        let mut rows: Vec<usize> = (0..self.rows.len())
            .filter(|at| plain || !self.rows[*at].gap)
            .filter(|at| {
                needle.is_empty()
                    || self.rows[*at]
                        .cells
                        .iter()
                        .any(|cell| cell.to_lowercase().contains(&needle))
            })
            .collect();
        if let Some((column, descending)) = view.sort.filter(|(c, _)| *c < self.columns.len()) {
            let numeric = self.columns[column].numeric;
            let mut keyed: Vec<(SortKey, usize)> = rows
                .into_iter()
                .map(|at| (SortKey::of(&self.rows[at].cells[column], numeric), at))
                .collect();
            keyed.sort_by(|(a, _), (b, _)| a.order(b, descending));
            rows = keyed.into_iter().map(|(_, at)| at).collect();
        }
        rows
    }

    /// The header and `rows` as tab-separated text. A tab or a line break in a cell is a space.
    pub fn tsv(&self, rows: &[usize]) -> String {
        let line = |cells: &mut dyn Iterator<Item = &str>| {
            cells
                .map(|cell| cell.replace(['\t', '\n', '\r'], " "))
                .collect::<Vec<_>>()
                .join("\t")
        };
        let mut out = line(&mut self.columns.iter().map(|c| c.name.as_str()));
        for row in rows.iter().filter_map(|at| self.rows.get(*at)) {
            out.push('\n');
            out.push_str(&line(&mut row.cells.iter().map(String::as_str)));
        }
        out
    }

    fn finish(mut self) -> Option<Table> {
        if self.columns.is_empty() {
            return None;
        }
        for (at, column) in self.columns.iter_mut().enumerate() {
            let mut some = false;
            column.numeric = self
                .rows
                .iter()
                .filter(|row| !row.gap)
                .map(|row| row.cells[at].as_str())
                .filter(|cell| !missing(cell))
                .all(|cell| {
                    some = true;
                    number(cell).is_some()
                })
                && some;
        }
        Some(self)
    }
}

enum SortKey {
    Number(f64),
    Text(String),
    Missing,
}

impl SortKey {
    fn of(cell: &str, numeric: bool) -> Self {
        match (missing(cell), numeric) {
            (true, _) => Self::Missing,
            (_, true) => number(cell).map_or(Self::Missing, Self::Number),
            (_, false) => Self::Text(cell.to_lowercase()),
        }
    }

    /// A missing value is last in both directions.
    fn order(&self, other: &Self, descending: bool) -> Ordering {
        let order = match (self, other) {
            (Self::Missing, Self::Missing) => return Ordering::Equal,
            (Self::Missing, _) => return Ordering::Greater,
            (_, Self::Missing) => return Ordering::Less,
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            _ => Ordering::Equal,
        };
        if descending { order.reverse() } else { order }
    }
}

/// Whether a cell holds no value: what pandas and polars print for one.
pub fn missing(cell: &str) -> bool {
    matches!(
        cell.trim(),
        "" | "NaN" | "nan" | "None" | "NaT" | "<NA>" | "NA" | "null"
    )
}

/// The number that a cell shows. Thousands separators and a percent sign are allowed.
pub fn number(cell: &str) -> Option<f64> {
    let text = cell.trim();
    let text = text.strip_suffix('%').unwrap_or(text);
    if matches!(text, "inf" | "-inf") {
        return text.parse().ok();
    }
    // `f64` also reads `infinity` and `nan`, which are words in a cell.
    let digits = text.bytes().all(|b| {
        matches!(
            b,
            b'0'..=b'9' | b'.' | b',' | b'-' | b'+' | b'e' | b'E' | b'_'
        )
    });
    if !digits {
        return None;
    }
    text.replace([',', '_'], "").parse().ok()
}

/// `1234567` as `1,234,567`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, c) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The shape that a text reports: `1000 rows × 12 columns` of pandas, `shape: (1_000, 12)` of
/// polars.
pub fn shape(text: &str) -> Option<(u64, u64)> {
    let count = |word: &str| -> Option<u64> { word.replace(['_', ','], "").parse().ok() };
    if let Some((_, rest)) = text.rsplit_once("shape: (") {
        let (pair, _) = rest.split_once(')')?;
        let (rows, columns) = pair.split_once(", ")?;
        return Some((count(rows)?, count(columns)?));
    }
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, '[' | ']'))
        .filter(|word| !word.is_empty())
        .collect();
    words.windows(5).rev().find_map(|w| match w {
        [rows, "rows", "×" | "x", columns, "columns"] => Some((count(rows)?, count(columns)?)),
        _ => None,
    })
}

// ── HTML ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
struct Cell {
    text: String,
    header: bool,
    colspan: usize,
    /// `usize::MAX` for a cell that goes to the end of its section.
    rowspan: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    None,
    Head,
    Body,
}

/// The one table of an HTML output. `None` when the output has no table, several, or more than a
/// table: an input, a picture, a long text.
pub fn from_html(source: &str) -> Option<Table> {
    if source.len() > MAX_BYTES {
        return None;
    }
    let mut depth = 0usize;
    let mut tables = 0usize;
    let mut aside = String::new();
    let mut caption: Option<String> = None;
    let mut in_caption = false;
    let mut section = Section::None;
    let mut rows: Vec<(Section, Vec<Cell>)> = Vec::new();
    let mut open = false; // a cell takes text
    let mut cells = 0usize;
    let mut cut = false;
    for token in html::tokens(source) {
        match token {
            Token::Open(name, attributes) => match name.as_str() {
                "table" => {
                    if depth == 0 {
                        tables += 1;
                        if tables > 1 {
                            return None;
                        }
                    }
                    depth += 1;
                }
                "img" | "svg" | "canvas" | "input" | "select" | "button" | "iframe" | "object"
                | "embed" | "video" | "audio"
                    if depth == 0 =>
                {
                    return None;
                }
                _ if depth != 1 => {
                    if depth > 1 && open {
                        space(&mut rows);
                    }
                }
                "caption" => in_caption = true,
                "thead" | "tbody" | "tfoot" => {
                    open = false;
                    section = if name == "thead" {
                        Section::Head
                    } else {
                        Section::Body
                    };
                }
                "tr" => {
                    open = false;
                    in_caption = false;
                    if rows.len() > MAX_ROWS || cells > MAX_CELLS {
                        cut = true;
                        break;
                    }
                    rows.push((section, Vec::new()));
                }
                "td" | "th" => {
                    if rows.is_empty() {
                        rows.push((section, Vec::new()));
                    }
                    let span = |name| {
                        html::attribute(attributes, name).and_then(|v| v.trim().parse().ok())
                    };
                    let row = &mut rows.last_mut()?.1;
                    open = row.len() < MAX_COLUMNS;
                    if !open {
                        cut = true;
                        continue;
                    }
                    cells += 1;
                    row.push(Cell {
                        text: String::new(),
                        header: name == "th",
                        colspan: span("colspan").unwrap_or(1).clamp(1, MAX_COLUMNS),
                        rowspan: match span("rowspan") {
                            Some(0) => usize::MAX,
                            other => other.unwrap_or(1),
                        },
                    });
                }
                "br" | "p" | "div" | "li" if open => space(&mut rows),
                _ => {}
            },
            Token::Close(name) => match name.as_str() {
                "table" => {
                    depth = depth.saturating_sub(1);
                    open &= depth > 0;
                }
                "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" if depth == 1 => open = false,
                "caption" => in_caption = false,
                "td" | "th" | "p" | "div" | "li" if open => space(&mut rows),
                _ => {}
            },
            Token::Text(text) => {
                if depth == 0 {
                    aside.push_str(&html::decode(text));
                    aside.push(' ');
                } else if in_caption {
                    caption
                        .get_or_insert_default()
                        .push_str(&html::decode(text));
                } else if open && let Some(cell) = rows.last_mut().and_then(|r| r.1.last_mut()) {
                    push_text(&mut cell.text, text);
                }
            }
            Token::Raw(..) => {}
        }
    }
    if tables != 1 {
        return None;
    }
    let shape = shape(&aside);
    if aside.split_whitespace().map(str::len).sum::<usize>() > MAX_ASIDE {
        return None;
    }
    let mut table = assemble(rows)?;
    table.shape = shape;
    table.cut |= cut;
    table.caption = caption
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty());
    table.finish()
}

fn space(rows: &mut [(Section, Vec<Cell>)]) {
    if let Some(cell) = rows.last_mut().and_then(|row| row.1.last_mut()) {
        push_text(&mut cell.text, " ");
    }
}

/// Add a text to a cell, with each run of blanks as one space.
fn push_text(cell: &mut String, text: &str) {
    if cell.len() > MAX_CELL {
        return;
    }
    for c in html::decode(text).chars().take(MAX_CELL) {
        if !c.is_whitespace() {
            cell.push(c);
        } else if !cell.is_empty() && !cell.ends_with(' ') {
            cell.push(' ');
        }
    }
}

/// The rows of one section as a full grid: each cell of a span holds the text of the span.
/// `held` counts the text of every section against [`MAX_TEXT`].
fn expand(rows: Vec<Vec<Cell>>, held: &mut usize, cut: &mut bool) -> Vec<Vec<(String, bool)>> {
    // By column: how many more rows the cell above covers, its text, and whether it is a header.
    let mut above: Vec<Option<(usize, Rc<str>, bool)>> = Vec::new();
    let mut out = Vec::new();
    let mut total = 0usize;
    for row in rows {
        let mut line: Vec<(String, bool)> = Vec::new();
        let take_above = |line: &mut Vec<(String, bool)>, above: &mut Vec<_>| {
            while let Some(slot) = above.get_mut(line.len()) {
                let Some((left, text, header)): &mut Option<(usize, Rc<str>, bool)> = slot else {
                    break;
                };
                line.push((text.to_string(), *header));
                *left -= 1;
                if *left == 0 {
                    *slot = None;
                }
            }
        };
        for cell in row {
            take_above(&mut line, &mut above);
            let text: Rc<str> = cell.text.trim().into();
            for _ in 0..cell.colspan {
                if line.len() >= MAX_COLUMNS {
                    *cut = true;
                    break;
                }
                if cell.rowspan > 1 {
                    if above.len() <= line.len() {
                        above.resize(line.len() + 1, None);
                    }
                    above[line.len()] = Some((cell.rowspan - 1, text.clone(), cell.header));
                }
                line.push((text.to_string(), cell.header));
            }
        }
        take_above(&mut line, &mut above);
        total += line.len();
        *held += line.iter().map(|(text, _)| text.len()).sum::<usize>();
        out.push(line);
        if total > MAX_CELLS || *held > MAX_TEXT {
            *cut = true;
            break;
        }
    }
    out
}

fn assemble(rows: Vec<(Section, Vec<Cell>)>) -> Option<Table> {
    // With no `thead`, the rows of header cells at the top are the header.
    let no_head = rows.iter().all(|(section, _)| *section != Section::Head);
    let (mut head, mut body) = (Vec::new(), Vec::new());
    for (section, row) in rows.into_iter().filter(|(_, row)| !row.is_empty()) {
        let header = match section {
            Section::Head => true,
            _ => no_head && body.is_empty() && row.iter().all(|cell| cell.header),
        };
        if header {
            head.push(row);
        } else {
            body.push(row);
        }
    }
    let (mut held, mut cut) = (0, false);
    let head = expand(head, &mut held, &mut cut);
    let body = expand(body, &mut held, &mut cut);
    let width = head.iter().chain(&body).map(Vec::len).max()?;
    if width == 0 || (body.is_empty() && head.is_empty()) {
        return None;
    }

    // The index columns are the header cells at the start of every row of data.
    let index = match body.is_empty() {
        true => 0,
        false => (0..width)
            .take_while(|at| {
                body.iter()
                    .all(|row| row.get(*at).is_some_and(|(_, header)| *header))
            })
            .count(),
    };
    let index = if index == width { 0 } else { index };

    // polars writes the types as a second row of ordinary cells.
    let (kinds, mut levels): (Vec<_>, Vec<_>) = head.into_iter().partition(|row| {
        !no_head && row.iter().all(|(_, header)| !header) && row.iter().any(|(t, _)| !t.is_empty())
    });
    let mut kinds = kinds;
    // A table whose whole header is ordinary cells still has names.
    if levels.is_empty() && !kinds.is_empty() {
        levels.push(kinds.remove(0));
    }
    let at = |row: &[(String, bool)], column: usize| {
        row.get(column)
            .map_or("", |(text, _)| text.as_str())
            .to_string()
    };
    // pandas gives the names of the index a header row of their own, with nothing over the data.
    let names = levels
        .last()
        .filter(|row| {
            levels.len() > 1
                && index > 0
                && (0..index).any(|c| !at(row, c).is_empty())
                && (index..width).all(|c| at(row, c).is_empty())
        })
        .cloned();
    if names.is_some() {
        levels.pop();
    }
    let columns = (0..width)
        .map(|column| {
            let name = match &names {
                Some(names) if column < index => at(names, column),
                _ => {
                    let mut parts: Vec<String> = Vec::new();
                    for level in &levels {
                        let text = at(level, column);
                        if !text.is_empty() && parts.last() != Some(&text) {
                            parts.push(text);
                        }
                    }
                    parts.join(" / ")
                }
            };
            Column {
                name: name.trim_matches(['\u{a0}', ' ']).to_string(),
                kind: kinds
                    .first()
                    .map(|row| at(row, column))
                    .filter(|kind| !kind.is_empty()),
                index: column < index,
                numeric: false,
            }
        })
        .collect();
    let rows = body
        .into_iter()
        .map(|row| {
            let mut cells: Vec<String> = row.into_iter().map(|(text, _)| text).collect();
            cells.resize(width, String::new());
            let gap = cells
                .iter()
                .all(|cell| matches!(cell.as_str(), "..." | "…" | "⋮" | "&vellip;"));
            Row { cells, gap }
        })
        .collect();
    Some(Table {
        columns,
        rows,
        shape: None,
        caption: None,
        cut,
    })
}

// ── A data resource ─────────────────────────────────────────────────

/// A table of `application/vnd.dataresource+json`: the fields of its schema, and one object for
/// each row.
pub fn from_resource(text: &str) -> Option<Table> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let root = json::parse(text).ok()?;
    let schema = root.get("schema")?;
    let fields = schema.get("fields")?.as_array()?;
    let data = root.get("data")?.as_array()?;
    let shown = |value: &Json| match value {
        Json::Str(text) => text.chars().take(MAX_CELL).collect(),
        Json::Num(text) => text.clone(),
        Json::Bool(true) => "True".to_string(),
        Json::Bool(false) => "False".to_string(),
        Json::Null => String::new(),
        other => {
            let style = Style {
                indent: None,
                trailing_newline: false,
            };
            json::write(other, style).chars().take(MAX_CELL).collect()
        }
    };
    let key: Vec<&str> = match schema.get("primaryKey") {
        Some(Json::Arr(keys)) => keys.iter().filter_map(Json::as_str).collect(),
        Some(Json::Str(key)) => vec![key],
        _ => Vec::new(),
    };
    let mut names = Vec::new();
    let mut columns = Vec::new();
    for field in fields.iter().take(MAX_COLUMNS) {
        let name = match field.get("name")? {
            Json::Arr(levels) => {
                let levels: Vec<String> = levels.iter().map(shown).collect();
                levels.join(" / ")
            }
            other => shown(other),
        };
        columns.push(Column {
            kind: field.get("type").and_then(Json::as_str).map(str::to_string),
            index: key.contains(&name.as_str()),
            name: name.clone(),
            numeric: false,
        });
        names.push(name);
    }
    let most = MAX_ROWS.min(MAX_CELLS / columns.len().max(1));
    let rows = data
        .iter()
        .take(most)
        .map(|row| {
            // The pairs are in the order of the fields. The name decides when they are not.
            let pairs: &[(String, Json)] = match row {
                Json::Obj(pairs) => pairs,
                _ => &[],
            };
            let cells = names.iter().enumerate().map(|(at, name)| {
                let held = match pairs.get(at) {
                    Some((found, value)) if found == name => Some(value),
                    other => row
                        .get(name)
                        // A name with several levels is written as one text in the row.
                        .or(other
                            .filter(|_| pairs.len() == fields.len())
                            .map(|(_, v)| v)),
                };
                held.map(shown).unwrap_or_default()
            });
            Row {
                cells: cells.collect(),
                gap: false,
            }
        })
        .collect();
    Table {
        columns,
        rows,
        shape: None,
        caption: None,
        cut: fields.len() > MAX_COLUMNS || data.len() > most,
    }
    .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(table: &Table) -> Vec<&str> {
        table.columns.iter().map(|c| c.name.as_str()).collect()
    }

    fn cells(table: &Table, row: usize) -> Vec<&str> {
        table.rows[row].cells.iter().map(String::as_str).collect()
    }

    #[test]
    fn a_pandas_frame() {
        let t = from_html(include_str!("../fixtures/frame.html")).unwrap();
        assert_eq!(names(&t), ["", "name", "price", "n", "when"]);
        assert_eq!(
            cells(&t, 1),
            ["1", "<b>Bo</b>", "-3.25", "20", "2024-03-01"]
        );
        assert_eq!(cells(&t, 0)[1], "Ada & Co");
        let numeric: Vec<bool> = t.columns.iter().map(|c| c.numeric).collect();
        assert_eq!(numeric, [true, false, true, true, false]);
        assert!(t.columns[0].index && !t.columns[1].index);
        assert_eq!(t.facts(), "4 rows × 4 columns");
        assert!(!t.partial());
    }

    #[test]
    fn a_truncated_frame_keeps_its_shape() {
        let t = from_html(include_str!("../fixtures/truncated.html")).unwrap();
        assert_eq!(t.shape, Some((1000, 12)));
        assert_eq!(t.held(), 6);
        assert!(t.rows[3].gap && t.partial());
        assert_eq!(names(&t), ["", "c0", "c1", "c2", "...", "c9", "c10", "c11"]);
        assert!(t.columns[1].numeric && !t.columns[4].numeric);
        assert_eq!(
            t.facts(),
            "1,000 rows × 12 columns · partial output, 6 rows here"
        );
        let down = View {
            sort: Some((1, true)),
            ..View::default()
        };
        assert_eq!(t.view(&down), [6, 5, 4, 2, 1, 0]);
    }

    #[test]
    fn a_multi_index() {
        let t = from_html(include_str!("../fixtures/multi.html")).unwrap();
        assert_eq!(
            names(&t),
            ["k", "i", "X / lo", "X / hi", "Y / lo", "Y / hi"]
        );
        assert_eq!(cells(&t, 1), ["a", "2", "4", "5", "6", "7"]);
        assert_eq!(t.columns.iter().filter(|c| c.index).count(), 2);
    }

    #[test]
    fn a_styler_and_its_caption() {
        let t = from_html(include_str!("../fixtures/styler.html")).unwrap();
        assert_eq!(t.caption.as_deref(), Some("Prices"));
        assert_eq!(names(&t), ["", "name", "price", "n", "when"]);
        // The styler writes a cell's own markup as markup: the text stays, the tag does not.
        assert_eq!(cells(&t, 1)[1], "Bo");
    }

    #[test]
    fn a_polars_frame() {
        let html = "<div><style>td{}</style><small>shape: (1_000, 2)</small><table border=\"1\" class=\"dataframe\">\
            <thead><tr><th>a</th><th>b</th></tr><tr><td>i64</td><td>str</td></tr></thead>\
            <tbody><tr><td>1</td><td>&quot;x&quot;</td></tr><tr><td>&hellip;</td><td>&hellip;</td></tr></tbody></table></div>";
        let t = from_html(html).unwrap();
        assert_eq!(names(&t), ["a", "b"]);
        assert_eq!(t.columns[0].kind.as_deref(), Some("i64"));
        assert_eq!(t.shape, Some((1000, 2)));
        assert!(t.rows[1].gap && t.columns[0].numeric);
    }

    #[test]
    fn a_data_resource() {
        let t = from_resource(include_str!("../fixtures/resource.json")).unwrap();
        assert_eq!(names(&t), ["index", "name", "price", "n"]);
        assert!(t.columns[0].index && t.columns[2].numeric);
        assert_eq!(cells(&t, 2), ["2", "Cy", "", "100"]);
        // The plain text beside it has the shape that the resource does not.
        let bundle = vec![
            (
                "application/vnd.dataresource+json".to_string(),
                include_str!("../fixtures/resource.json").to_string(),
            ),
            (
                "text/plain".to_string(),
                "   name\n0  Ada\n\n[1000 rows x 3 columns]".to_string(),
            ),
        ];
        assert_eq!(Table::of(&bundle).unwrap().shape, Some((1000, 3)));
    }

    #[test]
    fn only_one_table_is_a_table() {
        let one = "<table><tr><th>a</th></tr><tr><td>1</td></tr></table>";
        assert_eq!(names(&from_html(one).unwrap()), ["a"]);
        assert_eq!(from_html(&format!("{one}{one}")), None);
        assert_eq!(from_html(&format!("<img src=x>{one}")), None);
        assert_eq!(
            from_html(&format!("<p>{}</p>{one}", "word ".repeat(80))),
            None
        );
        assert_eq!(from_html("<b>no table</b>"), None);
        assert_eq!(from_html("<table></table>"), None);
        // A table in a cell is the text of the cell.
        let nested = format!("<table><tr><td>x{one}y</td><td>2</td></tr></table>");
        assert_eq!(cells(&from_html(&nested).unwrap(), 0), ["x a 1 y", "2"]);
    }

    #[test]
    fn spans_that_lie() {
        let html = "<table><tr><td rowspan=0>a</td><td colspan=99999>b</td></tr><tr><td>c</td></tr><tr></tr></table>";
        let t = from_html(html).unwrap();
        assert_eq!(t.columns.len(), MAX_COLUMNS);
        assert!(t.cut);
        assert_eq!(t.rows[1].cells[0], "a");
        let html = "<table><tr><td rowspan=18446744073709551615>a</td></tr><tr><td rowspan=x>b</td></tr></table>";
        assert_eq!(cells(&from_html(html).unwrap(), 1), ["a", "b"]);
    }

    #[test]
    fn malformed_tables_never_panic() {
        let html = include_str!("../fixtures/multi.html");
        for (at, _) in html.char_indices().step_by(3) {
            let _ = from_html(&html[..at]);
            let _ = from_html(&html[at..]);
        }
        let json = include_str!("../fixtures/resource.json");
        for (at, _) in json.char_indices() {
            let _ = from_resource(&json[..at]);
        }
        assert_eq!(
            from_resource(r#"{"schema":{"fields":[]},"data":[1]}"#),
            None
        );
        assert!(from_resource(r#"{"schema":{"fields":[{"name":"a"}]},"data":[1,{}]}"#).is_some());
    }

    #[test]
    fn a_large_table_is_cut() {
        let row = format!("<tr>{}</tr>", "<td>1</td>".repeat(100));
        let t = from_html(&format!("<table>{}</table>", row.repeat(10_000))).unwrap();
        assert!(t.cut && t.partial());
        assert!(t.rows.len() * 100 <= MAX_CELLS + 200);
    }

    #[test]
    fn a_span_does_not_multiply_its_text_without_a_limit() {
        let long = "x".repeat(MAX_CELL);
        // Fewer cells and columns than the other limits allow: only the text is too much.
        let rows = "<tr><td></td></tr>".repeat(200);
        for (open, close) in [("", ""), ("<thead>", "</thead>")] {
            let html = format!(
                "<table>{open}<tr><td rowspan=20000 colspan=400>{long}</td></tr>{rows}{close}\
                 <tr><td>1</td></tr></table>"
            );
            let t = from_html(&html).unwrap();
            assert!(t.cut);
            let names = t.columns.iter().map(|c| c.name.len()).sum::<usize>();
            let cells = t.rows.iter().flat_map(|r| &r.cells).map(String::len);
            assert!(names + cells.sum::<usize>() <= MAX_TEXT + MAX_COLUMNS * MAX_CELL);
        }
        // An ordinary span keeps its text in each cell.
        let t =
            from_html("<table><tr><td rowspan=2>a</td><td>1</td></tr><tr><td>2</td></tr></table>");
        assert_eq!(cells(&t.unwrap(), 1), ["a", "2"]);
    }

    #[test]
    fn order_filter_and_copy() {
        let t = from_html(include_str!("../fixtures/frame.html")).unwrap();
        let sort = |column, down| {
            t.view(&View {
                sort: Some((column, down)),
                filter: String::new(),
            })
        };
        assert_eq!(
            sort(3, false),
            [3, 0, 1, 2],
            "3, 20, 100 is a number's order"
        );
        assert_eq!(sort(2, false), [1, 3, 0, 2], "a missing value is last");
        assert_eq!(sort(2, true), [0, 3, 1, 2], "and last when descending");
        assert_eq!(sort(1, false), [1, 0, 2, 3]);
        let found = t.view(&View {
            sort: None,
            filter: " ADA ".into(),
        });
        assert_eq!(found, [0]);
        assert_eq!(
            t.tsv(&found),
            "\tname\tprice\tn\twhen\n0\tAda & Co\t1200.50\t3\t2024-01-02"
        );
        assert_eq!(
            t.view(&View {
                sort: Some((99, true)),
                filter: String::new()
            })
            .len(),
            4
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(number("1,234.5"), Some(1234.5));
        assert_eq!(number("-3e-4"), Some(-3e-4));
        assert_eq!(number("12%"), Some(12.));
        assert_eq!(number("inf"), Some(f64::INFINITY));
        assert_eq!(number("2024-01-02"), None);
        assert_eq!(number("infinity"), None);
        assert_eq!(number("$5"), None);
        assert!(missing("NaT") && missing("<NA>") && !missing("0"));
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
