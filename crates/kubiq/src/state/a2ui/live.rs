//! A surface that is being used rather than only looked at, and the messages that change it.
//!
//! **A surface changes in place.** [`Live::apply`] takes the four messages of the protocol —
//! `createSurface`, `updateComponents`, `updateDataModel` and `deleteSurface` — and is pure. The
//! buffers follow in [`Host::sync`]: an input whose scoped key and pointer are still there keeps its
//! entity, and with it the cursor and the keyboard. A message for one component therefore never
//! takes the field a reader is typing into.
//!
//! **This is the one module under `state/a2ui/` that names gpui**, and the reason is the rule the
//! UI skill states for when a component-library type may live in `state/`: the widget's state has
//! to *be* the model. Here it literally is — the text in a field is the value at the pointer the
//! field binds to, with no second copy anywhere. A `String` beside the `Entity` would be two
//! answers to one question.
//!
//! **A field's subscription lives in the map with it.** A gpui `Subscription` unsubscribes when it
//! drops, so clearing [`Live::fields`] is the whole teardown of an old surface — there is no list
//! to remember to prune, and a field from a payload that has been edited away cannot still be
//! writing into the model.
//!
//! **Only an input that is typed into or dragged gets an entity.** A checkbox and a choice are
//! clicks: they write through the renderer's callback and hold nothing, so a surface with no text
//! field and no slider allocates nothing at all.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{AppContext as _, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use gpui_component::slider::{SliderEvent, SliderState, SliderValue};
use serde_json::{Map, Value};

use super::action::{self, Fired};
use super::transient::Transient;
use super::{Kind, Parsed, Scope, Surface, scoped, value};

/// How many fired actions the page keeps. A log is a record of the last few clicks, not a history.
pub const LOG_MAX: usize = 50;

/// One text input in a drawn surface: its buffer, where it writes, and the subscription that does
/// the writing.
pub struct Field {
    pub input: Entity<InputState>,
    /// The **absolute** pointer this field writes to, already resolved through its template scope.
    pub path: String,
    _sub: Subscription,
}

impl Field {
    pub fn new(input: Entity<InputState>, path: String, subscription: Subscription) -> Self {
        Self {
            input,
            path,
            _sub: subscription,
        }
    }
}

/// One `longText` field in a drawn surface. A field of several lines has another state type than a
/// field of one line.
pub struct Area {
    pub input: Entity<TextareaState>,
    /// The **absolute** pointer this field writes to.
    pub path: String,
    rows: usize,
    _sub: Subscription,
}

/// One input the renderer will draw that needs a buffer behind it.
///
/// Produced without a window, which is what lets the template arithmetic — the part that turns a
/// relative `qty` into `/rows/2/qty` — be tested without one.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// `componentId@itemPrefix`, unique across the repeats of one template component.
    pub key: String,
    pub component: String,
    pub path: String,
    pub seed: String,
    pub placeholder: String,
    /// The `obscured` variant: a secret, drawn as dots.
    pub masked: bool,
    /// The least number of lines of a `longText`. `None` for a field of one line.
    pub rows: Option<usize>,
}

/// The least number of lines of a `longText` field, for the `rows` of its payload.
pub fn area_rows(rows: Option<f32>) -> usize {
    // A cast of NaN is 0.
    (rows.unwrap_or(3.0) as usize).clamp(1, 40)
}

/// One slider in a drawn surface: the state the drag moves, and where it writes.
pub struct Drag {
    pub state: Entity<SliderState>,
    pub path: String,
    range: Range,
    _sub: Subscription,
}

/// The ends of a slider and the distance between two of its stops.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

impl Range {
    /// The largest end of a range. The distance between two of them is still a finite `f32`.
    const LARGEST: f32 = 1e30;

