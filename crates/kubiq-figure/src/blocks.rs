//! What a `blocks` figure may contain: an A2UI surface with display components only.
//!
//! **A figure is a still picture.** Nothing in it acts, so a button, a field and a tab give an
//! error, and so does a function call. Nothing in it is loaded, so a picture gives an error too.
//! The host makes this check when the agent draws, and the interface makes it again before it
//! draws, because a figure can come from another host.
//!
//! **The check walks the surface as the renderer does**, over the data model. A component can be
//! drawn many times, by a template or by two parents, so the limits count what is drawn and not
//! what is written.

use std::collections::{BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use crate::json::{only, path as at_key};
use crate::words::short;

/// The most components that a figure draws, with each repeat of a template.
pub const DRAWN_MAX: usize = 500;
/// The deepest nesting of components.
pub const DEPTH_MAX: usize = 32;
/// The most characters of all the text on screen.
pub const TEXT_MAX: usize = 20_000;
/// The largest share of a row that one component can ask for.
const WEIGHT_MAX: f64 = 100.0;

/// The components that a figure takes.
pub const COMPONENTS: &[&str] = &["Text", "Icon", "Row", "Column", "List", "Card", "Divider"];

/// The icon names that the renderer has a picture for. A test in `crates/kubiq` keeps the two in
/// step.
pub const ICONS: &[&str] = &[
    "accountCircle",
    "add",
    "arrowBack",
    "arrowForward",
    "calendarToday",
    "check",
    "close",
    "delete",
    "download",
    "error",
    "event",
    "favorite",
    "favoriteOff",
    "folder",
    "info",
    "locationOn",
    "mail",
    "menu",
    "moreHoriz",
    "moreVert",
    "notifications",
    "pause",
    "person",
    "play",
    "refresh",
    "search",
    "settings",
    "share",
    "star",
    "starOff",
    "upload",
    "visibility",
    "visibilityOff",
    "warning",
];

const ALIGN: &[&str] = &["start", "center", "end", "stretch"];
const JUSTIFY: &[&str] = &[
    "start",
    "center",
    "end",
    "spaceBetween",
    "spaceAround",
    "spaceEvenly",
    "stretch",
];

/// A surface that passed.
#[derive(Clone, Debug, PartialEq)]
pub struct Blocks {
    /// The `createSurface` envelope that the renderer reads, also where the source is the short
    /// form.
    pub envelope: Value,
    /// How many components it draws.
    pub drawn: usize,
    /// What the source holds and the figure does not show.
    pub notes: Vec<String>,
}

/// Check a source. It is the `createSurface` envelope of A2UI, or the short form: its `components`
/// and its `dataModel` alone.
pub fn check(source: &Map<String, Value>) -> Result<Blocks, String> {
    let body = match source.get("createSurface") {
        Some(body) => {
            only(source, "", &["version", "createSurface"])?;
            body.as_object()
                .ok_or("createSurface: write a JSON object")?
        }
        None => source,
    };
    // The names that only the protocol reads change nothing in a picture.
    let fields = [
        "components",
        "dataModel",
        "surfaceId",
        "catalogId",
        "sendDataModel",
        "theme",
    ];
    only(body, "", &fields)?;
    let components = body
        .get("components")
        .and_then(Value::as_array)
        .ok_or("components: write a list of components")?;
    let empty = json!({});
    let model = body.get("dataModel").filter(|it| !it.is_null());

    let mut parts = HashMap::new();
    for (index, raw) in components.iter().enumerate() {
        let part = Part::read(raw, index)?;
        if let Some(first) = parts.insert(part.id, part) {
            return Err(format!(
                "components[{index}].id: \"{}\" is also the id of components[{}]",
                short(first.id),
                first.index
            ));
        }
    }
    if !parts.contains_key("root") {
        return Err(
            "components: give one component the id \"root\". The figure starts there".into(),
        );
    }
    let mut walk = Walk {
        parts: &parts,
        model: model.unwrap_or(&empty),
        above: Vec::new(),
        seen: BTreeSet::new(),
        drawn: 0,
        text: 0,
    };
    walk.visit("root", None, "components")?;

    let mut unused: Vec<&Part> = parts
        .values()
        .filter(|part| !walk.seen.contains(&part.index))
        .collect();
    unused.sort_by_key(|part| part.index);
    let notes = unused
        .iter()
        .take(4)
        .map(|part| {
            format!(
                "{} is in no other component, so it does not show",
                part.at()
            )
        })
        .collect();
    Ok(Blocks {
        envelope: json!({"version": "v0.9", "createSurface": {
            "surfaceId": "figure",
            "components": components,
            "dataModel": model.unwrap_or(&empty),
        }}),
        drawn: walk.drawn,
        notes,
    })
}

/// [`check`] for the text of a source.
pub fn check_text(source: &str) -> Result<Blocks, String> {
    match crate::json::object(source)? {
        Value::Object(map) => check(&map),
        _ => Err("source: write a JSON object".into()),
    }
}

/// One component, with its fields checked.
struct Part<'a> {
    index: usize,
    id: &'a str,
    kind: &'a str,
    fields: &'a Map<String, Value>,
}

