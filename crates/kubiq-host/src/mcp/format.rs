//! The text formats between an agent and a running space (`super::spaces`, `D339`).
//!
//! An agent pays for each token that it reads and writes, and JSON is not short. So the arguments,
//! the answers and the events of a space are a [`serde_json::Value`] inside Kubiq, and the agent
//! selects the text for it.
//!
//! **TOML** has no null and no value at the top that is not a table. [`Format::write`] leaves nulls
//! out, and puts another value under the key `value`.

use serde_json::{Map, Number, Value, json};

/// The key of a value that TOML cannot have at the top.
const VALUE: &str = "value";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Toon,
    Yaml,
    Json,
    Toml,
    /// The text itself is the value.
    Text,
}

impl Format {
    /// The format with this name. `text` is only for what an agent sends.
    pub fn named(name: &str) -> Option<Format> {
        Some(match name {
            "toon" => Format::Toon,
            "yaml" => Format::Yaml,
            "json" => Format::Json,
            "toml" => Format::Toml,
            "text" => Format::Text,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Toon => "toon",
            Format::Yaml => "yaml",
            Format::Json => "json",
            Format::Toml => "toml",
            Format::Text => "text",
        }
    }

    /// Read a text. The error is a sentence that names the format and the cause.
    pub fn parse(self, text: &str) -> Result<Value, String> {
        let bad = |e: String| format!("The text is not valid {}: {e}", self.name());
        match self {
            Format::Text => Ok(text.into()),
            Format::Json => serde_json::from_str(text).map_err(|e| bad(e.to_string())),
            Format::Yaml => {
                let value = serde_yaml::from_str(text).map_err(|e| bad(e.to_string()))?;
                from_yaml(value).map_err(bad)
            }
            Format::Toml => {
                let table: toml::Table = toml::from_str(text).map_err(|e| bad(e.to_string()))?;
                Ok(from_toml(toml::Value::Table(table)))
            }
            Format::Toon => toon_format::decode(text, &toon_format::DecodeOptions::default())
                .map_err(|e| bad(e.to_string())),
        }
    }

    /// Write a value. JSON is the fallback when an encoder refuses it.
    pub fn write(self, value: &Value) -> String {
        let text = match self {
            Format::Text => value.as_str().map(str::to_string),
            Format::Json => None,
            Format::Yaml => serde_yaml::to_string(value).ok(),
            Format::Toml => {
                let table = match to_toml(value) {
                    Some(toml::Value::Table(table)) => table,
                    Some(other) => toml::Table::from_iter([(VALUE.to_string(), other)]),
                    None => toml::Table::new(),
                };
                toml::to_string(&table).ok()
            }
            Format::Toon => toon_format::encode(value, &toon_format::EncodeOptions::default()).ok(),
        };
        let text = text.unwrap_or_else(|| value.to_string());
        match value {
            // A string of its own keeps each character.
            Value::String(_) if self == Format::Text => text,
            // The last line break can be a part of the last text.
            _ if self == Format::Yaml && ends_with_lines(value) => text,
            _ => text.trim_end_matches('\n').to_string(),
        }
    }

    /// Write a value for a reader: a string goes as it is, because its author made it short. The
    /// first part is the name of what the text is.
    pub fn show(self, value: &Value) -> (&'static str, String) {
        match value {
            Value::String(text) => (Format::Text.name(), text.clone()),
            other => (self.name(), self.write(other)),
        }
    }
}

/// Is the last value a text with a line break? YAML writes it as a block.
fn ends_with_lines(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\n'),
        Value::Array(list) => list.last().is_some_and(ends_with_lines),
        Value::Object(map) => map.values().next_back().is_some_and(ends_with_lines),
        _ => false,
    }
}

/// YAML has keys that are no strings, and tags.
fn from_yaml(value: serde_yaml::Value) -> Result<Value, String> {
    use serde_yaml::Value as Yaml;
    Ok(match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(b) => b.into(),
        Yaml::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(n), _) => n.into(),
            (_, Some(n)) => n.into(),
            _ => float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Yaml::String(text) => text.into(),
        Yaml::Sequence(list) => {
            let list: Result<Vec<Value>, String> = list.into_iter().map(from_yaml).collect();
            list?.into()
        }
        Yaml::Mapping(map) => {
            let mut out = Map::new();
            for (key, value) in map {
                let key = match from_yaml(key)? {
                    Value::String(key) => key,
                    key @ (Value::Number(_) | Value::Bool(_) | Value::Null) => key.to_string(),
                    _ => return Err("a key is a list or a map".into()),
                };
                out.insert(key, from_yaml(value)?);
            }
            out.into()
        }
        Yaml::Tagged(tagged) => return Err(format!("the tag {} has no meaning here", tagged.tag)),
    })
}

