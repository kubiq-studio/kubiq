//! One change to a file's text.
//!
//! **An edit rewrites only the block it changes.** Comments, order, quoting and keys Kubiq does not
//! know survive everywhere else. Each edit is checked: the new text must parse to the old value
//! with exactly that change. An edit that cannot be made so is refused, and the text stays.

use serde_yaml::{Mapping, Value};

use crate::model::{Auth, Body, Example, Pair, Param, Variable};
use crate::read::{self, ReadError};
use crate::scan::{Block, Entry, Lines, classify, trailing_comment};
use crate::shape::{self, text};
use crate::{OPENCOLLECTION_VERSION, emit};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error("This file has a layout that Kubiq cannot edit in place. Edit it as YAML.")]
    Layout,
    #[error("The request has no example {0}.")]
    NoExample(usize),
}

/// A field of a request. In an example, the field that example overrides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Method(String),
    Url(String),
    Headers(Vec<Pair>),
    Params(Vec<Param>),
    Body(Body),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Name(String),
    /// `example: None` sets the request's own field.
    Field {
        example: Option<usize>,
        field: Field,
    },
    Auth(Auth),
    Docs(String),
    AddExample(Example),
    RenameExample {
        at: usize,
        name: String,
    },
    RemoveExample(usize),
    /// Keep a response in an example.
    SetResponse {
        at: usize,
        response: crate::model::SavedResponse,
    },
    /// The whole variable list of an environment file.
    EnvironmentVariables(Vec<Variable>),
}

/// The text with the edit made. An unknown key of a pair that the edit keeps (a `description`)
/// stays with the pair of the same name, or with the one pair that the edit renames.
pub fn apply(source: &str, edit: &Edit) -> Result<String, EditError> {
    let old = read::document(source)?;
    let mut new = old.clone();
    change(&mut new, edit)?;
    // Mapping equality ignores order, so this is "nothing changed".
    if new == old {
        return Ok(source.to_string());
    }
    // Rewrite as little as possible. When the result does not check, rewrite a larger block.
    for depth in [usize::MAX, 4, 3, 2, 1, 0] {
        for block in [true, false] {
            if let Some(out) = splice(source, &old, &new, depth, block)
                && read::document(&out).is_ok_and(|read| read == new)
            {
                return Ok(out);
            }
        }
    }
    Err(EditError::Layout)
}

/// The text of a new request file.
pub fn new_request(name: &str, method: &str, url: &str, seq: i64) -> String {
    write_request(&crate::model::Request {
        name: name.to_string(),
        seq: Some(seq),
        method: method.to_string(),
        url: url.to_string(),
        auth: Auth::Inherit,
        ..Default::default()
    })
}

/// A whole request as a new file's text: a pasted curl command.
pub fn write_request(request: &crate::model::Request) -> String {
    emit::document(&shape::request(request))
}

pub fn new_folder(name: &str, seq: i64) -> String {
    let mut map = Mapping::new();
    map.insert(text("info"), shape::info(name, Some("folder"), Some(seq)));
    emit::document(&map)
}

pub fn new_collection(name: &str) -> String {
    let mut map = Mapping::new();
    map.insert(text("opencollection"), text(OPENCOLLECTION_VERSION));
    map.insert(text("info"), shape::info(name, None, None));
    map.insert(text("bundled"), Value::Bool(false));
    emit::document(&map)
}

pub fn new_environment(name: &str) -> String {
    let mut map = Mapping::new();
    map.insert(text("name"), text(name));
    emit::document(&map)
}