    /// The catalog's `steps` is the number of divisions. With none named, a hundredth of the range
    /// is the grain. A backwards or empty range is made one that a thumb can move along.
    pub fn of(min: Option<f32>, max: Option<f32>, steps: Option<u32>) -> Self {
        let end = |end: Option<f32>| {
            end.filter(|end| !end.is_nan())
                .map(|end| end.clamp(-Self::LARGEST, Self::LARGEST))
        };
        // An end that is not given stays on its own side of the one that is.
        let (a, b) = match (end(min), end(max)) {
            (Some(min), Some(max)) => (min, max),
            (Some(min), None) => (min, min.max(1.0)),
            (None, Some(max)) => (max.min(0.0), max),
            (None, None) => (0.0, 1.0),
        };
        let (min, mut max) = (a.min(b), a.max(b));
        // Two ends that differ by less than an `f32` can hold are one.
        let grain = (min.abs().max(max.abs()) * f32::EPSILON * 8.0).max(1e-30);
        if max - min <= grain {
            max = min + (min.abs() * 0.01).max(1.0);
        }
        let steps = match steps.unwrap_or(0) {
            0 => 100,
            steps => steps,
        };
        Self {
            min,
            max,
            step: (max - min) / steps as f32,
        }
    }

    /// The value of the model as a slider shows it: the least one when there is none.
    pub fn read(&self, value: Option<f64>) -> f32 {
        value.map_or(self.min, |value| {
            (value as f32).clamp(-Self::LARGEST, Self::LARGEST)
        })
    }

    /// A dragged value as the model keeps it, with the noise of the arithmetic taken off.
    pub fn round(&self, value: f32) -> f64 {
        let places = (2.0 - f64::from(self.step).abs().log10().floor()).clamp(0.0, 6.0);
        let grain = 10f64.powf(places);
        (f64::from(value) * grain).round() / grain
    }
}

/// One slider that needs a state behind it.
#[derive(Debug, Clone, PartialEq)]
pub struct DragSlot {
    pub key: String,
    pub path: String,
    pub range: Range,
    pub value: f32,
}

/// Every slider in the surface that writes somewhere, in the order the renderer would reach them.
pub fn drag_slots(surface: &Surface, model: &Value) -> Vec<DragSlot> {
    let mut slots = Vec::new();
    super::walk_in(surface, model, &mut |component, scope| {
        let Kind::Slider {
            value,
            min,
            max,
            steps,
            ..
        } = &component.kind
        else {
            return;
        };
        let Some(path) = value.as_ref().and_then(|value| value.write_target(scope)) else {
            return;
        };
        let range = Range::of(*min, *max, *steps);
        let now = value.as_ref().and_then(|value| value.as_f64(model, scope));
        slots.push(DragSlot {
            key: scoped(&component.id, scope),
            path,
            range,
            value: range.read(now),
        });
    });
    slots
}

/// Every input in the surface that needs a buffer, in the order the renderer would reach them.
///
/// A field inside a tab that is not forward still gets one: which tab is showing is navigation,
/// and what has been typed into the others must survive a reader looking away.
pub fn input_slots(parsed: &Parsed) -> Vec<Slot> {
    input_slots_in(&parsed.surface, &parsed.model)
}

/// The same over a live surface, with no copy of its model.
pub fn input_slots_in(surface: &Surface, model: &Value) -> Vec<Slot> {
    let mut slots = Vec::new();
    super::walk_in(surface, model, &mut |component, scope| {
        let (value, placeholder, variant, rows) = match &component.kind {
            Kind::TextField {
                value,
                placeholder,
                variant,
                rows,
                ..
            } => (
                value.as_ref(),
                placeholder.as_ref(),
                variant.as_deref(),
                *rows,
            ),
            Kind::DateTimeInput { value, .. } => (value.as_ref(), None, None, None),
            _ => return,
        };
        // A literal value is a field with nowhere to write, and the renderer draws it as the
        // unwritable thing it is rather than pretending a keystroke went somewhere.
        let Some(path) = value.and_then(|value| value.write_target(scope)) else {
            return;
        };
        let rows = (variant == Some("longText")).then(|| area_rows(rows));
        let seed = value
            .map(|value| value.as_display_string(model, scope))
            .unwrap_or_default();
        let seed = match rows {
            // A buffer of several lines keeps no carriage return, so a text with one would never
            // be equal to what the buffer holds.
            Some(_) => seed.replace("\r\n", "\n"),
            None => seed,
        };
        slots.push(Slot {
            key: scoped(&component.id, scope),
            component: component.id.clone(),
            path,
            seed,
            placeholder: placeholder
                .map(|text| text.as_display_string(model, scope))
                .unwrap_or_default(),
            masked: variant == Some("obscured"),
            rows,
        });
    });
    slots
}

