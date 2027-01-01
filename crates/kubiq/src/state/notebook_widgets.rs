//! The live widget models of one notebook's kernel, as the host reports them, and what the window
//! needs to draw and move them. No GPUI here: the drawing is `ui/notebook/widgets.rs`.
//!
//! A control moves at once: [`Widgets::edit`] changes the model here and gives back what to send.
//! Two rules keep that smooth. A property that a person just moved is **held**: the kernel's answer
//! to an older position waits until the hand is still. A drag is **thinned**: the kernel gets a
//! position each [`GAP`] and always the last one. [`Widgets::tick`] ends both.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use kubiq_notebook::html;
use kubiq_proto::notebook::{Output, WidgetChange};
use serde_json::{Map, Value, json};
use web_time::Instant;

/// How long the kernel's own value of a property waits after a person moved it.
pub const HOLD: Duration = Duration::from_millis(900);
/// The shortest time between two updates of one model.
pub const GAP: Duration = Duration::from_millis(60);

/// One model: its properties, and what an `Output` widget holds.
#[derive(Debug, Default)]
pub struct Model {
    pub state: Map<String, Value>,
    pub outputs: Rc<Vec<Output>>,
    /// A new number each time the outputs changed: what is read from them is kept by it. No two
    /// models of a notebook have the same one.
    pub outputs_rev: u64,
    held: HashMap<String, Held>,
    unsent: Map<String, Value>,
    sent: Option<Instant>,
}

/// A property that a person moved a moment ago.
#[derive(Debug)]
struct Held {
    until: Instant,
    /// What the kernel said in the meantime.
    late: Option<Value>,
}

#[derive(Debug, Default)]
pub struct Widgets {
    pub models: HashMap<String, Model>,
    /// The models that the kernel closed. Their place stays empty, as in Jupyter.
    pub closed: HashSet<String>,
    /// Whether the loop that calls [`Widgets::tick`] runs.
    pub ticking: bool,
    /// The last [`Model::outputs_rev`]. [`Widgets::clear`] keeps it.
    serial: u64,
}

/// What [`Widgets::tick`] found.
#[derive(Debug, Default, PartialEq)]
pub struct Tick {
    /// The updates to send, one for each model.
    pub send: Vec<(String, Map<String, Value>)>,
    /// A value of the kernel took its place.
    pub changed: bool,
    /// Something still waits.
    pub more: bool,
}

impl Widgets {
    pub fn clear(&mut self) {
        self.models.clear();
        self.closed.clear();
    }

    pub fn apply(&mut self, widget: String, change: WidgetChange) {
        let object = |text: &str| match serde_json::from_str(text) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        match change {
            WidgetChange::Open { state } => {
                self.closed.remove(&widget);
                let model = Model {
                    state: object(&state),
                    ..Model::default()
                };
                self.models.insert(widget, model);
            }
            WidgetChange::Update { state } => {
                if let Some(model) = self.models.get_mut(&widget) {
                    for (name, value) in object(&state) {
                        match model.held.get_mut(&name) {
                            Some(held) => held.late = Some(value),
                            None => {
                                model.state.insert(name, value);
                            }
                        }
                    }
                }
            }
            WidgetChange::Close => {
                self.models.remove(&widget);
                self.closed.insert(widget);
            }
            WidgetChange::Outputs { outputs } => {
                if let Some(model) = self.models.get_mut(&widget) {
                    // Each window of the process applies the event.
                    if *model.outputs != outputs {
                        self.serial += 1;
                        model.outputs = Rc::new(outputs);
                        model.outputs_rev = self.serial;
                    }
                }
            }
        }
    }

    /// A person moved a control. Returns what to send now, or `None` when it waits for a tick.
    pub fn edit(
        &mut self,
        widget: &str,
        change: Map<String, Value>,
        now: Instant,
    ) -> Option<Map<String, Value>> {
        let model = self.models.get_mut(widget)?;
        for (name, value) in change {
            let held = Held {
                until: now + HOLD,
                late: None,
            };
            model.held.insert(name.clone(), held);
            model.state.insert(name.clone(), value.clone());
            model.unsent.insert(name, value);
        }
        model.due(now)
    }