/// Make the change on the parsed file.
fn change(doc: &mut Mapping, edit: &Edit) -> Result<(), EditError> {
    match edit {
        Edit::Name(name) => {
            let info = shape::child(doc, "info", shape::TOP);
            shape::set(info, "name", text(name.clone()), &["name"]);
        }
        Edit::Field {
            example: None,
            field,
        } => {
            let http = shape::child(doc, "http", shape::TOP);
            let order = shape::HTTP;
            match field {
                Field::Method(method) => {
                    let method = method.to_ascii_uppercase();
                    let same = http
                        .get("method")
                        .is_some_and(|m| read::string(m).eq_ignore_ascii_case(&method));
                    if !same {
                        shape::set(http, "method", text(method), order);
                    }
                }
                Field::Url(url) => shape::set(http, "url", text(url.clone()), order),
                Field::Headers(list) => {
                    let value = shape::filled(shape::pairs(http.get("headers"), list));
                    shape::set_or_remove(http, "headers", value, order);
                }
                Field::Params(list) => {
                    let value = shape::filled(shape::params(http.get("params"), list));
                    shape::set_or_remove(http, "params", value, order);
                }
                Field::Body(body) => {
                    let value = shape::body(http.get("body"), body);
                    shape::set_or_remove(http, "body", value, order);
                }
            }
        }
        Edit::Field {
            example: Some(at),
            field,
        } => {
            let request_body = doc.get("http").and_then(|http| http.get("body")).is_some();
            let example = example(doc, *at)?;
            let request = shape::child(example, "request", shape::EXAMPLE);
            let order = shape::EXAMPLE_REQUEST;
            match field {
                Field::Method(method) => {
                    shape::set(request, "method", text(method.to_ascii_uppercase()), order);
                }
                Field::Url(url) => shape::set(request, "url", text(url.clone()), order),
                Field::Headers(list) => {
                    let value = shape::pairs(request.get("headers"), list);
                    shape::set(request, "headers", value, order);
                }
                Field::Params(list) => {
                    let value = shape::params(request.get("params"), list);
                    shape::set(request, "params", value, order);
                }
                Field::Body(body)
                    if *body == Body::None
                        && !request_body
                        // A list of titled variants keeps the ones that are not selected.
                        && !request.get("body").is_some_and(Value::is_sequence) =>
                {
                    shape::remove(request, "body");
                }
                Field::Body(body) => {
                    let value = shape::example_body(request.get("body"), body);
                    shape::set(request, "body", value, order);
                }
            }
        }
        Edit::Auth(auth) => {
            let http = shape::child(doc, "http", shape::TOP);
            let value = shape::auth(http.get("auth"), auth);
            shape::set_or_remove(http, "auth", value, shape::HTTP);
            if let Some(Value::Mapping(runtime)) = doc.get_mut("runtime") {
                shape::remove(runtime, "auth");
            }
        }
        Edit::Docs(docs) => {
            if docs.is_empty() {
                shape::remove(doc, "docs");
            } else if let Some(Value::Mapping(map)) = doc.get_mut("docs") {
                shape::set(map, "content", text(docs.clone()), &["content", "type"]);
            } else {
                shape::set(doc, "docs", text(docs.clone()), shape::TOP);
            }
        }
        Edit::AddExample(example) => {
            let value = shape::example(example);
            match doc.get_mut("examples") {
                Some(Value::Sequence(list)) => list.push(value),
                _ => shape::set(doc, "examples", Value::Sequence(vec![value]), shape::TOP),
            }
        }
        Edit::RenameExample { at, name } => {
            let example = example(doc, *at)?;
            shape::set(example, "name", text(name.clone()), shape::EXAMPLE);
        }
        Edit::RemoveExample(at) => {
            example(doc, *at)?;
            let empty = match doc.get_mut("examples") {
                Some(Value::Sequence(list)) => {
                    list.remove(*at);
                    list.is_empty()
                }
                _ => false,
            };
            if empty {
                shape::remove(doc, "examples");
            }
        }
        Edit::SetResponse { at, response } => {
            let example = example(doc, *at)?;
            shape::set(
                example,
                "response",
                shape::response(response),
                shape::EXAMPLE,
            );
        }
        Edit::EnvironmentVariables(list) => {
            let value = shape::filled(shape::variables(doc.get("variables"), list));
            shape::set_or_remove(doc, "variables", value, shape::ENVIRONMENT);
        }
    }
    Ok(())
}

fn example(doc: &mut Mapping, at: usize) -> Result<&mut Mapping, EditError> {
    match doc.get_mut("examples") {
        Some(Value::Sequence(list)) => match list.get_mut(at) {
            Some(Value::Mapping(map)) => Ok(map),
            _ => Err(EditError::NoExample(at)),
        },
        _ => Err(EditError::NoExample(at)),
    }
}