/// The surface the page is showing, its data model, where the reader has navigated to, and what
/// has been sent.
///
/// `surface` is the last payload that **parsed**, which is not always the payload in the editor: a
/// half-typed one sets `error` and leaves everything else alone, because dropping the surface on
/// every intermediate keystroke would drop every field buffer with it and throw away what the
/// reader had typed into the drawing.
#[derive(Default)]
pub struct Live {
    pub surface: Option<Surface>,
    pub error: Option<String>,
    pub surface_id: String,
    pub send_data_model: bool,
    pub model: Value,
    /// The tab forward in each `Tabs`, by component id. Absent means the first.
    pub tabs: HashMap<String, usize>,
    /// The `Modal` whose content is disclosed, if any.
    pub modal: Option<String>,
    /// One entry per text input, by [`Slot::key`].
    pub fields: HashMap<String, Field>,
    /// One entry per `longText` field, by the same key. A field is in one of the two maps.
    pub areas: HashMap<String, Area>,
    /// One entry per bound slider, by its scoped key.
    pub sliders: HashMap<String, Drag>,
    /// What the components remember between frames: open menus, hover, scroll.
    pub transient: Transient,
    revision: u64,
    /// What blocked the last action, by the scoped key of the input that refused it.
    pub invalid: HashMap<String, String>,
    /// Fired envelopes and local calls, newest first.
    pub log: Vec<String>,
}

/// What one message did to a surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Created,
    Components,
    Model,
    Deleted,
}

impl Live {
    /// Take one message of the protocol: `createSurface`, `updateComponents`, `updateDataModel` or
    /// `deleteSurface`.
    ///
    /// A message is applied whole or not at all, and the error is a sentence for a person. The
    /// surface that is there stays there after an error. The buffers are not touched here: a view
    /// calls [`Host::apply`], which does both.
    pub fn apply(&mut self, message: &Value) -> Result<Change, String> {
        let body = |name: &str| message.get(name);
        if body("createSurface").is_some() {
            let parsed = super::parse_value(message.clone())?;
            self.create(parsed);
            return Ok(Change::Created);
        }
        if let Some(body) = body("updateComponents") {
            self.addressed(body)?;
            let read = |name: &str| match body.get(name) {
                None | Some(Value::Null) => Ok(&[] as &[Value]),
                Some(Value::Array(items)) => Ok(items.as_slice()),
                Some(_) => Err(format!("`updateComponents.{name}` is not a list")),
            };
            let changed = read("components")?
                .iter()
                .map(|raw| super::component(raw.clone()))
                .collect::<Result<Vec<_>, _>>()?;
            let removed = read("removed")?;
            let Some(surface) = self.surface.as_mut() else {
                return Err("there is no surface to update".to_string());
            };
            for id in removed.iter().filter_map(Value::as_str) {
                surface.by_id.remove(id);
            }
            for component in changed {
                surface.by_id.insert(component.id.clone(), component);
            }
            self.changed();
            return Ok(Change::Components);
        }
        if let Some(body) = body("updateDataModel") {
            self.addressed(body)?;
            let path = body.get("path").and_then(Value::as_str).unwrap_or("/");
            let value = body.get("value").cloned().unwrap_or(Value::Null);
            value::set(&mut self.model, path, value)?;
            if self.model.is_null() {
                self.model = Value::Object(Map::new());
            }
            self.changed();
            return Ok(Change::Model);
        }
        if let Some(body) = body("deleteSurface") {
            self.addressed(body)?;
            let (log, revision) = (std::mem::take(&mut self.log), self.revision);
            *self = Live {
                log,
                revision: revision + 1,
                ..Live::default()
            };
            return Ok(Change::Deleted);
        }
        Err(
            "the message is none of `createSurface`, `updateComponents`, `updateDataModel` and \
             `deleteSurface`"
                .to_string(),
        )
    }