    /// Take every update that waits, whatever the time since the last one: an event of a control
    /// reads the values of the others, so they go first.
    pub fn flush(&mut self, now: Instant) -> Vec<(String, Map<String, Value>)> {
        let mut out = Vec::new();
        for (widget, model) in &mut self.models {
            if !model.unsent.is_empty() {
                model.sent = Some(now);
                out.push((widget.clone(), std::mem::take(&mut model.unsent)));
            }
        }
        out
    }

    /// Send what waited, and let the kernel's late values in.
    pub fn tick(&mut self, now: Instant) -> Tick {
        let mut out = Tick::default();
        for (widget, model) in &mut self.models {
            if let Some(change) = model.due(now) {
                out.send.push((widget.clone(), change));
            }
            let over: Vec<String> = model
                .held
                .iter()
                .filter(|(_, held)| held.until <= now)
                .map(|(name, _)| name.clone())
                .collect();
            for name in over {
                let late = model.held.remove(&name).and_then(|held| held.late);
                if let Some(value) = late
                    && model.state.get(&name) != Some(&value)
                {
                    model.state.insert(name, value);
                    out.changed = true;
                }
            }
            out.more |= !model.held.is_empty() || !model.unsent.is_empty();
        }
        out
    }

    /// The layout model that a widget names.
    pub fn layout(&self, model: &Model) -> Layout {
        let named = model.text("layout").and_then(reference);
        let layout = named.and_then(|id| self.models.get(id));
        layout.map(Layout::of).unwrap_or_default()
    }
}

impl Model {
    fn due(&mut self, now: Instant) -> Option<Map<String, Value>> {
        let early = self.sent.is_some_and(|sent| now < sent + GAP);
        if self.unsent.is_empty() || early {
            return None;
        }
        self.sent = Some(now);
        Some(std::mem::take(&mut self.unsent))
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        self.state.get(name)?.as_str()
    }

    fn string(&self, name: &str) -> String {
        self.text(name).unwrap_or_default().to_string()
    }

    fn flag(&self, name: &str, default: bool) -> bool {
        let value = self.state.get(name).and_then(Value::as_bool);
        value.unwrap_or(default)
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.state.get(name)?.as_f64().filter(|n| n.is_finite())
    }

    fn index(&self, name: &str) -> Option<usize> {
        self.state.get(name)?.as_u64().map(|n| n as usize)
    }

    fn strings(&self, name: &str) -> Vec<String> {
        let list = self.state.get(name).and_then(Value::as_array);
        let list = list.map(Vec::as_slice).unwrap_or_default();
        list.iter()
            .map(|it| it.as_str().map_or_else(|| it.to_string(), str::to_string))
            .collect()
    }

    pub fn enabled(&self) -> bool {
        !self.flag("disabled", false)
    }

    /// The label beside the control, as text.
    pub fn description(&self) -> String {
        let text = self.string("description");
        match self.flag("description_allow_html", false) {
            true => html::text(&text),
            false => text,
        }
    }

    pub fn tooltip(&self) -> Option<String> {
        let text = self
            .text("tooltip")
            .or_else(|| self.text("description_tooltip"));
        text.filter(|text| !text.is_empty()).map(str::to_string)
    }

    /// The models that this one holds.
    pub fn children(&self) -> Vec<String> {
        let names = self.strings("children");
        let ids = names.iter().filter_map(|name| reference(name));
        ids.map(str::to_string).collect()
    }

    /// The titles of the pages of a tab or an accordion: a list, or a map in ipywidgets 7.
    fn titles(&self, pages: usize) -> Vec<String> {
        let list = self.strings("titles");
        let old = self.state.get("_titles").and_then(Value::as_object);
        let title = |at: usize| {
            let named = list.get(at).cloned();
            let named = named.or_else(|| Some(old?.get(&at.to_string())?.as_str()?.to_string()));
            let named = named.filter(|title| !title.trim().is_empty());
            named.unwrap_or_else(|| format!("{}", at + 1))
        };
        (0..pages).map(title).collect()
    }
}

/// The model that `IPY_MODEL_<id>` names.
pub fn reference(text: &str) -> Option<&str> {
    text.strip_prefix("IPY_MODEL_")
}

/// The parts of a widget's layout that change what a person reads.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Layout {
    pub hidden: bool,
    pub width: Option<Length>,
    /// The widget takes the room that is left in its row.
    pub grow: bool,
    /// The columns of a grid.
    pub columns: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Pixels(f32),
    /// A part of the row, from 0 to 1.
    Part(f32),
}

