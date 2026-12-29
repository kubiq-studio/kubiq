//! Problems of a manifest with their places, and changes that keep its comments and its order.
//!
//! The manifest editor and an agent work on the text of `space.toml`. Nothing here reads a file, so
//! the interface can check a manifest while the user types.

use toml::de::{DeTable, DeValue};
use toml_edit::{
    Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value as Toml,
};

use crate::api;
use crate::grants::{self, Asker};
use crate::manifest::{self, Manifest};
use crate::paths::place;
use crate::permissions::PermissionRow;
use crate::work::{Problem, Severity};

/// The JSON Schema of `space.toml`, for an editor and for an agent.
pub const SCHEMA: &str = include_str!("../sdk/space.schema.json");

/// What a text says as a manifest.
#[derive(Clone, Debug, Default)]
pub struct Diagnosis {
    /// `None` when an error stops the reading.
    pub manifest: Option<Manifest>,
    pub problems: Vec<Problem>,
    /// What the consent card asks.
    pub asks: Vec<PermissionRow>,
}

impl Diagnosis {
    pub fn errors(&self) -> usize {
        let errors = self.problems.iter();
        errors.filter(|p| p.level == Severity::Error).count()
    }
}

/// Read a manifest and name every problem with its place.
pub fn diagnose(text: &str) -> Diagnosis {
    match Manifest::parse(text) {
        Err(why) => Diagnosis {
            // The form still shows what it can read.
            manifest: toml::from_str(text).ok(),
            problems: problems(text, &why),
            asks: Vec::new(),
        },
        Ok(manifest) => {
            let mut problems = Vec::new();
            if manifest.space.api.is_none() {
                let words = api::missing(api::newest(api::lines()));
                problems.push(problem(&words, key_place(text, "space"), Severity::Warning));
            }
            for (name, lib) in &manifest.libs {
                if lib.sha256.is_none() {
                    let key = format!("libs.{name}");
                    problems.push(problem(
                        &unpinned(&key),
                        key_place(text, &key),
                        Severity::Warning,
                    ));
                }
            }
            for shell in &manifest.permissions.shell {
                let open = manifest::shell_names(&shell.command);
                for (name, _) in open.iter().filter(|(_, quoted)| !quoted) {
                    problems.push(problem(
                        &format!(
                            "permissions.shell.{}: `${name}` is outside double quotes, so the shell splits its value. Write `\"${name}\"`.",
                            shell.name
                        ),
                        key_place(text, "permissions.shell"),
                        Severity::Warning,
                    ));
                }
                if !shell.params.is_empty()
                    && let Some(what) = manifest::shell_reads_again(&shell.command)
                {
                    problems.push(problem(
                        &format!(
                            "permissions.shell.{}: `{what}` can read a value as code, also inside double quotes. Only the expressions of `params` protect the line then.",
                            shell.name
                        ),
                        key_place(text, "permissions.shell"),
                        Severity::Warning,
                    ));
                }
            }
            Diagnosis {
                asks: grants::asks(&manifest, &Asker::default()),
                manifest: Some(manifest),
                problems,
            }
        }
    }
}

pub(crate) fn unpinned(key: &str) -> String {
    format!(
        "{key} has no sha256, so a changed file is not noticed. A package needs it. Pin the libraries to add it."
    )
}

/// The value at a dotted path of the manifest, such as `space.id`. A list has no names, so the path
/// ends at the first one.
pub fn key_place(text: &str, path: &str) -> Option<(u32, u32)> {
    let table = DeTable::parse(text).ok()?;
    let mut table: &DeTable = table.get_ref();
    let mut found = None;
    for part in path.split('.') {
        let Some((key, value)) = table.iter().find(|(k, _)| k.get_ref().as_ref() == part) else {
            break;
        };
        found = Some(key.span().start);
        match value.get_ref() {
            DeValue::Table(inner) => table = inner,
            _ => break,
        }
    }
    Some(place(text, found?))
}

pub(crate) fn problem(text: &str, place: Option<(u32, u32)>, level: Severity) -> Problem {
    let (line, col) = place.unwrap_or_default();
    Problem {
        level,
        file: manifest::FILE.into(),
        line,
        col,
        text: text.to_string(),
    }
}

