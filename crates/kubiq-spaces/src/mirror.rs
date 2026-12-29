//! What the interface would hold after a run of events: every surface, the layout, the chrome.
//!
//! The CLI writes it with `--dump`, and a test reads it to see what a space drew, without GPUI.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;

use crate::canvas::{Doc, Op};
use crate::canvas_layout;
use crate::limits;
use crate::nsh::Told;
use crate::proto::{
    Channel, Command, ConsoleLine, Dialog, Event, Layout, PickAsk, PickWhat, Request, StatusItem,
};

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Surface {
    #[serde(rename_all = "camelCase")]
    A2ui {
        catalog_id: Option<String>,
        components: BTreeMap<String, Value>,
        data_model: Value,
    },
    Canvas {
        document: Doc,
        selection: Vec<String>,
    },
    Html {
        url: String,
    },
    /// The file of the view, and the last events of the program for it.
    Nsh {
        view: String,
        data: Value,
        told: Vec<Told>,
    },
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Mirror {
    pub surfaces: BTreeMap<String, Surface>,
    pub layout: Layout,
    pub commands: Vec<Command>,
    pub status: Vec<StatusItem>,
    pub toasts: Vec<String>,
    pub console: Vec<ConsoleLine>,
    /// The open questions, the oldest first. The user sees that one.
    pub dialogs: Vec<Asked>,
    /// The open dialog of Kubiq where the user selects something for the space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pick: Option<Picking>,
    pub ready: bool,
    pub crashed: Option<String>,
    /// The files that the space opened in the editor, as `src/a.ts` or `src/a.ts:12`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The web addresses that the space opened for the user.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// What the space has for agents now.
    #[serde(skip_serializing_if = "Channel::is_empty")]
    pub channel: Channel,
    /// The last events for agents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub emitted: Vec<Emitted>,
    /// The last answers to the calls of agents.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub returned: Vec<Returned>,
    /// The bytes that came for the surfaces since they were last counted.
    #[serde(skip)]
    fed: usize,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Asked {
    pub id: u64,
    #[serde(flatten)]
    pub spec: Dialog,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Picking {
    pub id: u64,
    #[serde(flatten)]
    pub ask: PickAsk,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Emitted {
    pub event: String,
    pub data: Value,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Returned {
    pub ok: bool,
    pub value: Value,
}

/// Write `value` at a JSON Pointer, the way `updateDataModel` does. `null` removes the key.
pub fn set_pointer(model: &mut Value, pointer: &str, value: Value) {
    if pointer.is_empty() || pointer == "/" {
        *model = value;
        return;
    }
    let parts: Vec<String> = pointer
        .trim_start_matches('/')
        .split('/')
        .map(|p| p.replace("~1", "/").replace("~0", "~"))
        .collect();
    let mut at = model;
    for (i, part) in parts.iter().enumerate() {
        let last = i == parts.len() - 1;
        if let Value::Array(list) = at {
            let Ok(index) = part.parse::<usize>() else {
                return;
            };
            if last {
                if index < list.len() {
                    list[index] = value;
                } else {
                    list.push(value);
                }
                return;
            }
            if index >= list.len() {
                list.push(Value::Object(Default::default()));
            }
            let index = index.min(list.len() - 1);
            at = &mut list[index];
            continue;
        }
        if !at.is_object() {
            *at = Value::Object(Default::default());
        }
        let map = at.as_object_mut().unwrap();
        if last {
            if value.is_null() {
                map.remove(part);
            } else {
                map.insert(part.clone(), value);
            }
            return;
        }
        at = map
            .entry(part.clone())
            .or_insert_with(|| Value::Object(Default::default()));
    }
}

/// The size of a value as JSON.
fn size(value: &impl Serialize) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // A count does not fail, and what does not serialize has no size.
    let _ = serde_json::to_writer(&mut count, value);
    count.0
}

/// Apply the changes of a canvas, as the interface does. The answer is the new selection.
fn draw(doc: &mut Doc, ops: &[Op]) -> Option<Vec<String>> {
    let (mut view, mut selected) = (None, None);
    for op in ops {
        match op {
            Op::Reset { .. } => view = None,
            Op::View { view: to } => view = Some(*to),
            Op::Select { ids } => selected = Some(ids.clone()),
            _ => {}
        }
    }
    let most = limits::NODES.max(limits::EDGES) * limits::HELD;
    canvas_layout::apply_all(doc, ops.to_vec(), most);
    doc.view = view.or(doc.view);
    selected
}

/// The last entries of [`Mirror::files`], [`Mirror::emitted`] and [`Mirror::returned`].
const KEPT: usize = 50;

fn keep<T>(list: &mut Vec<T>, one: T) {
    list.push(one);
    let extra = list.len().saturating_sub(KEPT);
    list.drain(..extra);
}

impl Mirror {
    /// A control wrote into the data model, or a dialog got its answer. The host does not say it back.
    pub fn typed(&mut self, input: &Request) {
        if let Request::Input {
            surface,
            pointer,
            value,
            ..
        } = input
            && let Some(Surface::A2ui { data_model, .. }) = self.surfaces.get_mut(surface)
        {
            set_pointer(data_model, pointer, value.clone());
        }
        if let Request::Answer { dialog, .. } = input {
            self.dialogs.retain(|d| d.id != *dialog);
        }
        if let Request::Picked { pick, .. } = input {
            self.picked(*pick);
        }
    }

    fn picked(&mut self, id: u64) {
        self.pick.take_if(|p| p.id == id);
    }

    /// A space that draws without an end empties its surfaces here, as it does in the interface.
    fn hold(&mut self, event: &Event) {
        if !matches!(event, Event::A2ui { .. } | Event::Canvas { .. }) {
            return;
        }
        self.fed += size(event);
        if self.fed > limits::HELD_BYTES {
            self.fed = size(&self.surfaces);
            if self.fed > limits::HELD_BYTES {
                self.surfaces.clear();
                self.fed = 0;
            }
        }
    }

    pub fn apply(&mut self, event: &Event) {
        self.hold(event);
        match event {
            Event::A2ui {
                surface, envelope, ..
            } => {
                if let Some(created) = envelope.get("createSurface") {
                    let mut components = BTreeMap::new();
                    for c in created["components"].as_array().into_iter().flatten() {
                        if let Some(id) = c["id"].as_str() {
                            components.insert(id.to_string(), c.clone());
                        }
                    }
                    let catalog_id = created["catalogId"].as_str().map(str::to_string);
                    self.surfaces.insert(
                        surface.clone(),
                        Surface::A2ui {
                            catalog_id,
                            components,
                            data_model: created["dataModel"].clone(),
                        },
                    );
                } else if let Some(update) = envelope.get("updateComponents") {
                    if let Some(Surface::A2ui { components, .. }) = self.surfaces.get_mut(surface) {
                        for c in update["components"].as_array().into_iter().flatten() {
                            if let Some(id) = c["id"].as_str() {
                                components.insert(id.to_string(), c.clone());
                            }
                        }
                        for id in update["removed"].as_array().into_iter().flatten() {
                            components.remove(id.as_str().unwrap_or_default());
                        }
                    }
                } else if let Some(update) = envelope.get("updateDataModel") {
                    if let Some(Surface::A2ui { data_model, .. }) = self.surfaces.get_mut(surface) {
                        set_pointer(
                            data_model,
                            update["path"].as_str().unwrap_or("/"),
                            update["value"].clone(),
                        );
                    }
                } else if envelope.get("deleteSurface").is_some() {
                    self.surfaces.remove(surface);
                }
            }
            Event::Canvas { surface, ops, .. } => {
                let entry =
                    self.surfaces
                        .entry(surface.clone())
                        .or_insert_with(|| Surface::Canvas {
                            document: Doc::default(),
                            selection: Vec::new(),
                        });
                if let Surface::Canvas {
                    document,
                    selection,
                } = entry
                    && let Some(ids) = draw(document, ops)
                {
                    *selection = ids;
                }
            }
            Event::Html { surface, url, .. } => {
                self.surfaces
                    .insert(surface.clone(), Surface::Html { url: url.clone() });
            }
            Event::Nsh {
                surface,
                modules,
                data,
                ..
            } => {
                let view = modules.first().map(|m| m.name.clone()).unwrap_or_default();
                let (data, told) = (data.clone(), Vec::new());
                self.surfaces
                    .insert(surface.clone(), Surface::Nsh { view, data, told });
            }
            Event::NshTold { surface, told, .. } => {
                if let Some(Surface::Nsh { told: held, .. }) = self.surfaces.get_mut(surface) {
                    keep(held, told.clone());
                }
            }
            Event::SurfaceClosed { surface, .. } => {
                self.surfaces.remove(surface);
            }
            Event::Layout { layout, .. } => self.layout = layout.clone(),
            Event::Commands { commands, .. } => self.commands = commands.clone(),
            Event::Status { items, .. } => self.status = items.clone(),
            Event::Toast { text, .. } => self.toasts.push(text.clone()),
            Event::OpenFile { path, line, .. } => {
                let at = line.map(|n| format!(":{n}")).unwrap_or_default();
                keep(&mut self.files, format!("{path}{at}"));
            }
            Event::OpenLink { url, .. } => keep(&mut self.links, url.clone()),
            Event::Channel { channel, .. } => self.channel = channel.clone(),
            Event::Emitted { event, data, .. } => {
                let (event, data) = (event.clone(), data.clone());
                keep(&mut self.emitted, Emitted { event, data });
            }
            Event::Called { ok, value, .. } => {
                let (ok, value) = (*ok, value.clone());
                keep(&mut self.returned, Returned { ok, value });
            }
            Event::Console { line, .. } => self.console.push(line.clone()),
            Event::Ready { .. } => {
                self.ready = true;
                self.crashed = None;
            }
            Event::Crashed { reason, .. } => {
                self.crashed = Some(reason.clone());
                self.dialogs.clear();
                self.pick = None;
            }
            Event::Pick { pick, ask, .. } => {
                let mut ask = (**ask).clone();
                // An agent can read the mirror, and the offer names the accounts of the user.
                if let PickWhat::Setup { start } = &mut ask.what {
                    start.definitions.clear();
                    start.harnesses.clear();
                    start.first.account = None;
                }
                self.pick = Some(Picking { id: *pick, ask });
            }
            Event::PickOver { pick, .. } => self.picked(*pick),
            Event::Dialog { dialog, spec, .. } => {
                // The upper half is the runtime that asks. The questions of an older one are gone.
                self.dialogs.retain(|d| d.id >> 32 == dialog >> 32);
                self.dialogs.push(Asked {
                    id: *dialog,
                    spec: spec.clone(),
                });
            }
            _ => {}
        }
    }
}