fn from_toml(value: toml::Value) -> Value {
    use toml::Value as Toml;
    match value {
        Toml::String(text) => text.into(),
        Toml::Integer(n) => n.into(),
        Toml::Float(n) => float(n),
        Toml::Boolean(b) => b.into(),
        Toml::Datetime(at) => at.to_string().into(),
        Toml::Array(list) => list.into_iter().map(from_toml).collect(),
        Toml::Table(table) => {
            let entries = table.into_iter().map(|(k, v)| (k, from_toml(v)));
            entries.collect::<Map<_, _>>().into()
        }
    }
}

/// `None` for a null.
fn to_toml(value: &Value) -> Option<toml::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match (n.as_i64(), n.is_u64()) {
            (Some(n), _) => n.into(),
            // Too large for an integer of TOML, and a float would lose digits.
            (None, true) => n.to_string().into(),
            _ => n.as_f64().unwrap_or_default().into(),
        },
        Value::String(text) => text.as_str().into(),
        Value::Array(list) => toml::Value::Array(list.iter().filter_map(to_toml).collect()),
        Value::Object(map) => {
            let entries = map
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), to_toml(v)?)));
            toml::Value::Table(entries.collect())
        }
    })
}

/// JSON has no infinity and no NaN. Each one is null.
fn float(n: f64) -> Value {
    Number::from_f64(n).map_or(json!(null), Value::Number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Format; 4] = [Format::Toon, Format::Yaml, Format::Json, Format::Toml];

    #[test]
    fn a_value_comes_back_from_each_format() {
        let value = json!({
            "title": "Fix: the #1 \"bug\"",
            "done": false,
            "count": 3,
            "part": 0.5,
            "looks_like": ["42", "true", "null", "", "- a", "a, b"],
            "rows": [{ "id": 1, "name": "Ada" }, { "id": 2, "name": "Grace" }],
            "text": "one\ntwo\n",
            "deep": { "list": [[1, 2], [3]], "empty": {} },
        });
        for format in ALL {
            assert_eq!(Format::named(format.name()), Some(format));
            let text = format.write(&value);
            assert_eq!(format.parse(&text).unwrap(), value, "{text}");
        }
        assert_eq!(Format::named("xml"), None);
    }

    #[test]
    fn a_value_that_is_no_table_comes_back() {
        let lines = json!([{ "a": 1, "text": "one\ntwo\n\n" }]);
        for value in [json!([1, 2]), lines, json!("a: b"), json!(7), json!(true)] {
            for format in [Format::Toon, Format::Yaml, Format::Json] {
                let text = format.write(&value);
                assert_eq!(format.parse(&text).unwrap(), value, "{text}");
            }
            let toml = Format::Toml.write(&value);
            assert_eq!(
                Format::Toml.parse(&toml).unwrap(),
                json!({ "value": value })
            );
        }
        for format in [Format::Yaml, Format::Json, Format::Toon] {
            assert_eq!(
                format.parse(&format.write(&Value::Null)).unwrap(),
                Value::Null
            );
        }
    }

    #[test]
    fn toml_leaves_out_what_it_cannot_say() {
        let value = json!({ "a": null, "b": [1, null], "big": u64::MAX, "c": { "d": 1 }, "e": 2 });
        let back = Format::Toml.parse(&Format::Toml.write(&value)).unwrap();
        let want = json!({ "b": [1], "big": u64::MAX.to_string(), "c": { "d": 1 }, "e": 2 });
        assert_eq!(back, want);
        assert_eq!(Format::Toml.write(&Value::Null), "");
        let date = Format::Toml.parse("at = 2026-12-28").unwrap();
        assert_eq!(date, json!({ "at": "2026-12-28" }));
    }

    #[test]
    fn yaml_takes_json_and_keys_of_other_types() {
        let parse = |text| Format::Yaml.parse(text);
        assert_eq!(parse(r#"{"a": [1, "x"]}"#).unwrap(), json!({"a": [1, "x"]}));
        assert_eq!(
            parse("1: a\ntrue: b").unwrap(),
            json!({ "1": "a", "true": "b" })
        );
        assert_eq!(parse("a: .nan").unwrap(), json!({ "a": null }));
        assert_eq!(parse("").unwrap(), Value::Null);
        assert!(parse("a: !thing 1").unwrap_err().contains("tag"));
    }

    #[test]
    fn bad_text_names_the_format() {
        for (format, text) in [
            (Format::Yaml, "a: [1"),
            (Format::Json, "{a: 1}"),
            (Format::Toml, "just words"),
            (Format::Toon, "rows[2]{id}:\n  1"),
        ] {
            let error = format.parse(text).unwrap_err();
            let want = format!("not valid {}", format.name());
            assert!(error.contains(&want), "{error}");
        }
    }

    #[test]
    fn a_text_goes_as_it_is() {
        let markdown = json!("# Title\n\n- a\n");
        assert_eq!(
            Format::Text.parse("# Title\n\n- a\n").unwrap(),
            markdown.clone()
        );
        for format in ALL {
            let shown = format.show(&markdown);
            assert_eq!(shown, ("text", "# Title\n\n- a\n".to_string()));
        }
        assert_eq!(
            Format::Yaml.show(&json!({ "a": 1 })),
            ("yaml", "a: 1".into())
        );
    }
}