/// Lines `start..end` become `lines`.
struct Splice {
    start: usize,
    end: usize,
    lines: Vec<String>,
}

struct Patcher<'a> {
    lines: Lines<'a>,
    splices: Vec<Splice>,
    depth: usize,
    block: bool,
}

/// The text with the difference between `old` and `new` written into it.
fn splice(source: &str, old: &Mapping, new: &Mapping, depth: usize, block: bool) -> Option<String> {
    let bom = if source.starts_with('\u{feff}') {
        "\u{feff}"
    } else {
        ""
    };
    let source = &source[bom.len()..];
    let eol = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let full: Vec<&str> = source.split_inclusive('\n').collect();
    let bare: Vec<&str> = full
        .iter()
        .map(|line| line.trim_end_matches('\n').trim_end_matches('\r'))
        .collect();
    let kinds = classify(&bare);
    let start = kinds
        .iter()
        .position(|k| matches!(k, crate::scan::Kind::Code(_)))?;
    let crate::scan::Kind::Code(col) = kinds[start] else {
        return None;
    };
    let mut patcher = Patcher {
        lines: Lines { text: bare, kinds },
        splices: Vec::new(),
        depth,
        block,
    };
    let root = Block {
        start,
        col,
        end: full.len(),
    };
    patcher.mapping(root, old, new, 0)?;

    let mut splices = patcher.splices;
    // Stable, so two insertions at one line keep their order.
    splices.sort_by_key(|s| (s.start, s.end));
    let mut out = String::from(bom);
    let mut at = 0;
    for splice in splices {
        if splice.start < at {
            return None;
        }
        out.extend(full[at..splice.start].iter().copied());
        if !splice.lines.is_empty() && !out.is_empty() && !out.ends_with(['\n', '\u{feff}']) {
            out.push_str(eol);
        }
        for line in &splice.lines {
            out.push_str(line);
            out.push_str(eol);
        }
        at = splice.end;
    }
    out.extend(full[at..].iter().copied());
    if !source.ends_with('\n') && out.ends_with(eol) {
        out.truncate(out.len() - eol.len());
    }
    Some(out)
}