/// Why the manifest does not read, with the place of each reason. `why` is the error of
/// [`Manifest::parse`].
pub(crate) fn problems(text: &str, why: &str) -> Vec<Problem> {
    let parsed = toml::from_str::<Manifest>(text).err();
    // A manifest of a later version is refused for that, and not for the key that it holds.
    if let Some(e) = parsed.filter(|e| e.to_string() == why) {
        let at = e.span().map(|s| place(text, s.start));
        return vec![problem(e.message(), at, Severity::Error)];
    }
    let named = |line: &str| {
        let key = line.split([' ', ':', '[']).next().unwrap_or_default();
        key_place(text, key.trim_matches('`'))
    };
    why.lines()
        .map(|line| problem(line, named(line), Severity::Error))
        .collect()
}

/// A JSON value as TOML. TOML has no null, so a `null` inside a list or a table is left out.
fn toml_of(value: &serde_json::Value) -> Option<Toml> {
    use serde_json::Value as Json;
    Some(match value {
        Json::Null => return None,
        Json::Bool(b) => Toml::from(*b),
        Json::Number(n) => match n.as_i64() {
            Some(n) => Toml::from(n),
            None => Toml::from(n.as_f64()?),
        },
        Json::String(s) => Toml::from(s.as_str()),
        Json::Array(list) => Toml::Array(list.iter().filter_map(toml_of).collect::<Array>()),
        Json::Object(map) => {
            let mut table = InlineTable::new();
            for (key, value) in map {
                if let Some(value) = toml_of(value) {
                    table.insert(key, value);
                }
            }
            Toml::InlineTable(table)
        }
    })
}

/// A list of objects is written as `[[key]]`, which is how a person writes the permissions.
fn item_of(value: &serde_json::Value) -> Option<Item> {
    let rows = value
        .as_array()
        .filter(|l| !l.is_empty() && l.iter().all(|v| v.is_object()));
    let Some(rows) = rows else {
        return toml_of(value).map(Item::Value);
    };
    let mut out = ArrayOfTables::new();
    for row in rows {
        let mut table = Table::new();
        for (key, value) in row.as_object().into_iter().flatten() {
            if let Some(value) = toml_of(value) {
                table.insert(key, Item::Value(value));
            }
        }
        out.push(table);
    }
    Some(Item::ArrayOfTables(out))
}

/// The part of a path that names an entry of a list, from 0. The index after the last one adds an
/// entry.
pub fn entry(index: usize) -> String {
    format!("[{index}]")
}

