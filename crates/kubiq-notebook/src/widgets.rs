//! The live widget models (`ipywidgets`) of one kernel: what its `comm_open`, `comm_msg` and
//! `comm_close` messages made, and the outputs that an `Output` widget captured. Pure: the host
//! feeds it messages and sends what [`Widgets::take_changes`] returns.
//!
//! **A model is a JSON object, kept as it came.** Binary buffers (an image's bytes, an array) are
//! dropped, and a property that held one is absent. A state above [`MAX_STATE`] is refused.
//!
//! **Changes are batched.** Between two [`Widgets::take_changes`] the updates of one model merge, so
//! a progress bar costs one change per batch and not one per step.
//!
//! **An `Output` widget claims outputs by their parent.** While its `msg_id` is set, each output
//! whose parent request has that id is the widget's and not the cell's, also when no cell runs. The
//! widget that claimed last wins, as nested `with out:` blocks expect.

use std::collections::HashMap;

use crate::json::{self, Json, Style};
use crate::nbformat::{Output, StoredOutput, output_from_message, push_output};
use crate::wire::JupyterMessage;

/// The comm target of a widget model. No other target is served.
pub const TARGET: &str = "jupyter.widget";
/// The most one model's state may hold, as JSON text.
pub const MAX_STATE: usize = 1 << 20;
/// The most all the models of a kernel may hold.
pub const MAX_TOTAL: usize = 64 << 20;
/// The most models a kernel may have.
pub const MAX_MODELS: usize = 20_000;

fn text(value: &Json) -> String {
    json::write(
        value,
        Style {
            indent: None,
            trailing_newline: false,
        },
    )
}

#[derive(Debug)]
struct Model {
    state: Json,
    /// The state's text length, kept as it changes.
    size: usize,
    /// Of an `Output` widget.
    outputs: Option<Vec<StoredOutput>>,
    /// `clear_output(wait=True)`: the next output replaces the others.
    clear_wait: bool,
    /// When it opened, for [`Widgets::open`]'s order.
    seq: u64,
}

/// What happened to one model since the last [`Widgets::take_changes`].
#[derive(Debug, Default)]
struct Pending {
    open: bool,
    update: Vec<String>,
    outputs: bool,
    close: bool,
}

/// One change to report. A state is a JSON object as text.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Open { state: String },
    Update { state: String },
    Close,
    Outputs { outputs: Vec<Output> },
}

#[derive(Debug, Default)]
pub struct Widgets {
    models: HashMap<String, Model>,
    total: usize,
    seq: u64,
    /// The `Output` widgets that claim outputs now: (widget, parent `msg_id`), the latest last.
    captures: Vec<(String, String)>,
    pending: Vec<(String, Pending)>,
    /// How many models and updates were refused for their size, for the host's log.
    pub refused: usize,
}

impl Widgets {
    /// Take one message from iopub. `true`: it was a widget's, and no cell gets it. `session` is
    /// this client's own: the echo of its own update is known already.
    pub fn message(&mut self, msg: &JupyterMessage, session: &str) -> bool {
        let kind = msg.msg_type();
        match kind {
            "comm_open" | "comm_msg" | "comm_close" => {
                self.comm(kind, msg, session);
                true
            }
            "stream" | "display_data" | "execute_result" | "error" | "clear_output" => {
                let parent = msg.parent_id();
                let Some(widget) = (self.captures.iter().rev())
                    .find(|(_, id)| id == parent)
                    .map(|(widget, _)| widget.clone())
                else {
                    return false;
                };
                self.capture(&widget, kind, &msg.content);
                true
            }
            _ => false,
        }
    }

    fn comm(&mut self, kind: &str, msg: &JupyterMessage, session: &str) {
        let content = &msg.content;
        let Some(id) = content.get("comm_id").and_then(Json::as_str) else {
            return;
        };
        let data = content.get("data");
        let state = data.and_then(|d| d.get("state"));
        match kind {
            "comm_open" => {
                if content.get("target_name").and_then(Json::as_str) == Some(TARGET)
                    && let Some(state @ Json::Obj(_)) = state
                {
                    self.opened(id, state.clone());
                }
            }
            "comm_close" => self.closed(id),
            _ => {
                let method = data.and_then(|d| d.get("method")).and_then(Json::as_str);
                let own = method == Some("echo_update")
                    && msg.parent_header.get("session").and_then(Json::as_str) == Some(session);
                if matches!(method, Some("update" | "echo_update"))
                    && !own
                    && let Some(Json::Obj(state)) = state
                    && self.contains(id)
                    && self.update(id, state.clone()).is_err()
                {
                    self.refused += 1;
                }
            }
        }
    }