impl Layout {
    fn of(model: &Model) -> Self {
        let is = |name: &str, value: &str| model.text(name) == Some(value);
        let width = model.text("width").and_then(|text| {
            let text = text.trim();
            let number = |unit: &str| {
                let number = text.strip_suffix(unit)?.trim().parse::<f32>().ok();
                number.filter(|n| n.is_finite() && *n > 0.0)
            };
            let pixels = number("px").map(|n| Length::Pixels(n.min(4000.0)));
            pixels.or_else(|| number("%").map(|n| Length::Part((n / 100.0).min(1.0))))
        });
        let flex = model.text("flex").unwrap_or_default();
        let grow = flex
            .split_whitespace()
            .next()
            .and_then(|n| n.parse::<f32>().ok());
        Self {
            hidden: is("display", "none") || is("visibility", "hidden"),
            width,
            grow: grow.is_some_and(|n| n > 0.0),
            columns: model.text("grid_template_columns").map(columns),
        }
    }
}

/// How many columns a `grid-template-columns` names: `repeat(3, 1fr)`, or one word for each.
fn columns(text: &str) -> u16 {
    let text = text.trim();
    let repeat = text
        .strip_prefix("repeat(")
        .and_then(|rest| rest.split(',').next());
    let count = repeat.and_then(|n| n.trim().parse::<u16>().ok());
    let count = count.unwrap_or_else(|| text.split_whitespace().count() as u16);
    count.clamp(1, 24)
}

/// The colour that a button or a bar asks for, by its role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Primary,
    Success,
    Info,
    Warning,
    Danger,
}

impl Tone {
    fn of(name: Option<&str>) -> Self {
        match name {
            Some("primary") => Self::Primary,
            Some("success") => Self::Success,
            Some("info") => Self::Info,
            Some("warning") => Self::Warning,
            Some("danger") => Self::Danger,
            _ => Self::Plain,
        }
    }
}

/// What a text field accepts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entry {
    Line,
    Password,
    Area,
    Int { min: Option<f64>, max: Option<f64> },
    Float { min: Option<f64>, max: Option<f64> },
}

impl Entry {
    /// The value to send for what a person typed, or `None` when it is not one.
    pub fn read(&self, text: &str) -> Option<Value> {
        let (min, max) = match self {
            Self::Line | Self::Password | Self::Area => return Some(json!(text)),
            Self::Int { min, max } | Self::Float { min, max } => (*min, *max),
        };
        let number = text.trim().replace(',', "").parse::<f64>().ok()?;
        let number = Some(number).filter(|n| n.is_finite())?;
        let number = min.map_or(number, |min| number.max(min));
        let number = max.map_or(number, |max| number.min(max));
        Some(match self {
            Self::Int { .. } => json!(number.round() as i64),
            _ => json!(number),
        })
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Self::Int { .. } | Self::Float { .. })
    }
}

/// The positions of a slider. The track counts stops and not values, so a large or a fine scale
/// keeps its precision.
#[derive(Debug, Clone, PartialEq)]
pub enum Scale {
    Steps {
        min: f64,
        max: f64,
        step: f64,
        /// The value is this number raised to the position.
        base: Option<f64>,
        whole: bool,
    },
    Options(Vec<String>),
}

/// The most stops of a slider. The track counts them exactly.
const STOPS_MAX: f64 = 1_000_000.0;

impl Scale {
    /// The last stop. The first one is 0.
    pub fn last(&self) -> usize {
        match self {
            Self::Options(options) => options.len().saturating_sub(1),
            Self::Steps { min, max, step, .. } => {
                // The maximum is a stop, also when the step does not reach it.
                ((max - min) / step - 1e-9).ceil().clamp(1.0, STOPS_MAX) as usize
            }
        }
    }

    pub fn value(&self, stop: usize) -> Value {
        match self {
            Self::Options(_) => json!(stop),
            Self::Steps {
                min,
                max,
                step,
                base,
                whole,
            } => {
                let at = (min + stop as f64 * step).min(*max);
                let value = base.map_or(at, |base| base.powf(at));
                match whole {
                    true => json!(value.round() as i64),
                    false => json!(tidy(value)),
                }
            }
        }
    }