impl Patcher<'_> {
    fn mapping(&mut self, block: Block, old: &Mapping, new: &Mapping, level: usize) -> Option<()> {
        let entries = self.lines.entries(block, false)?;
        if entries.len() != old.len()
            || !entries
                .iter()
                .zip(old.keys())
                .all(|(e, k)| k.as_str() == Some(e.name.as_str()))
        {
            return None;
        }
        // Whether the first entry shares its line with the `-` of an item.
        let on_dash = !self.lines.text[block.start][..block.col].trim().is_empty();

        for (i, (entry, (key, old_value))) in entries.iter().zip(old).enumerate() {
            match new.get(key) {
                None => {
                    if i == 0 && on_dash {
                        return None;
                    }
                    let mut start = entry.start;
                    // Do not leave two blank lines where one block was.
                    let blank =
                        |at: usize| self.lines.text.get(at).is_none_or(|l| l.trim().is_empty());
                    if level == 0 && start > 0 && blank(start - 1) && blank(entry.end) {
                        start -= 1;
                    }
                    self.splices.push(Splice {
                        start,
                        end: entry.end,
                        lines: Vec::new(),
                    });
                }
                Some(new_value) if new_value != old_value => {
                    self.entry(entry, key, old_value, new_value, level)?;
                }
                Some(_) => {}
            }
        }

        let mut after: Option<usize> = None;
        for (key, value) in new {
            if let Some(found) = entries
                .iter()
                .find(|e| key.as_str() == Some(e.name.as_str()))
            {
                after = Some(found.end);
                continue;
            }
            let at = match after {
                Some(at) => at,
                None if on_dash => return None,
                None => entries.first()?.start,
            };
            let mut lines = emit::entry(key, value, block.col, self.block);
            if level == 0 && key.as_str().is_some_and(|k| emit::SPACED.contains(&k)) {
                if after.is_some() {
                    lines.insert(0, String::new());
                } else {
                    lines.push(String::new());
                }
            }
            self.splices.push(Splice {
                start: at,
                end: at,
                lines,
            });
        }
        Some(())
    }

    /// Patch the block under `entry`. `false` when it has to be written whole.
    fn descend(&mut self, entry: &Entry, old: &Value, new: &Value, level: usize) -> bool {
        if level >= self.depth {
            return false;
        }
        let Some((block, sequence)) = self.lines.value_block(entry) else {
            return false;
        };
        let mark = self.splices.len();
        let done = match (old, new) {
            (Value::Mapping(old), Value::Mapping(new)) if !sequence && !new.is_empty() => {
                self.mapping(block, old, new, level + 1)
            }
            (Value::Sequence(old), Value::Sequence(new)) if sequence && !new.is_empty() => {
                self.sequence(block, old, new, level + 1)
            }
            _ => None,
        };
        if done.is_none() {
            self.splices.truncate(mark);
        }
        done.is_some()
    }

    fn entry(
        &mut self,
        entry: &Entry,
        key: &Value,
        old: &Value,
        new: &Value,
        level: usize,
    ) -> Option<()> {
        if self.descend(entry, old, new, level) {
            return Some(());
        }
        let line = self.lines.text[entry.start];
        let mut lines = emit::entry(key, new, entry.col, self.block);
        // Keep what stands before the key (`- `) and the key as written.
        let written = &line[..entry.value];
        let head = lines[0].find(':').map(|at| at + 1)?;
        lines[0].replace_range(..head, written);
        if let Some(comment) = trailing_comment(line, entry.value) {
            lines[0].push_str(comment);
        }
        self.splices.push(Splice {
            start: entry.start,
            end: entry.end,
            lines,
        });
        Some(())
    }

    fn sequence(&mut self, block: Block, old: &[Value], new: &[Value], level: usize) -> Option<()> {
        let items = self.lines.entries(block, true)?;
        if items.len() != old.len() {
            return None;
        }
        let mut at = 0;
        for (from, to) in align(old, new) {
            match (from, to) {
                (Some(i), Some(j)) => {
                    let item = &items[i];
                    if old[i] != new[j] && !self.descend(item, &old[i], &new[j], level) {
                        self.splices.push(Splice {
                            start: item.start,
                            end: item.end,
                            lines: emit::item(&new[j], block.col, self.block),
                        });
                    }
                    at = item.end;
                }
                (Some(i), None) => {
                    self.splices.push(Splice {
                        start: items[i].start,
                        end: items[i].end,
                        lines: Vec::new(),
                    });
                    at = items[i].end;
                }
                (None, Some(j)) => {
                    let start = if at == 0 { items.first()?.start } else { at };
                    self.splices.push(Splice {
                        start,
                        end: start,
                        lines: emit::item(&new[j], block.col, self.block),
                    });
                }
                (None, None) => {}
            }
        }
        Some(())
    }
}

/// Which old item becomes which new one. Items of one name stay together, and what is left between
/// two of those pairs up in order, so a rename changes the item in place.
fn align(old: &[Value], new: &[Value]) -> Vec<(Option<usize>, Option<usize>)> {
    let id = |v: &Value| v.get("name").cloned().unwrap_or_else(|| v.clone());
    let a: Vec<Value> = old.iter().map(id).collect();
    let b: Vec<Value> = new.iter().map(id).collect();
    // Longest common subsequence. The lists of a request are short.
    let mut len = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            len[i][j] = if a[i] == b[j] {
                len[i + 1][j + 1] + 1
            } else {
                len[i + 1][j].max(len[i][j + 1])
            };
        }
    }
    let mut anchors = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            anchors.push((i, j));
            i += 1;
            j += 1;
        } else if len[i + 1][j] >= len[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    anchors.push((a.len(), b.len()));
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (to_i, to_j) in anchors {
        while i < to_i || j < to_j {
            out.push(((i < to_i).then_some(i), (j < to_j).then_some(j)));
            i = (i + 1).min(to_i);
            j = (j + 1).min(to_j);
        }
        if to_i < a.len() {
            out.push((Some(to_i), Some(to_j)));
            i += 1;
            j += 1;
        }
    }
    out
}