    fn pend(&mut self, id: &str) -> &mut Pending {
        let at = match self.pending.iter().position(|(w, _)| w == id) {
            Some(at) => at,
            None => {
                self.pending.push((id.to_string(), Pending::default()));
                self.pending.len() - 1
            }
        };
        &mut self.pending[at].1
    }

    fn opened(&mut self, id: &str, mut state: Json) {
        self.forget(id);
        let output = state.get("_model_name").and_then(Json::as_str) == Some("OutputModel");
        let outputs = output.then(|| stored(state.get("outputs")));
        if output {
            state.remove("outputs");
        }
        let size = text(&state).len();
        if size > MAX_STATE || self.total + size > MAX_TOTAL || self.models.len() >= MAX_MODELS {
            self.refused += 1;
            return;
        }
        self.claim(id, &state);
        self.seq += 1;
        self.total += size;
        self.models.insert(
            id.to_string(),
            Model {
                state,
                size,
                outputs,
                clear_wait: false,
                seq: self.seq,
            },
        );
        *self.pend(id) = Pending {
            open: true,
            outputs: output,
            ..Pending::default()
        };
    }

    fn closed(&mut self, id: &str) {
        if !self.forget(id) {
            return;
        }
        if self.pend(id).open {
            self.pending.retain(|(w, _)| w != id);
        } else {
            *self.pend(id) = Pending {
                close: true,
                ..Pending::default()
            };
        }
    }

    fn forget(&mut self, id: &str) -> bool {
        self.captures.retain(|(w, _)| w != id);
        let model = self.models.remove(id);
        if let Some(model) = &model {
            self.total -= model.size;
        }
        model.is_some()
    }

    /// An `Output` widget's `msg_id`, when `state` names it: what it claims from now on.
    fn claim(&mut self, id: &str, state: &Json) {
        let model = self.models.get(id).map_or(state, |m| &m.state);
        if model.get("_model_name").and_then(Json::as_str) == Some("OutputModel")
            && let Some(parent) = state.get("msg_id").and_then(Json::as_str)
        {
            self.captures.retain(|(w, _)| w != id);
            if !parent.is_empty() {
                self.captures.push((id.to_string(), parent.to_string()));
            }
        }
    }

    /// Set properties of a model: the kernel changed them, or a person moved a control. An error
    /// says why nothing changed.
    pub fn update(&mut self, id: &str, props: Vec<(String, Json)>) -> Result<(), String> {
        let model = self
            .models
            .get_mut(id)
            .ok_or("the widget is not in the kernel any more")?;
        let mut props = Json::Obj(props);
        let mut outputs = None;
        if model.outputs.is_some() {
            outputs = props.get("outputs").map(|o| stored(Some(o)));
            props.remove("outputs");
        }
        let Json::Obj(pairs) = &props else {
            return Ok(());
        };
        let moved: Vec<&(String, Json)> = pairs
            .iter()
            .filter(|(k, v)| model.state.get(k) != Some(v))
            .collect();
        let len = |v: &Json| text(v).len();
        let (mut grow, mut shrink) = (0, 0);
        for (key, value) in &moved {
            grow += len(value);
            match model.state.get(key) {
                Some(old) => shrink += len(old),
                None => grow += key.len() + 4,
            }
        }
        let size = (model.size + grow).saturating_sub(shrink);
        let total = self.total + size - model.size;
        if size > MAX_STATE || total > MAX_TOTAL {
            return Err("the state of the widget is too large".into());
        }
        self.total = total;
        model.size = size;
        let keys: Vec<String> = moved.iter().map(|(k, _)| k.clone()).collect();
        for (key, value) in moved {
            model.state.set(key, value.clone());
        }
        if let Some(outputs) = &outputs {
            model.outputs = Some(outputs.clone());
            model.clear_wait = false;
        }
        self.claim(id, &props);
        if outputs.is_some() {
            self.pend(id).outputs = true;
        }
        if !keys.is_empty() {
            let pending = self.pend(id);
            for key in keys {
                if !pending.update.contains(&key) {
                    pending.update.push(key);
                }
            }
        }
        Ok(())
    }

    fn capture(&mut self, id: &str, kind: &str, content: &Json) {
        let Some(model) = self.models.get_mut(id) else {
            return;
        };
        let outputs = model.outputs.get_or_insert_default();
        if kind == "clear_output" {
            model.clear_wait = content.get("wait") == Some(&Json::Bool(true));
            if model.clear_wait {
                return;
            }
            outputs.clear();
        } else {
            let Some(out) = output_from_message(kind, content) else {
                return;
            };
            if std::mem::take(&mut model.clear_wait) {
                outputs.clear();
            }
            push_output(outputs, out);
        }
        self.pend(id).outputs = true;
    }