    pub fn stop(&self, value: &Value) -> usize {
        let Some(number) = value.as_f64() else {
            return 0;
        };
        let at = match self {
            Self::Options(_) => number,
            Self::Steps {
                min, step, base, ..
            } => {
                let at = base.map_or(number, |base| number.max(f64::MIN_POSITIVE).log(base));
                ((at - min) / step).round()
            }
        };
        // `as` turns a negative number into 0.
        (at as usize).min(self.last())
    }

    /// What the reader sees for a stop.
    pub fn label(&self, stop: usize, format: Option<&str>) -> String {
        match (self, self.value(stop)) {
            (Self::Options(options), _) => options.get(stop).cloned().unwrap_or_default(),
            (_, value) => shown(&value, format),
        }
    }
}

/// A number without the dust of binary fractions: `0.30000000000000004` is `0.3`.
fn tidy(value: f64) -> f64 {
    format!("{value:.12e}").parse().unwrap_or(value)
}

/// A number in the d3 format of a readout: `d`, `.2f`, `.1%`, and the plain number for the rest.
pub fn shown(value: &Value, format: Option<&str>) -> String {
    let Some(number) = value.as_f64() else {
        return value.as_str().unwrap_or_default().to_string();
    };
    let format = format.unwrap_or_default();
    let places = |kind: char| {
        let digits = format.strip_suffix(kind)?.rsplit('.').next()?;
        digits.parse::<usize>().ok().map(|n| n.min(12))
    };
    if let Some(places) = places('f') {
        return format!("{number:.places$}");
    }
    if let Some(places) = places('%') {
        return format!("{:.places$}%", number * 100.0);
    }
    match value.is_f64() {
        true => tidy(number).to_string(),
        false => value.to_string(),
    }
}

/// How a closed list of options is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Dropdown,
    Radio,
    Buttons,
    /// A list with this number of rows.
    List {
        rows: usize,
        many: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Row,
    Column,
    Grid,
}

/// What to draw for a model.
#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Button {
        label: String,
        tone: Tone,
    },
    Check {
        on: bool,
    },
    Toggle {
        on: bool,
        tone: Tone,
    },
    Valid {
        on: bool,
        text: String,
    },
    Field {
        entry: Entry,
        live: bool,
        hint: String,
    },
    /// `property` is what holds the position: one stop, or two when `range`.
    Slider {
        scale: Scale,
        property: &'static str,
        range: bool,
        live: bool,
        /// The format of the number beside the track, or `None` for no number.
        readout: Option<String>,
    },
    Choice {
        options: Vec<String>,
        picked: Vec<usize>,
        shape: Shape,
    },
    Progress {
        part: f32,
        tone: Tone,
    },
    Words {
        text: String,
    },
    Group {
        children: Vec<String>,
        flow: Flow,
    },
    Pages {
        children: Vec<String>,
        titles: Vec<String>,
        open: Option<usize>,
        folds: bool,
    },
    /// One child of several, chosen by the program.
    Stack {
        child: Option<String>,
    },
    Output,
    Unknown {
        name: String,
    },
}