    /// Show a parsed payload as a new surface.
    ///
    /// Navigation, checks and the data model start again: a payload that is created carries its
    /// own. The log stays, because it is a record of what was sent and not state of the surface.
    pub fn create(&mut self, parsed: Parsed) {
        self.error = None;
        self.tabs.clear();
        self.modal = None;
        self.invalid.clear();
        self.transient = Transient::default();
        self.surface = Some(parsed.surface);
        self.surface_id = parsed.surface_id;
        self.send_data_model = parsed.send_data_model;
        self.model = parsed.model;
        self.changed();
    }

    /// A message with a `surfaceId` is for that surface only. One with none is for this one.
    fn addressed(&self, body: &Value) -> Result<(), String> {
        if self.surface.is_none() {
            return Err("there is no surface to update".to_string());
        }
        match body.get("surfaceId").and_then(Value::as_str) {
            Some(id) if id != self.surface_id => Err(format!("no surface has the id `{id}`")),
            _ => Ok(()),
        }
    }

    /// Something a component reads has changed: move the revision, and forget what the components
    /// that are gone remembered.
    fn changed(&mut self) {
        self.revision += 1;
        let Some(surface) = &self.surface else {
            return;
        };
        let model = &self.model;
        let held = |key: &str| {
            let (component, item, _) = Live::scope_of(key);
            surface.by_id.contains_key(&component)
                && item.is_none_or(|item| value::get(model, &item).is_some())
        };
        self.transient.retain(held);
        self.invalid.retain(|key, _| held(key));
        self.tabs.retain(|id, _| surface.by_id.contains_key(id));
        if self
            .modal
            .as_ref()
            .is_some_and(|id| surface.get(id).is_none())
        {
            self.modal = None;
        }
    }

    /// Counts every change to the components and to the data model. A component that keeps
    /// something it derived from them compares this. Code that writes `model` or `surface` by hand
    /// calls [`Live::touch`].
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// What the surface asks for and does not get ([`super::problems`]). A host reads it after
    /// [`Host::apply`] and shows it where its author looks. The surface itself shows nothing.
    pub fn problems(&self) -> Vec<String> {
        self.surface
            .as_ref()
            .map(|surface| super::problems(surface, &self.model))
            .unwrap_or_default()
    }

    /// Whether a check of the surface fails now, so that its buttons say so before a press.
    pub fn blocked(&self) -> bool {
        self.surface
            .as_ref()
            .is_some_and(|surface| !action::blocking_checks_in(surface, &self.model).is_empty())
    }

    /// Resolve a gesture on a component ([`action::fire`]), log it, and keep what refused it.
    pub fn fire(
        &mut self,
        key: &str,
        prop: &str,
        extra: Map<String, Value>,
        timestamp: &str,
    ) -> Option<Fired> {
        let (fired, failures) = action::fire(
            self.surface.as_ref()?,
            &self.model,
            &self.surface_id,
            self.send_data_model,
            key,
            prop,
            extra,
            timestamp,
        )?;
        self.invalid = failures.into_iter().collect();
        self.record(fired.entry());
        Some(fired)
    }

    /// Open a modal, or shut it when it is the open one.
    pub fn toggle_modal(&mut self, id: String) {
        self.modal = (self.modal.as_deref() != Some(id.as_str())).then_some(id);
    }