    /// `update_display_data`, for the displays that `Output` widgets hold.
    pub fn update_display(&mut self, display_id: &str, output: &StoredOutput) {
        let mut touched = Vec::new();
        for (id, model) in &mut self.models {
            for slot in model.outputs.iter_mut().flatten() {
                if slot.display_id.as_deref() == Some(display_id) {
                    slot.raw = output.raw.clone();
                    touched.push(id.clone());
                }
            }
        }
        for id in touched {
            self.pend(&id).outputs = true;
        }
    }

    pub fn contains(&self, id: &str) -> bool {
        self.models.contains_key(id)
    }

    fn outputs(&self, id: &str) -> Option<Change> {
        let outputs = self.models.get(id)?.outputs.as_ref()?;
        Some(Change::Outputs {
            outputs: outputs.iter().map(StoredOutput::view).collect(),
        })
    }

    /// What changed since the last call, per model: first what opened, then the rest.
    pub fn take_changes(&mut self) -> Vec<(String, Change)> {
        let pending = std::mem::take(&mut self.pending);
        let mut opens = Vec::new();
        let mut rest = Vec::new();
        for (id, pending) in pending {
            if pending.close {
                rest.push((id, Change::Close));
                continue;
            }
            let Some(model) = self.models.get(&id) else {
                continue;
            };
            if pending.open {
                let state = text(&model.state);
                opens.push((id.clone(), Change::Open { state }));
            } else if !pending.update.is_empty() {
                let pairs = pending.update.into_iter();
                let state = Json::Obj(
                    pairs
                        .filter_map(|k| Some((k.clone(), model.state.get(&k)?.clone())))
                        .collect(),
                );
                let state = text(&state);
                rest.push((id.clone(), Change::Update { state }));
            }
            if pending.outputs
                && let Some(outputs) = self.outputs(&id)
            {
                rest.push((id, outputs));
            }
        }
        opens.extend(rest);
        opens
    }

    /// Every live model, in the order they opened: what a window that opens later needs.
    pub fn open(&self) -> Vec<(String, Change)> {
        let mut models: Vec<(&String, &Model)> = self.models.iter().collect();
        models.sort_by_key(|(_, model)| model.seq);
        let mut out = Vec::new();
        for (id, model) in models {
            let state = text(&model.state);
            out.push((id.clone(), Change::Open { state }));
            out.extend(self.outputs(id).map(|outputs| (id.clone(), outputs)));
        }
        out
    }
}