impl Control {
    pub fn of(model: &Model) -> Self {
        let name = model.text("_model_name").unwrap_or_default();
        let name = name.strip_suffix("Model").unwrap_or(name);
        let live = |default: bool| model.flag("continuous_update", default);
        let (min, max) = (model.number("min"), model.number("max"));
        let slider = |property, range, base: Option<f64>, whole| {
            let (min, max) = (min.unwrap_or(0.0), max.unwrap_or(100.0));
            let step = model.number("step").filter(|step| *step > 0.0);
            let step = step.unwrap_or(if whole {
                1.0
            } else {
                (max - min).abs() / 100.0
            });
            let format = model.string("readout_format");
            Self::Slider {
                scale: Scale::Steps {
                    min,
                    max: max.max(min),
                    step: step.max(f64::MIN_POSITIVE),
                    base,
                    whole,
                },
                property,
                range,
                live: live(true),
                readout: model.flag("readout", true).then_some(format),
            }
        };
        let options = || model.strings("_options_labels");
        let stops = |range| Self::Slider {
            scale: Scale::Options(options()),
            property: "index",
            range,
            live: live(true),
            readout: model.flag("readout", true).then(String::new),
        };
        let choice = |shape| {
            let index = model.state.get("index");
            let picked = match index {
                Some(Value::Array(list)) => list.iter().filter_map(Value::as_u64).collect(),
                Some(one) => one.as_u64().into_iter().collect(),
                None => Vec::new(),
            };
            Self::Choice {
                options: options(),
                picked: picked.into_iter().map(|at| at as usize).collect(),
                shape,
            }
        };
        let field = |entry, default| Self::Field {
            entry,
            live: live(default),
            // ipywidgets writes a zero-width space for no placeholder.
            hint: model.string("placeholder").replace('\u{200b}', ""),
        };
        let rows = || model.index("rows").unwrap_or(5).clamp(1, 12);
        let group = |flow| Self::Group {
            children: model.children(),
            flow,
        };
        let pages = |folds| {
            let children = model.children();
            let first = if folds { None } else { Some(0) };
            let open = match model.state.get("selected_index") {
                Some(Value::Null) | None => first,
                Some(at) => at.as_u64().map(|at| at as usize),
            };
            Self::Pages {
                titles: model.titles(children.len()),
                open: open.filter(|at| *at < children.len()),
                children,
                folds,
            }
        };
        match name {
            "Button" => Self::Button {
                label: model.description(),
                tone: Tone::of(model.text("button_style")),
            },
            "Checkbox" => Self::Check {
                on: model.flag("value", false),
            },
            "ToggleButton" => Self::Toggle {
                on: model.flag("value", false),
                tone: Tone::of(model.text("button_style")),
            },
            "Valid" => Self::Valid {
                on: model.flag("value", false),
                text: model.string("readout"),
            },
            "Text" | "Combobox" => field(Entry::Line, true),
            "Password" => field(Entry::Password, true),
            "Textarea" => field(Entry::Area, true),
            "IntText" | "BoundedIntText" => field(Entry::Int { min, max }, false),
            "FloatText" | "BoundedFloatText" => field(Entry::Float { min, max }, false),
            "IntSlider" => slider("value", false, None, true),
            "FloatSlider" => slider("value", false, None, false),
            "FloatLogSlider" => {
                let base = model.number("base").filter(|base| *base > 1.0);
                slider("value", false, Some(base.unwrap_or(10.0)), false)
            }
            "IntRangeSlider" => slider("value", true, None, true),
            "FloatRangeSlider" => slider("value", true, None, false),
            "SelectionSlider" => stops(false),
            "SelectionRangeSlider" => stops(true),
            "Dropdown" => choice(Shape::Dropdown),
            "RadioButtons" => choice(Shape::Radio),
            "ToggleButtons" => choice(Shape::Buttons),
            "Select" => choice(Shape::List {
                rows: rows(),
                many: false,
            }),
            "SelectMultiple" => choice(Shape::List {
                rows: rows(),
                many: true,
            }),
            "IntProgress" | "FloatProgress" => {
                let (min, max) = (min.unwrap_or(0.0), max.unwrap_or(100.0));
                let value = model.number("value").unwrap_or(min);
                let part = match max > min {
                    true => ((value - min) / (max - min)).clamp(0.0, 1.0),
                    false => 0.0,
                };
                Self::Progress {
                    part: part as f32,
                    tone: Tone::of(model.text("bar_style")),
                }
            }
            "Label" => Self::Words {
                text: model.string("value"),
            },
            "HTML" | "HTMLMath" => Self::Words {
                text: html::text(model.text("value").unwrap_or_default()),
            },
            "HBox" => group(Flow::Row),
            "Box" | "VBox" => group(Flow::Column),
            "GridBox" => group(Flow::Grid),
            "Tab" => pages(false),
            "Accordion" => pages(true),
            "Stack" => Self::Stack {
                child: model
                    .index("selected_index")
                    .and_then(|at| model.children().get(at).cloned()),
            },
            "Output" => Self::Output,
            _ => Self::Unknown {
                name: name.to_string(),
            },
        }
    }
}