impl<'a> Part<'a> {
    /// The place of the component in the source.
    fn at(&self) -> String {
        format!("components[{}] \"{}\"", self.index, short(self.id))
    }

    fn read(raw: &'a Value, index: usize) -> Result<Self, String> {
        let at = format!("components[{index}]");
        let fields = raw
            .as_object()
            .ok_or_else(|| format!("{at}: write a JSON object"))?;
        let word = |key: &str| {
            let word = fields.get(key).and_then(Value::as_str);
            word.filter(|word| !word.is_empty())
                .ok_or_else(|| format!("{at}.{key}: write a text"))
        };
        let part = Part {
            index,
            id: word("id")?,
            kind: word("component")?,
            fields,
        };
        part.check()?;
        Ok(part)
    }

    fn check(&self) -> Result<(), String> {
        let at = self.at();
        let own: &[&str] = match self.kind {
            "Text" => &["text", "variant"],
            "Icon" => &["name"],
            "Row" | "Column" => &["children", "justify", "align"],
            "List" => &["children", "direction", "align"],
            "Card" => &["child"],
            "Divider" => &["axis"],
            other => {
                let why = match other {
                    "Button" | "TextField" | "CheckBox" | "ChoicePicker" | "Slider"
                    | "DateTimeInput" | "Tabs" | "Modal" => {
                        "A figure is still, and nothing in it acts"
                    }
                    "Image" | "Video" | "AudioPlayer" => "A figure loads nothing",
                    "Svg" => "Use the format svg for a drawing",
                    _ => "There is no such component",
                };
                return Err(format!(
                    "{at}: {} is not for a figure. {why}. Use {}",
                    short(other),
                    COMPONENTS.join(", ")
                ));
            }
        };
        let mut valid = own.to_vec();
        valid.extend(["id", "component", "weight", "accessibility"]);
        only(self.fields, &at, &valid)?;
        for (key, words) in [
            ("variant", ["body", "caption"].as_slice()),
            ("justify", JUSTIFY),
            ("align", ALIGN),
            ("direction", &["vertical", "horizontal"]),
            ("axis", &["horizontal", "vertical"]),
        ] {
            if let Some(value) = self.field(key)
                && !value.as_str().is_some_and(|word| words.contains(&word))
            {
                return Err(format!(
                    "{}: {} is not valid. Use {}",
                    at_key(&at, key),
                    short(&value.to_string()),
                    words.join(", ")
                ));
            }
        }
        if let Some(weight) = self.field("weight")
            && !weight
                .as_f64()
                .is_some_and(|weight| weight > 0.0 && weight <= WEIGHT_MAX)
        {
            return Err(format!(
                "{at}.weight: write a number from 0 to {WEIGHT_MAX}, and not 0"
            ));
        }
        if let Some(access) = self.field("accessibility") {
            let access = access
                .as_object()
                .ok_or_else(|| format!("{at}.accessibility: write a JSON object"))?;
            only(
                access,
                &at_key(&at, "accessibility"),
                &["label", "description"],
            )?;
            if let Some((key, _)) = access.iter().find(|(_, value)| !value.is_string()) {
                return Err(format!("{at}.accessibility.{key}: write a text"));
            }
        }
        Ok(())
    }

    /// A field that is there and is not null.
    fn field(&self, key: &str) -> Option<&'a Value> {
        self.fields.get(key).filter(|value| !value.is_null())
    }
}

struct Walk<'a> {
    parts: &'a HashMap<&'a str, Part<'a>>,
    model: &'a Value,
    /// The components that hold the one in hand.
    above: Vec<usize>,
    seen: BTreeSet<usize>,
    drawn: usize,
    text: usize,
}