/// The `outputs` property of an `Output` widget.
fn stored(outputs: Option<&Json>) -> Vec<StoredOutput> {
    outputs
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .cloned()
        .map(StoredOutput::new)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(kind: &str, content: &str, parent: &str, session: &str) -> JupyterMessage {
        let mut m = JupyterMessage::new(kind, json::parse(content).unwrap(), "k", "kernel", "");
        m.parent_header = Json::Obj(vec![
            ("msg_id".into(), Json::str(parent)),
            ("session".into(), Json::str(session)),
        ]);
        m
    }

    fn feed(w: &mut Widgets, kind: &str, content: &str, parent: &str) -> bool {
        w.message(&msg(kind, content, parent, "s"), "s")
    }

    fn open(w: &mut Widgets, id: &str, state: &str) {
        let content = format!(
            r#"{{"comm_id":"{id}","target_name":"jupyter.widget","data":{{"state":{state},"buffer_paths":[]}}}}"#
        );
        assert!(feed(w, "comm_open", &content, "p"));
    }

    fn set(w: &mut Widgets, id: &str, method: &str, state: &str, session: &str) {
        let content =
            format!(r#"{{"comm_id":"{id}","data":{{"method":"{method}","state":{state}}}}}"#);
        assert!(w.message(&msg("comm_msg", &content, "p", session), "s"));
    }

    fn update(state: &str) -> Change {
        Change::Update {
            state: state.into(),
        }
    }

    #[test]
    fn updates_merge_into_one_change_and_a_later_window_gets_the_whole_state() {
        let mut w = Widgets::default();
        open(&mut w, "a", r#"{"value":0,"max":9}"#);
        for n in 1..=5 {
            set(&mut w, "a", "update", &format!(r#"{{"value":{n}}}"#), "s");
        }
        let whole = Change::Open {
            state: r#"{"value":5,"max":9}"#.into(),
        };
        assert_eq!(w.take_changes(), vec![("a".into(), whole.clone())]);
        for n in 6..=8 {
            set(&mut w, "a", "update", &format!(r#"{{"value":{n}}}"#), "s");
        }
        assert_eq!(
            w.take_changes(),
            vec![("a".into(), update(r#"{"value":8}"#))]
        );
        assert!(w.take_changes().is_empty());
        set(&mut w, "a", "update", r#"{"value":5}"#, "s");
        w.take_changes();
        assert_eq!(w.open(), vec![("a".into(), whole)]);
        feed(&mut w, "comm_close", r#"{"comm_id":"a","data":{}}"#, "p");
        assert_eq!(w.take_changes(), vec![("a".into(), Change::Close)]);
        assert!(w.open().is_empty());
    }

    #[test]
    fn the_echo_of_this_client_is_known_and_of_another_is_not() {
        let mut w = Widgets::default();
        open(&mut w, "a", r#"{"value":7}"#);
        w.take_changes();
        set(&mut w, "a", "echo_update", r#"{"value":5}"#, "s");
        assert!(w.take_changes().is_empty());
        set(&mut w, "a", "echo_update", r#"{"value":5}"#, "other");
        assert_eq!(w.take_changes().len(), 1);
    }

    #[test]
    fn other_targets_and_absurd_sizes_are_refused() {
        let mut w = Widgets::default();
        let other = r#"{"comm_id":"x","target_name":"matplotlib","data":{"state":{}}}"#;
        feed(&mut w, "comm_open", other, "p");
        let big = format!(r#"{{"value":"{}"}}"#, "x".repeat(MAX_STATE));
        open(&mut w, "big", &big);
        open(&mut w, "a", r#"{"value":1}"#);
        set(&mut w, "a", "update", &big, "s");
        assert!(w.update("a", vec![("v".into(), Json::str("y"))]).is_ok());
        let state = r#"{"v":"y","value":1}"#.to_string();
        assert_eq!(w.take_changes(), vec![("a".into(), Change::Open { state })]);
        assert!(w.update("gone", Vec::new()).is_err());
        assert_eq!(w.refused, 2);
        assert_eq!(w.total, text(&w.models["a"].state).len());
    }

    #[test]
    fn an_output_widget_claims_the_outputs_of_its_parent() {
        let mut w = Widgets::default();
        let stream = |t: &str| format!(r#"{{"name":"stdout","text":"{t}"}}"#);
        let texts = |w: &mut Widgets, id: &str| -> Vec<String> {
            let changes = w.take_changes();
            let outputs = changes.into_iter().rev().find_map(|(w, c)| match c {
                Change::Outputs { outputs } if w == id => Some(outputs),
                _ => None,
            });
            let outputs = outputs.expect("its outputs changed").into_iter();
            outputs
                .map(|o| match o {
                    Output::Stream { text, .. } => text,
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        open(
            &mut w,
            "o",
            r#"{"_model_name":"OutputModel","msg_id":"","outputs":[]}"#,
        );
        open(
            &mut w,
            "in",
            r#"{"_model_name":"OutputModel","msg_id":"","outputs":[]}"#,
        );
        assert!(!feed(&mut w, "stream", &stream("cell"), "run"));
        set(&mut w, "o", "update", r#"{"msg_id":"run"}"#, "s");
        assert!(feed(&mut w, "stream", &stream("a"), "run"));
        assert!(!feed(&mut w, "stream", &stream("x"), "another"));
        // A nested widget claims until it ends.
        set(&mut w, "in", "update", r#"{"msg_id":"run"}"#, "s");
        assert!(feed(&mut w, "stream", &stream("i"), "run"));
        set(&mut w, "in", "update", r#"{"msg_id":""}"#, "s");
        assert!(feed(&mut w, "stream", &stream("b"), "run"));
        assert_eq!(texts(&mut w, "o"), ["ab"]);
        // `clear_output(wait=True)` clears when the next output comes.
        assert!(feed(&mut w, "clear_output", r#"{"wait":true}"#, "run"));
        assert!(w.take_changes().is_empty());
        feed(&mut w, "stream", &stream("new"), "run");
        assert_eq!(texts(&mut w, "o"), ["new"]);
        assert!(feed(&mut w, "clear_output", r#"{"wait":false}"#, "run"));
        assert!(texts(&mut w, "o").is_empty());
        // `append_stdout` sets the whole list; the state text never holds it.
        set(
            &mut w,
            "o",
            "update",
            r#"{"msg_id":"","outputs":[{"output_type":"stream","name":"stdout","text":"set"}]}"#,
            "s",
        );
        assert_eq!(texts(&mut w, "o"), ["set"]);
        assert!(!feed(&mut w, "stream", &stream("late"), "run"));
        let Change::Open { state } = &w.open()[0].1 else {
            panic!()
        };
        assert!(!state.contains("outputs"));
        assert_eq!(w.open().len(), 4, "each model and its outputs");
    }
}