/// The change for a click on option `at`: one index, or the list of them when the list takes many.
pub fn pick(picked: &[usize], at: usize, many: bool) -> Value {
    if !many {
        return json!(at);
    }
    let mut picked: Vec<usize> = picked.to_vec();
    match picked.iter().position(|it| *it == at) {
        Some(place) => {
            picked.remove(place);
        }
        None => picked.push(at),
    }
    picked.sort_unstable();
    json!(picked)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(widgets: &mut Widgets, id: &str, state: Value) {
        let state = state.to_string();
        widgets.apply(id.into(), WidgetChange::Open { state });
    }

    fn update(widgets: &mut Widgets, id: &str, state: Value) {
        let state = state.to_string();
        widgets.apply(id.into(), WidgetChange::Update { state });
    }

    fn change(value: Value) -> Map<String, Value> {
        [("value".to_string(), value)].into_iter().collect()
    }

    fn control(state: Value) -> Control {
        let mut widgets = Widgets::default();
        open(&mut widgets, "a", state);
        Control::of(&widgets.models["a"])
    }

    #[test]
    fn an_older_position_from_the_kernel_waits_until_the_hand_is_still() {
        let mut widgets = Widgets::default();
        open(&mut widgets, "a", json!({"value": 1, "max": 10}));
        let t = Instant::now();
        assert_eq!(
            widgets.edit("a", change(json!(5)), t),
            Some(change(json!(5)))
        );
        update(&mut widgets, "a", json!({"value": 3, "max": 20}));
        assert_eq!(widgets.models["a"].state["value"], 5);
        assert_eq!(
            widgets.models["a"].state["max"], 20,
            "only the moved one waits"
        );
        assert!(!widgets.tick(t + HOLD / 2).changed);
        let end = widgets.tick(t + HOLD);
        assert!(end.changed && !end.more);
        assert_eq!(
            widgets.models["a"].state["value"], 3,
            "the kernel has the last word"
        );
    }

    #[test]
    fn a_drag_is_thinned_and_its_last_position_is_sent() {
        let mut widgets = Widgets::default();
        open(&mut widgets, "a", json!({"value": 0}));
        let t = Instant::now();
        assert!(widgets.edit("a", change(json!(1)), t).is_some());
        assert!(widgets.edit("a", change(json!(2)), t + GAP / 3).is_none());
        assert!(widgets.edit("a", change(json!(3)), t + GAP / 2).is_none());
        let tick = widgets.tick(t + GAP);
        assert_eq!(tick.send, vec![("a".to_string(), change(json!(3)))]);
        assert!(widgets.tick(t + GAP * 3).send.is_empty());
    }

    #[test]
    fn a_closed_model_is_not_an_unknown_one() {
        let mut widgets = Widgets::default();
        open(&mut widgets, "a", json!({}));
        widgets.apply("a".into(), WidgetChange::Close);
        assert!(widgets.closed.contains("a") && widgets.models.is_empty());
        assert!(
            widgets
                .edit("a", change(json!(1)), Instant::now())
                .is_none()
        );
        widgets.clear();
        assert!(widgets.closed.is_empty());
    }

    #[test]
    fn a_slider_keeps_its_precision() {
        let scale = |state: Value| match control(state) {
            Control::Slider { scale, .. } => scale,
            other => panic!("{other:?}"),
        };
        let fine =
            scale(json!({"_model_name": "FloatSliderModel", "min": 0.0, "max": 1.0, "step": 0.1}));
        assert_eq!(fine.last(), 10);
        assert_eq!(fine.value(3), json!(0.3));
        assert_eq!(fine.stop(&json!(0.7)), 7);
        let big = scale(
            json!({"_model_name": "IntSliderModel", "min": 16_000_000, "max": 20_000_000, "step": 7}),
        );
        for stop in [0, 1, 123_457, big.last()] {
            assert_eq!(big.stop(&big.value(stop)), stop);
        }
        assert_eq!(big.value(1), json!(16_000_007));
        assert_eq!(
            big.value(big.last()),
            json!(20_000_000),
            "the end is a stop"
        );
        let log = scale(json!({
            "_model_name": "FloatLogSliderModel", "min": -3.0, "max": 3.0, "step": 1.0, "base": 10.0
        }));
        assert_eq!(log.value(1), json!(0.01));
        assert_eq!(log.stop(&json!(100.0)), 5);
        let none = scale(json!({"_model_name": "IntSliderModel", "min": 5, "max": 5}));
        assert_eq!(none.value(none.last()), json!(5));
        assert_eq!(fine.stop(&json!(-4)), 0);
    }

    #[test]
    fn a_readout_follows_its_format() {
        assert_eq!(shown(&json!(0.5), Some(".2f")), "0.50");
        assert_eq!(shown(&json!(0.256), Some(".1%")), "25.6%");
        assert_eq!(shown(&json!(7), Some("d")), "7");
        assert_eq!(shown(&json!(0.1 + 0.2), Some(".3g")), "0.3");
    }

    #[test]
    fn a_number_field_reads_within_its_bounds() {
        let int = Entry::Int {
            min: Some(0.0),
            max: Some(10.0),
        };
        assert_eq!(int.read(" 7 "), Some(json!(7)));
        assert_eq!(int.read("99"), Some(json!(10)));
        assert_eq!(int.read("seven"), None);
        assert_eq!(int.read("nan"), None);
        let float = Entry::Float {
            min: None,
            max: None,
        };
        assert_eq!(float.read("1e3"), Some(json!(1000.0)));
        assert_eq!(Entry::Line.read(" a "), Some(json!(" a ")));
    }

    #[test]
    fn a_choice_reads_one_index_or_many() {
        let state = |name: &str, index: Value| json!({"_model_name": name, "_options_labels": ["a", "b", "c"], "index": index});
        let picked = |control| match control {
            Control::Choice { picked, .. } => picked,
            other => panic!("{other:?}"),
        };
        assert_eq!(picked(control(state("DropdownModel", json!(1)))), [1]);
        assert!(picked(control(state("DropdownModel", Value::Null))).is_empty());
        assert_eq!(
            picked(control(state("SelectMultipleModel", json!([0, 2])))),
            [0, 2]
        );
        assert_eq!(pick(&[0, 2], 1, true), json!([0, 1, 2]));
        assert_eq!(pick(&[0, 2], 2, true), json!([0]));
        assert_eq!(pick(&[0], 2, false), json!(2));
    }

    #[test]
    fn a_progress_bar_of_tqdm_reads_its_part_and_its_colour() {
        let bar = |max: f64, style: &str| {
            control(json!({
                "_model_name": "FloatProgressModel", "value": 25.0, "min": 0.0, "max": max,
                "bar_style": style
            }))
        };
        assert_eq!(
            bar(100.0, "danger"),
            Control::Progress {
                part: 0.25,
                tone: Tone::Danger
            }
        );
        assert!(matches!(bar(0.0, ""), Control::Progress { part, .. } if part == 0.0));
    }

    #[test]
    fn markup_is_text() {
        let text = |name: &str| match control(json!({
            "_model_name": name, "value": "<b>a</b> &lt; b<script>alert(1)</script>"
        })) {
            Control::Words { text } => text,
            other => panic!("{other:?}"),
        };
        assert_eq!(text("HTMLModel"), "a < b");
        assert!(
            text("LabelModel").starts_with("<b>"),
            "a label has no markup"
        );
    }

    #[test]
    fn pages_have_titles_in_both_versions() {
        let pages = |more: Value| {
            let mut state = json!({
                "_model_name": "TabModel", "children": ["IPY_MODEL_x", "IPY_MODEL_y"]
            });
            state
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            match control(state) {
                Control::Pages { titles, open, .. } => (titles, open),
                other => panic!("{other:?}"),
            }
        };
        let (titles, open) = pages(json!({"titles": ["One", ""], "selected_index": 1}));
        assert_eq!((titles, open), (vec!["One".into(), "2".into()], Some(1)));
        let (titles, open) = pages(json!({"_titles": {"1": "Two"}, "selected_index": 9}));
        assert_eq!((titles, open), (vec!["1".into(), "Two".into()], None));
    }

    #[test]
    fn a_layout_hides_sizes_and_grows() {
        let mut widgets = Widgets::default();
        open(
            &mut widgets,
            "l",
            json!({"display": "none", "width": "50%", "flex": "2",
            "grid_template_columns": "repeat(3, 100px)"}),
        );
        open(&mut widgets, "a", json!({"layout": "IPY_MODEL_l"}));
        let layout = widgets.layout(&widgets.models["a"]);
        assert_eq!(
            layout,
            Layout {
                hidden: true,
                width: Some(Length::Part(0.5)),
                grow: true,
                columns: Some(3)
            }
        );
        open(&mut widgets, "b", json!({"layout": "IPY_MODEL_gone"}));
        assert_eq!(widgets.layout(&widgets.models["b"]), Layout::default());
    }

    #[test]
    fn a_model_of_no_known_type_says_its_name() {
        let state = json!({"_model_name": "LeafletMapModel"});
        assert!(matches!(control(state), Control::Unknown { name } if name == "LeafletMap"));
        assert!(matches!(control(json!({})), Control::Unknown { .. }));
    }
}