    /// Write one value into the data model. Every keystroke and every click ends here.
    ///
    /// A pointer that the model cannot take ([`value::set`]) writes nothing. That is a mistake of the
    /// payload, so the log has it.
    pub fn set(&mut self, pointer: &str, value: Value) {
        match value::set(&mut self.model, pointer, value) {
            Ok(()) => self.revision += 1,
            Err(problem) => self.record(problem),
        }
    }

    /// What is at a pointer now — what a control reads to draw itself.
    pub fn get(&self, pointer: &str) -> Option<&Value> {
        value::get(&self.model, pointer)
    }

    /// Record something that left the surface, and forget the oldest when the log is full.
    pub fn record(&mut self, entry: String) {
        self.log.insert(0, entry);
        self.log.truncate(LOG_MAX);
    }

    /// The surface and its model together, for the pure functions that want a whole payload.
    ///
    /// A clone of the map, which is what keeps [`super::walk`] and [`super::action`] free of any
    /// notion of a live surface — they take what a parse produced, and this is how a live one says
    /// what it currently is.
    pub fn parsed(&self) -> Option<Parsed> {
        Some(Parsed {
            surface: self.surface.clone()?,
            surface_id: self.surface_id.clone(),
            model: self.model.clone(),
            send_data_model: self.send_data_model,
        })
    }

    /// The scope a component is drawn in, given the key it was drawn under.
    ///
    /// The key carries the template item after its `@`, which is the whole of a scope bar the
    /// index — and the index is recovered from the item's last segment, because a template item is
    /// always an array element.
    pub fn scope_of(key: &str) -> (String, Option<String>, Option<usize>) {
        let (component, item) = key.split_once('@').unwrap_or((key, ""));
        let index = item
            .rsplit('/')
            .next()
            .and_then(|last| last.parse::<usize>().ok());
        (
            component.to_string(),
            (!item.is_empty()).then(|| item.to_string()),
            index,
        )
    }
}

/// A scope built back out of what [`Live::scope_of`] recovered.
pub fn scope<'a>(item: Option<&'a String>, index: Option<usize>) -> Scope<'a> {
    Scope {
        item: item.map(String::as_str),
        index,
    }
}

type Reach<V> = Rc<dyn Fn(&mut V) -> Option<&mut Live>>;
type Wrote<V> = Rc<dyn Fn(&mut V, &str, &Value, &mut Window, &mut Context<V>)>;
type Told<V> = Rc<dyn Fn(&mut V, Fired, &mut Window, &mut Context<V>)>;

/// How a view of any type owns a live surface.
///
/// The view says where its [`Live`] is and what to do with what the surface sends. Everything else
/// a hosted surface needs is here and in `crate::ui::a2ui::hooks`: the messages, the buffers, and
/// the write of every control. A view with several surfaces makes one host for each, and the
/// closure finds the right one. It answers `None` when that surface is gone.
pub struct Host<V> {
    live: Reach<V>,
    fired: Told<V>,
    wrote: Wrote<V>,
}

impl<V> Clone for Host<V> {
    fn clone(&self) -> Self {
        Self {
            live: self.live.clone(),
            fired: self.fired.clone(),
            wrote: self.wrote.clone(),
        }
    }
}

