//! The Execution settings' state: the host's snapshot of execution models, and the instance
//! editor. The host resolves everything; this only draws and edits what it lists.

use std::collections::BTreeMap;

use gpui::{App, AppContext as _, Entity, Window};
use gpui_component::input::InputState;
use kubiq_proto::exec::{EnvSource, ExecInstance, ExecSnapshot, USER_KIND};

use crate::state::policy::EnvRow;

#[derive(Default)]
pub struct ExecState {
    /// The host's last answer. `None` until it answers.
    pub snapshot: Option<ExecSnapshot>,
    /// The drill-in editor, while one is open.
    pub editor: Option<ExecEditor>,
    /// The host's last refusal, shown as the section's banner.
    pub error: Option<String>,
}

/// One instance being added or changed.
pub struct ExecEditor {
    /// The name it was opened under. `None` for a new instance.
    pub replaces: Option<String>,
    pub kind: String,
    pub name: Entity<InputState>,
    pub source: EnvSource,
    pub vars: Vec<EnvRow>,
    /// Save was sent: the editor closes when the host's snapshot arrives.
    pub saving: bool,
}

impl ExecEditor {
    /// The editor over `instance`, or over a new `user` instance.
    pub fn open(instance: Option<&ExecInstance>, window: &mut Window, cx: &mut App) -> Self {
        let line = |text: &str, hint: &str, window: &mut Window, cx: &mut App| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint.to_string()));
            input.update(cx, |state, cx| {
                state.set_value(text.to_string(), window, cx)
            });
            input
        };
        let name = line(
            instance.map(|it| it.name.as_str()).unwrap_or(""),
            "user, login shell",
            window,
            cx,
        );
        let vars = instance
            .map(|it| {
                it.vars
                    .iter()
                    .map(|(key, value)| EnvRow {
                        key: line(key, "NAME", window, cx),
                        value: line(value, "value", window, cx),
                    })
                    .collect()
            })
            .unwrap_or_default();
        ExecEditor {
            replaces: instance.map(|it| it.name.clone()),
            kind: instance
                .map(|it| it.kind.clone())
                .unwrap_or_else(|| USER_KIND.to_string()),
            name,
            source: instance.map(|it| it.source).unwrap_or_default(),
            vars,
            saving: false,
        }
    }

    pub fn is_default(&self) -> bool {
        self.replaces.as_deref() == Some(kubiq_proto::exec::DEFAULT_INSTANCE)
    }

    pub fn add_var(&mut self, window: &mut Window, cx: &mut App) {
        self.vars.push(EnvRow {
            key: cx.new(|cx| InputState::new(window, cx).placeholder("NAME")),
            value: cx.new(|cx| InputState::new(window, cx).placeholder("value")),
        });
    }

    pub fn remove_var(&mut self, index: usize) {
        if index < self.vars.len() {
            self.vars.remove(index);
        }
    }

    /// The instance the form describes. A row with no name is left out.
    pub fn instance(&self, cx: &App) -> ExecInstance {
        let vars: BTreeMap<String, String> = self
            .vars
            .iter()
            .map(|row| {
                (
                    row.key.read(cx).value().trim().to_string(),
                    row.value.read(cx).value().to_string(),
                )
            })
            .filter(|(key, _)| !key.is_empty())
            .collect();
        ExecInstance {
            name: self.name.read(cx).value().trim().to_string(),
            kind: self.kind.clone(),
            source: self.source,
            vars,
        }
    }

    /// The flattened values the leave guard compares.
    pub fn values(&self, cx: &App) -> Vec<String> {
        let mut values = vec![
            self.name.read(cx).value().to_string(),
            format!("{:?}", self.source),
        ];
        for row in &self.vars {
            values.push(row.key.read(cx).value().to_string());
            values.push(row.value.read(cx).value().to_string());
        }
        values
    }
}