impl<'a> Walk<'a> {
    /// `item` is the place in the data model that a template repeats, and `from` is the field that
    /// names the component.
    fn visit(&mut self, id: &str, item: Option<&str>, from: &str) -> Result<(), String> {
        let part = self
            .parts
            .get(id)
            .ok_or_else(|| format!("{from}: no component has the id \"{}\"", short(id)))?;
        let at = part.at();
        if self.above.contains(&part.index) {
            return Err(format!("{at}: it contains itself"));
        }
        if self.above.len() >= DEPTH_MAX {
            return Err(format!(
                "{at}: it is too deep. The limit is {DEPTH_MAX} components in each other"
            ));
        }
        self.drawn += 1;
        if self.drawn > DRAWN_MAX {
            return Err(format!(
                "{at}: the figure draws more than {DRAWN_MAX} components. Draw a smaller part"
            ));
        }
        self.seen.insert(part.index);
        self.above.push(part.index);
        match part.kind {
            "Text" => {
                let text = self.word(part, "text", item)?;
                self.text += text.chars().count();
                if self.text > TEXT_MAX {
                    return Err(format!(
                        "{at}.text: the figure has more than {TEXT_MAX} characters of text"
                    ));
                }
                if pictured(&text) {
                    return Err(format!(
                        "{at}.text: a figure loads no picture. Write the text alone"
                    ));
                }
            }
            "Icon" => {
                let name = self.word(part, "name", item)?;
                if !ICONS.contains(&name.as_str()) {
                    return Err(format!(
                        "{at}.name: there is no icon \"{}\". Use {}",
                        short(&name),
                        ICONS.join(", ")
                    ));
                }
            }
            "Card" => {
                let child = part.field("child").and_then(Value::as_str);
                let child =
                    child.ok_or_else(|| format!("{at}.child: write the id of a component"))?;
                self.visit(child, item, &at_key(&at, "child"))?;
            }
            "Divider" => {}
            _ => self.children(part, item)?,
        }
        self.above.pop();
        Ok(())
    }

    fn children(&mut self, part: &Part, item: Option<&str>) -> Result<(), String> {
        let at = at_key(&part.at(), "children");
        match part.field("children") {
            Some(Value::Array(ids)) if !ids.is_empty() => {
                for (index, id) in ids.iter().enumerate() {
                    let at = format!("{at}[{index}]");
                    let id = id
                        .as_str()
                        .ok_or_else(|| format!("{at}: write the id of a component"))?;
                    self.visit(id, item, &at)?;
                }
                Ok(())
            }
            Some(Value::Object(repeat)) => {
                only(repeat, &at, &["path", "componentId"])?;
                let word = |key: &str| {
                    let word = repeat.get(key).and_then(Value::as_str);
                    word.ok_or_else(|| format!("{}: write a text", at_key(&at, key)))
                };
                let (path, id) = (word("path")?, word("componentId")?);
                let base = resolve(path, item);
                let rows = self.find(&base).and_then(Value::as_array).ok_or_else(|| {
                    format!("{at}.path: dataModel has no list at {}", short(&base))
                })?;
                for row in 0..rows.len() {
                    let item = format!("{base}/{row}");
                    self.visit(id, Some(&item), &at_key(&at, "componentId"))?;
                }
                Ok(())
            }
            _ => Err(format!(
                "{at}: write a list of ids, or {{\"path\", \"componentId\"}} to repeat one component"
            )),
        }
    }

    /// The text of a field: written there, or bound to the data model.
    fn word(&self, part: &Part, key: &str, item: Option<&str>) -> Result<String, String> {
        let at = at_key(&part.at(), key);
        let value = part
            .field(key)
            .ok_or_else(|| format!("{at}: write a text, or {{\"path\": \"/a/place\"}}"))?;
        let found = match value {
            Value::Object(map) => {
                if map.contains_key("call") {
                    return Err(format!("{at}: a figure calls no function. Write the text"));
                }
                let path = map.get("path").and_then(Value::as_str);
                let (Some(path), 1) = (path, map.len()) else {
                    return Err(format!("{at}: write a text, or {{\"path\": \"/a/place\"}}"));
                };
                let place = resolve(path, item);
                self.find(&place)
                    .ok_or_else(|| format!("{at}: dataModel has nothing at {}", short(&place)))?
            }
            written => written,
        };
        match found {
            Value::String(text) => Ok(text.clone()),
            Value::Number(number) => Ok(number.to_string()),
            Value::Bool(flag) => Ok(flag.to_string()),
            _ => Err(format!("{at}: write a text, a number, true or false")),
        }
    }

    fn find(&self, place: &str) -> Option<&'a Value> {
        match place {
            "/" => Some(self.model),
            place => self.model.pointer(place),
        }
    }
}

/// A path from the row of a template, or from the top of the data model.
fn resolve(path: &str, item: Option<&str>) -> String {
    match item {
        _ if path.starts_with('/') => path.to_string(),
        Some(item) => format!("{item}/{path}"),
        None => format!("/{path}"),
    }
}

/// Whether Markdown reads a picture in the text. The interface looks at the parsed text, and draws
/// what this does not see as plain text.
fn pictured(text: &str) -> bool {
    text.contains("![") && text.contains(']') || text.to_ascii_lowercase().contains("<img")
}