impl<V: 'static> Host<V> {
    pub fn new(
        live: impl Fn(&mut V) -> Option<&mut Live> + 'static,
        fired: impl Fn(&mut V, Fired, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        Self {
            live: Rc::new(live),
            fired: Rc::new(fired),
            wrote: Rc::new(|_, _, _, _, _| {}),
        }
    }

    /// Hear every value a reader writes, a keystroke and a drag included, after the model has it.
    /// The arguments are the absolute pointer and the value.
    pub fn on_write(
        mut self,
        wrote: impl Fn(&mut V, &str, &Value, &mut Window, &mut Context<V>) + 'static,
    ) -> Self {
        self.wrote = Rc::new(wrote);
        self
    }

    pub fn live<'a>(&self, view: &'a mut V) -> Option<&'a mut Live> {
        (self.live)(view)
    }

    /// Take one message ([`Live::apply`]) and bring the buffers in step with it.
    pub fn apply(
        &self,
        view: &mut V,
        message: &Value,
        window: &mut Window,
        cx: &mut Context<V>,
    ) -> Result<Change, String> {
        let live = self.live(view).ok_or("the surface is gone")?;
        let change = live.apply(message)?;
        self.sync(view, window, cx);
        Ok(change)
    }

    /// Write one value a control produced, tell the view, and bring the buffers in step.
    pub fn write(
        &self,
        view: &mut V,
        path: &str,
        value: Value,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let Some(live) = self.live(view) else {
            return;
        };
        live.set(path, value.clone());
        self.sync(view, window, cx);
        (self.wrote)(view, path, &value, window, cx);
        cx.notify();
    }

    /// Resolve a gesture and hand what came of it to the view.
    pub fn fire(
        &self,
        view: &mut V,
        key: &str,
        prop: &str,
        extra: Map<String, Value>,
        window: &mut Window,
        cx: &mut Context<V>,
    ) {
        let fired = self
            .live(view)
            .and_then(|live| live.fire(key, prop, extra, &action::now()));
        if let Some(fired) = fired {
            (self.fired)(view, fired, window, cx);
        }
        cx.notify();
    }

    /// Give every input of the surface its buffer, and take the buffer of every input that is gone.
    ///
    /// Never called while drawing: a render that allocated an entity would allocate one each frame.
    /// An input whose scoped key and pointer did not change keeps its entity. Its text is replaced
    /// only when the model now says something else, so a reader who types keeps the cursor.
    pub fn sync(&self, view: &mut V, window: &mut Window, cx: &mut Context<V>) {
        let Some(live) = self.live(view) else {
            return;
        };
        let (inputs, drags) = match &live.surface {
            Some(surface) => (
                input_slots_in(surface, &live.model),
                drag_slots(surface, &live.model),
            ),
            None => Default::default(),
        };
        let mut held = std::mem::take(&mut live.fields);
        let mut held_areas = std::mem::take(&mut live.areas);
        let mut held_drags = std::mem::take(&mut live.sliders);

        let mut fields = HashMap::with_capacity(inputs.len());
        let mut areas = HashMap::new();
        for slot in inputs {
            if let Some(rows) = slot.rows {
                let kept = held_areas
                    .remove(&slot.key)
                    .filter(|one| one.path == slot.path && one.rows == rows);
                let area = match kept {
                    Some(area) => {
                        refresh_area(&area.input, &slot, window, cx);
                        area
                    }
                    None => self.area(&slot, rows, window, cx),
                };
                areas.insert(slot.key, area);
                continue;
            }
            let kept = held.remove(&slot.key).filter(|one| one.path == slot.path);
            let field = match kept {
                Some(field) => {
                    refresh_input(&field.input, &slot, window, cx);
                    field
                }
                None => self.input(&slot, window, cx),
            };
            fields.insert(slot.key, field);
        }
        let mut sliders = HashMap::with_capacity(drags.len());
        for slot in drags {
            let kept = held_drags
                .remove(&slot.key)
                .filter(|one| one.path == slot.path && one.range == slot.range);
            let drag = match kept {
                Some(drag) => {
                    // Half a step: a thumb between two stops is where the drag has it.
                    let now = drag.state.read(cx).value().start();
                    if (now - slot.value).abs() > slot.range.step * 0.5 {
                        drag.state
                            .update(cx, |state, cx| state.set_value(slot.value, window, cx));
                    }
                    drag
                }
                None => self.drag(&slot, window, cx),
            };
            sliders.insert(slot.key, drag);
        }
        if let Some(live) = self.live(view) {
            live.fields = fields;
            live.areas = areas;
            live.sliders = sliders;
        }
        cx.notify();
    }

    fn input(&self, slot: &Slot, window: &mut Window, cx: &mut Context<V>) -> Field {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(&slot.seed)
                .placeholder(slot.placeholder.clone())
                .masked(slot.masked)
        });
        let (host, path) = (self.clone(), slot.path.clone());
        let heard = move |view: &mut V,
                          input: &Entity<InputState>,
                          event: &InputEvent,
                          window: &mut Window,
                          cx: &mut Context<V>| {
            if matches!(event, InputEvent::Change) {
                let typed = Value::String(input.read(cx).value().to_string());
                host.write(view, &path, typed, window, cx);
            }
        };
        let subscription = cx.subscribe_in(&input, window, heard);
        Field::new(input, slot.path.clone(), subscription)
    }

    fn area(&self, slot: &Slot, rows: usize, window: &mut Window, cx: &mut Context<V>) -> Area {
        let input = cx.new(|cx| {
            // It grows with its text to a limit, and scrolls after that.
            TextareaState::new(window, cx)
                .auto_grow(rows, rows.max(12))
                .default_value(&slot.seed)
                .placeholder(slot.placeholder.clone())
        });
        let (host, path) = (self.clone(), slot.path.clone());
        let heard = move |view: &mut V,
                          input: &Entity<TextareaState>,
                          event: &InputEvent,
                          window: &mut Window,
                          cx: &mut Context<V>| {
            if matches!(event, InputEvent::Change) {
                let typed = Value::String(input.read(cx).value().to_string());
                host.write(view, &path, typed, window, cx);
            }
        };
        let subscription = cx.subscribe_in(&input, window, heard);
        Area {
            input,
            path: slot.path.clone(),
            rows,
            _sub: subscription,
        }
    }

    fn drag(&self, slot: &DragSlot, window: &mut Window, cx: &mut Context<V>) -> Drag {
        let Range { min, max, step } = slot.range;
        let state = cx.new(|_| {
            // Each of the two setters clamps the value between the ends it has at that moment, and
            // a clamp between reversed ends panics. The ends start at 0 and 100.
            let state = SliderState::new();
            let state = match max >= 0.0 {
                true => state.max(max).min(min),
                false => state.min(min).max(max),
            };
            state.step(step).default_value(slot.value.clamp(min, max))
        });
        let (host, path, range) = (self.clone(), slot.path.clone(), slot.range);
        let heard = move |view: &mut V,
                          _: &Entity<SliderState>,
                          event: &SliderEvent,
                          window: &mut Window,
                          cx: &mut Context<V>| {
            if let SliderEvent::Change(SliderValue::Single(value)) = event {
                let value = serde_json::json!(range.round(*value));
                host.write(view, &path, value, window, cx);
            }
        };
        let subscription = cx.subscribe_in(&state, window, heard);
        Drag {
            state,
            path: slot.path.clone(),
            range,
            _sub: subscription,
        }
    }
}

