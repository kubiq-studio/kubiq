//! The live widget models of one notebook's kernel, as the host reports them.

use std::collections::HashMap;

use kubiq_proto::notebook::{Output, WidgetChange};
use serde_json::{Map, Value};

/// One model: its properties, and what an `Output` widget holds.
#[derive(Debug, Default)]
pub struct Model {
    pub state: Map<String, Value>,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Default)]
pub struct Widgets {
    pub models: HashMap<String, Model>,
}

impl Widgets {
    pub fn clear(&mut self) {
        self.models.clear();
    }

    pub fn apply(&mut self, widget: String, change: WidgetChange) {
        let object = |text: &str| match serde_json::from_str(text) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        match change {
            WidgetChange::Open { state } => {
                let model = Model {
                    state: object(&state),
                    outputs: Vec::new(),
                };
                self.models.insert(widget, model);
            }
            WidgetChange::Update { state } => {
                if let Some(model) = self.models.get_mut(&widget) {
                    model.state.extend(object(&state));
                }
            }
            WidgetChange::Close => {
                self.models.remove(&widget);
            }
            WidgetChange::Outputs { outputs } => {
                if let Some(model) = self.models.get_mut(&widget) {
                    model.outputs = outputs;
                }
            }
        }
    }
}
