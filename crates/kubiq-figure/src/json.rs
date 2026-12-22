//! Reading a source: JSON that refuses a repeated key, and field access with errors that name the
//! field.

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::words::short;

/// A JSON value in which no object has one key twice. `serde_json` keeps the last one and says
/// nothing.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict(
                    Number::from_f64(v).map_or(Value::Null, Value::Number),
                ))
            }
            fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut items = Vec::new();
                while let Some(Strict(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Strict(items.into()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut fields = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let Strict(value) = map.next_value()?;
                    if fields.contains_key(&key) {
                        return Err(de::Error::custom(format!(
                            "\"{}\" is there twice",
                            short(&key)
                        )));
                    }
                    fields.insert(key, value);
                }
                Ok(Strict(fields.into()))
            }
        }
        from.deserialize_any(Read)
    }
}

/// Read a JSON object from a string.
pub fn object(text: &str) -> Result<Value, String> {
    match serde_json::from_str::<Strict>(text) {
        Ok(Strict(value @ Value::Object(_))) => Ok(value),
        Ok(_) => Err("source: write a JSON object".into()),
        Err(error) => Err(format!("source: the JSON is not valid: {error}")),
    }
}

/// `at.key`, or `key` at the top.
pub fn path(at: &str, key: &str) -> String {
    if at.is_empty() {
        key.to_string()
    } else {
        format!("{at}.{key}")
    }
}

/// Refuse a field that is not in `valid`.
pub fn only(map: &Map<String, Value>, at: &str, valid: &[&str]) -> Result<(), String> {
    match map.keys().find(|key| !valid.contains(&key.as_str())) {
        Some(key) => Err(format!(
            "{}: no such field. Use {}",
            path(at, &short(key)),
            valid.join(", ")
        )),
        None => Ok(()),
    }
}

/// A text field, trimmed. Absent, null and empty are all `None`.
pub fn text(
    map: &Map<String, Value>,
    at: &str,
    key: &str,
    most: usize,
) -> Result<Option<String>, String> {
    let value = match map.get(key) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    let Some(text) = value.as_str() else {
        return Err(format!("{}: write a text", path(at, key)));
    };
    let text = clean(text);
    let count = text.chars().count();
    if count > most {
        return Err(format!(
            "{}: the text has {count} characters, and the limit is {most}",
            path(at, key)
        ));
    }
    Ok(Some(text).filter(|text| !text.is_empty()))
}

/// The text without the characters that a picture cannot show. Line ends stay.
pub fn clean(text: &str) -> String {
    text.trim()
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

/// A field with a closed list of words.
pub fn word<T>(
    map: &Map<String, Value>,
    at: &str,
    key: &str,
    valid: &[&str],
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Option<T>, String> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => match value.as_str().and_then(parse) {
            Some(found) => Ok(Some(found)),
            None => Err(format!(
                "{}: {} is not valid. Use {}",
                path(at, key),
                short(&value.to_string()),
                valid.join(", ")
            )),
        },
    }
}