fn index_of(part: &str) -> Option<usize> {
    part.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

/// Something that a path goes through.
enum Place<'a> {
    Table(&'a mut dyn TableLike),
    /// `[[permissions.fs]]`
    Tables(&'a mut ArrayOfTables),
    /// `[ .. ]`
    List(&'a mut Array),
}

impl<'a> Place<'a> {
    fn of(item: &'a mut Item) -> Option<Self> {
        match item {
            Item::ArrayOfTables(rows) => Some(Place::Tables(rows)),
            Item::Value(value) => Place::of_value(value),
            Item::Table(table) => Some(Place::Table(table)),
            Item::None => None,
        }
    }

    fn of_value(value: &'a mut Toml) -> Option<Self> {
        match value {
            Toml::Array(list) => Some(Place::List(list)),
            Toml::InlineTable(table) => Some(Place::Table(table)),
            _ => None,
        }
    }
}

/// Write one value of a manifest and leave the rest of the text as it is. `null` removes the key.
///
/// `path` has the names of the tables and of the key: `["space", "name"]`,
/// `["permissions", "http", "hosts"]`. [`entry`] names one entry of a list:
/// `["permissions", "fs", "[0]", "root"]`. A table or a list that is not there is made. The answer can
/// hold a value that the manifest refuses, because a form is wrong while a person fills it.
/// [`diagnose`] says so.
pub fn set(text: &str, path: &[&str], value: &serde_json::Value) -> Result<String, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| format!("{}: {}", manifest::FILE, e.message()))?;
    write(Place::Table(doc.as_table_mut()), path, value)?;
    Ok(doc.to_string())
}

/// Does the text itself have this key? The manifest alone does not tell a default from a value.
pub fn has(text: &str, path: &[&str]) -> bool {
    let Ok(doc) = text.parse::<DocumentMut>() else {
        return false;
    };
    let mut item = doc.as_item();
    path.iter().all(|part| match item.get(*part) {
        Some(inner) => {
            item = inner;
            true
        }
        None => false,
    })
}

fn write(place: Place, path: &[&str], value: &serde_json::Value) -> Result<(), String> {
    let Some((part, rest)) = path.split_first() else {
        return Err("Name the key to write.".into());
    };
    let nothing = || format!("There is no `{part}` in {} to change.", manifest::FILE);
    match place {
        Place::Table(table) => {
            if rest.is_empty() {
                write_key(table, part, value);
                return Ok(());
            }
            if table.get(part).is_none() {
                if value.is_null() {
                    return Ok(());
                }
                if rest.len() == 1 && index_of(rest[0]).is_some() {
                    write_key(table, part, &serde_json::json!([value]));
                    return Ok(());
                }
                // A key of an entry that is not there.
                if index_of(rest[0]).is_some() {
                    return Err(nothing());
                }
                let mut made = Table::new();
                // `[permissions]` alone says nothing. It is written when it gets a key of its own.
                made.set_implicit(true);
                table.insert(part, Item::Table(made));
            }
            let next = table.get_mut(part).and_then(Place::of);
            let next =
                next.ok_or_else(|| format!("`{part}` is not a table in {}.", manifest::FILE))?;
            write(next, rest, value)
        }
        Place::Tables(rows) => {
            let at = index_of(part).ok_or_else(nothing)?;
            if !rest.is_empty() {
                let row = rows.get_mut(at).ok_or_else(nothing)?;
                return write(Place::Table(row), rest, value);
            }
            match item_of(&serde_json::json!([value])) {
                _ if value.is_null() => {
                    if at < rows.len() {
                        rows.remove(at);
                    }
                }
                Some(Item::ArrayOfTables(new)) => {
                    for row in new {
                        match at < rows.len() {
                            true => drop(rows.replace(at, row)),
                            false => rows.push(row),
                        }
                    }
                }
                _ => return Err(format!("An entry of `{part}` must be a table.")),
            }
            Ok(())
        }
        Place::List(list) => {
            let at = index_of(part).ok_or_else(nothing)?;
            if !rest.is_empty() {
                let next = list.get_mut(at).and_then(Place::of_value);
                return write(next.ok_or_else(nothing)?, rest, value);
            }
            match toml_of(value) {
                None => remove_entry(list, at),
                Some(new) if at < list.len() => drop(list.replace(at, new)),
                Some(new) => push_entry(list, new),
            }
            Ok(())
        }
    }
}

fn write_key(table: &mut dyn TableLike, key: &str, value: &serde_json::Value) {
    match item_of(value) {
        None => {
            table.remove(key);
        }
        Some(mut new) => {
            // The comment at the end of the line belongs to the key, and not to its old value.
            if let (Some(Item::Value(old)), Item::Value(new)) = (table.get(key), &mut new) {
                *new.decor_mut() = old.decor().clone();
            }
            table.insert(key, new);
        }
    }
}

/// The text before an entry of a list.
fn before(value: &Toml) -> String {
    let prefix = value.decor().prefix().and_then(|p| p.as_str());
    prefix.unwrap_or_default().to_string()
}

/// The entry that becomes the first one takes the place of the old first one.
fn remove_entry(list: &mut Array, at: usize) {
    if at >= list.len() {
        return;
    }
    let gone = before(&list.remove(at));
    if let Some(first) = list.get_mut(0).filter(|_| at == 0)
        && before(first).trim().is_empty()
        && gone.trim().is_empty()
    {
        first.decor_mut().set_prefix(gone);
    }
}

/// A list with one entry on each line stays such a list.
fn push_entry(list: &mut Array, mut new: Toml) {
    let last = list.len().checked_sub(1).and_then(|at| list.get_mut(at));
    let Some(last) = last else {
        return list.push(new);
    };
    let prefix = before(last);
    let Some(line) = prefix.rfind('\n') else {
        return list.push(new);
    };
    let decor = last.decor_mut();
    let suffix = decor.suffix().and_then(|s| s.as_str()).unwrap_or_default();
    // The line before the bracket is behind the last entry when no comma ends it.
    if suffix.trim().is_empty() {
        let suffix = suffix.to_string();
        decor.set_suffix("");
        new.decor_mut().set_suffix(suffix);
    }
    new.decor_mut().set_prefix(&prefix[line..]);
    list.push_formatted(new);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TEXT: &str = "# mine\nmanifest = 1\n\n[space]\nid = \"a.b\" # the id\nname = \"B\"\nversion = \"0.1.0\"\napi = \"0.1\"\n\n[limits]\nmemory_mb = 64\n";

    #[test]
    fn a_change_keeps_the_comments_and_the_order() {
        let out = set(TEXT, &["space", "id"], &json!("a.c")).unwrap();
        assert_eq!(out, TEXT.replace("a.b", "a.c"));
        let same = set(TEXT, &["permissions", "http", "hosts"], &json!(null)).unwrap();
        assert_eq!(same, TEXT);
    }

    #[test]
    fn a_permission_is_written_as_a_person_writes_it() {
        let hosts = json!(["api.example.com"]);
        let out = set(TEXT, &["permissions", "http", "hosts"], &hosts).unwrap();
        assert!(
            out.contains("[permissions.http]\nhosts = [\"api.example.com\"]"),
            "{out}"
        );
        assert!(!out.contains("[permissions]\n"), "{out}");
        let rows = json!([{"root": "$project", "write": true}]);
        let out = set(&out, &["permissions", "fs"], &rows).unwrap();
        assert!(
            out.contains("[[permissions.fs]]\nroot = \"$project\"\nwrite = true"),
            "{out}"
        );
        let seen = diagnose(&out);
        assert_eq!(seen.errors(), 0, "{:?}", seen.problems);
        assert_eq!(seen.asks.len(), 2);
        let out = set(&out, &["permissions", "fs"], &json!([])).unwrap();
        assert_eq!(diagnose(&out).asks.len(), 1);
    }

    /// A form changes one entry, and what a person wrote beside the others stays.
    #[test]
    fn an_entry_of_a_list_is_added_changed_and_removed() {
        let hosts = |n: usize| {
            ["permissions", "http", "hosts"]
                .map(str::to_string)
                .into_iter()
                .chain([entry(n)])
                .collect::<Vec<_>>()
        };
        let put = |text: &str, path: &[String], value: serde_json::Value| {
            let path: Vec<&str> = path.iter().map(String::as_str).collect();
            set(text, &path, &value).unwrap()
        };
        let one = put(TEXT, &hosts(0), json!("a.com"));
        assert!(
            one.contains("[permissions.http]\nhosts = [\"a.com\"]"),
            "{one}"
        );
        let two = put(&one, &hosts(1), json!("b.com"));
        assert!(two.contains("hosts = [\"a.com\", \"b.com\"]"), "{two}");
        let left = put(&two, &hosts(0), json!(null));
        assert!(left.contains("hosts = [\"b.com\"]"), "{left}");

        let lines = "hosts = [\n  \"a.com\", # the first\n  \"b.com\"\n]\n";
        let text = format!("{TEXT}\n[permissions.http]\n{lines}");
        let out = put(&text, &hosts(1), json!("c.com"));
        assert_eq!(out, text.replace("b.com", "c.com"));
        let out = put(&text, &hosts(2), json!("c.com"));
        assert_eq!(out, text.replace("\"b.com\"", "\"b.com\",\n  \"c.com\""));

        let fs = "\n# the source\n[[permissions.fs]]\nroot = \"$project\" # all\n\n# notes\n[[permissions.fs]]\nroot = \"$home/notes\"\n";
        let text = format!("{TEXT}{fs}");
        let out = set(&text, &["permissions", "fs", "[0]", "write"], &json!(true)).unwrap();
        assert_eq!(out, text.replace("# all\n", "# all\nwrite = true\n"));
        let out = set(&text, &["permissions", "fs", "[0]"], &json!(null)).unwrap();
        assert!(
            !out.contains("the source") && out.contains("# notes\n[[permissions.fs]]"),
            "{out}"
        );
        let out = set(&text, &["permissions", "fs", "[2]"], &json!({"root": "/x"})).unwrap();
        assert_eq!(diagnose(&out).asks.len(), 3, "{out}");
        let first = set(TEXT, &["permissions", "fs", "[0]"], &json!({"root": "/x"})).unwrap();
        assert!(
            first.contains("[[permissions.fs]]\nroot = \"/x\""),
            "{first}"
        );
        let none = set(&first, &["permissions", "fs", "[0]"], &json!(null)).unwrap();
        assert_eq!(diagnose(&none).asks.len(), 0, "{none}");
        assert!(set(TEXT, &["permissions", "fs", "[3]", "root"], &json!("/x")).is_err());
        // The same list as a value on one line.
        let inline = TEXT.replace(
            "[limits]",
            "[permissions]\nfs = [{ root = \"/x\" }]\n\n[limits]",
        );
        let out = set(&inline, &["permissions", "fs", "[0]", "root"], &json!("/y")).unwrap();
        assert_eq!(out, inline.replace("/x", "/y"));
    }

    #[test]
    fn a_default_is_not_in_the_text() {
        assert!(has(TEXT, &["limits", "memory_mb"]));
        assert!(!has(TEXT, &["limits", "step_ms"]));
        assert!(!has(TEXT, &["web", "live"]));
    }

    #[test]
    fn a_problem_has_the_line_of_its_key() {
        let bad = TEXT.replace("a.b", "Not An Id");
        let seen = diagnose(&bad);
        assert_eq!((seen.errors(), seen.problems[0].line), (1, 5));
        // The form still has what to show.
        assert_eq!(seen.manifest.unwrap().space.name, "B");
        let typo = TEXT.replace("memory_mb", "memory");
        assert_eq!(diagnose(&typo).problems[0].line, 11);
    }

    /// Every key that the reader knows is in the schema, and no other.
    #[test]
    fn the_schema_has_the_keys_of_the_manifest() {
        let full = r#"
manifest = 1
[space]
tags = ["a"]
pane = "left"
scope = "app"
requires = ["gpui-fast"]
id = "a.b"
name = "B"
version = "1.0.0"
icon = "x"
license = "MIT"
api = "0.3"
[libs]
x = { path = "vendor/x.mjs", version = "1", license = "MIT", sha256 = "" }
[ui]
nsh = true
[permissions.http]
hosts = ["a.com"]
[permissions.kubiq]
projects = "current"
tasks = "read"
agents = "read"
[[permissions.fs]]
root = "$project"
[[permissions.proc]]
name = "a"
program = "a"
extra_args = "x"
max_args = 1
timeout_ms = 1
[[permissions.connections]]
provider = "github"
[[permissions.secrets]]
name = "a"
hosts = ["a.com"]
[[permissions.oidc]]
name = "a"
hosts = ["a.com"]
redirect = "http://127.0.0.1/a"
[permissions.channel]
functions = true
[permissions.agents]
[permissions.pick]
[[permissions.shell]]
name = "a"
command = "a"
[[permissions.tools]]
server = "a"
tools = ["a"]
"#;
        let manifest: Manifest = toml::from_str(full).unwrap();
        let value = serde_json::to_value(&manifest).unwrap();
        let schema: serde_json::Value = serde_json::from_str(SCHEMA).unwrap();
        fn same(schema: &serde_json::Value, value: &serde_json::Value, at: &str) {
            if let Some(items) = schema.get("items") {
                if let Some(first) = value.as_array().and_then(|l| l.first()) {
                    same(items, first, at);
                }
                return;
            }
            if let Some(each) = schema.get("additionalProperties").filter(|a| a.is_object()) {
                for (_, value) in value.as_object().unwrap() {
                    same(each, value, at);
                }
                return;
            }
            let (Some(known), Some(has)) = (
                schema.get("properties").and_then(|p| p.as_object()),
                value.as_object(),
            ) else {
                return;
            };
            let mut known_keys: Vec<_> = known.keys().collect();
            let mut keys: Vec<_> = has.keys().collect();
            known_keys.sort();
            keys.sort();
            assert_eq!(known_keys, keys, "{at}");
            for (key, value) in has {
                same(&known[key], value, &format!("{at}.{key}"));
            }
        }
        same(&schema, &value, "manifest");
    }
}