/// Bring a buffer that stays in step with its slot.
fn refresh_input<V: 'static>(
    input: &Entity<InputState>,
    slot: &Slot,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let (text, hint) = {
        let held = input.read(cx);
        (
            held.value().as_ref() != slot.seed,
            held.presentation().placeholder().as_ref() != slot.placeholder,
        )
    };
    if text {
        input.update(cx, |state, cx| {
            state.set_value(slot.seed.clone(), window, cx)
        });
    }
    if hint {
        input.update(cx, |state, cx| {
            state.set_placeholder(slot.placeholder.clone(), window, cx)
        });
    }
}

/// The same for a buffer of several lines. The two states are one generic type that the library
/// does not export, so nothing here can be written over both.
fn refresh_area<V: 'static>(
    input: &Entity<TextareaState>,
    slot: &Slot,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let (text, hint) = {
        let held = input.read(cx);
        (
            held.value().as_ref() != slot.seed,
            held.presentation().placeholder().as_ref() != slot.placeholder,
        )
    };
    input.update(cx, |state, cx| {
        if text {
            state.set_value(slot.seed.clone(), window, cx);
        }
        if hint {
            state.set_placeholder(slot.placeholder.clone(), window, cx);
        }
    });
}

/// The components that take all the height their place has, by id.
///
/// A `Table` with `fill` can only fill when every container above it passes the height down, so
/// what fills is a property of the tree and not of one component. A container fills when something
/// in it does. `Split` always fills. `Scroll` and `SurfaceView` fill when they have no height.
pub fn filling(surface: &Surface) -> HashSet<String> {
    fn visit(surface: &Surface, id: &str, depth: u32, seen: &mut HashMap<String, bool>) -> bool {
        if let Some(known) = seen.get(id) {
            return *known;
        }
        if depth > super::MAX_DEPTH {
            return false;
        }
        let Some(component) = surface.get(id) else {
            return false;
        };
        // Known before its children are asked, which is what ends a cycle.
        seen.insert(id.to_string(), false);
        let mut any = |ids: Vec<&str>| {
            let mut fills = false;
            for id in ids {
                fills |= visit(surface, id, depth + 1, seen);
            }
            fills
        };
        let fills = match &component.kind {
            Kind::Row { children, .. } | Kind::Column { children, .. } => {
                any(children.ids().iter().map(String::as_str).collect())
            }
            Kind::Card { child } => any(child.iter().map(String::as_str).collect()),
            Kind::Tabs { tabs } => any(tabs.iter().map(|tab| tab.child.as_str()).collect()),
            Kind::Extension { component, props } => {
                let sized = props.get("height").is_some_and(|height| !height.is_null());
                let asked = props.get("fill").and_then(Value::as_bool) == Some(true);
                let kids: Vec<super::Children> = super::extension_children(props);
                let inner = any(kids
                    .iter()
                    .flat_map(|kids| kids.ids())
                    .map(String::as_str)
                    .collect());
                match component.as_str() {
                    // A cell of a grid is as high as its row, so nothing passes through it.
                    "Grid" | "Cell" => false,
                    "Split" => true,
                    "Scroll" | "SurfaceView" => !sized,
                    _ => asked || (!sized && inner),
                }
            }
            _ => false,
        };
        seen.insert(id.to_string(), fills);
        fills
    }
    let mut seen = HashMap::new();
    visit(surface, &surface.root, 0, &mut seen);
    // Every other component too: a `Modal` or a `Grid` shows children the walk above gave up on.
    for id in surface.by_id.keys() {
        visit(surface, id, 0, &mut seen);
    }
    let mut fills: HashSet<String> = seen
        .into_iter()
        .filter_map(|(id, fills)| fills.then_some(id))
        .collect();
    // The cells of one row of a grid are equally high, so what is in a cell takes that height too,
    // and tiles beside each other end on one line.
    for component in surface.by_id.values() {
        if let Kind::Extension { component, props } = &component.kind
            && component == "Cell"
        {
            stretch(surface, props, 0, &mut fills);
        }
    }
    fills
}

/// Mark the child of a cell or of a panel as one that takes the height there is.
fn stretch(surface: &Surface, props: &Map<String, Value>, depth: u32, fills: &mut HashSet<String>) {
    let child = props.get("child").and_then(Value::as_str);
    let Some(child) = child.and_then(|id| surface.get(id)) else {
        return;
    };
    match &child.kind {
        Kind::Card { .. } => {
            fills.insert(child.id.clone());
        }
        Kind::Extension { component, props }
            if props.get("height").is_none_or(Value::is_null)
                && matches!(
                    component.as_str(),
                    "Panel" | "Stat" | "Chart" | "Table" | "Tree" | "Log" | "Code" | "Empty"
                ) =>
        {
            fills.insert(child.id.clone());
            if component == "Panel" && depth < super::MAX_DEPTH {
                stretch(surface, props, depth + 1, fills);
            }
        }
        _ => {}
    }
}
