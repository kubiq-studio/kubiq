//! The Execution section's mutators. Every write is a message, and the answer is the host's
//! snapshot, broadcast after a change. A refusal leaves the editor open with the host's sentence.

use super::*;
use crate::state::exec::ExecEditor;
use kubiq_proto::exec::{Channel, EnvSource, ExecMessage};

impl AppState {
    /// The section asks on arrival, so a change made in another window shows up here.
    pub(crate) fn on_show_exec(&mut self, _cx: &mut Context<Self>) {
        self.bus.send(Message::Exec(ExecMessage::List));
    }

    pub(super) fn apply_exec(&mut self, message: ExecMessage, cx: &mut Context<Self>) {
        let state = &mut self.workbench.exec;
        match message {
            ExecMessage::Snapshot(snapshot) => {
                state.snapshot = Some(snapshot);
                if state.editor.as_ref().is_some_and(|editor| editor.saving) {
                    state.editor = None;
                    state.error = None;
                }
            }
            ExecMessage::Error { error } => {
                if let Some(editor) = state.editor.as_mut() {
                    editor.saving = false;
                }
                state.error = Some(error);
            }
            other => tracing::warn!("a window was sent a message only it may send: {other:?}"),
        }
        cx.notify();
    }

    pub fn dismiss_exec_error(&mut self, cx: &mut Context<Self>) {
        self.workbench.exec.error = None;
        cx.notify();
    }

    /// Open the editor on the instance named `name`, or on a new one.
    pub fn open_exec_editor(
        &mut self,
        name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let instance = name.and_then(|name| {
            self.workbench
                .exec
                .snapshot
                .as_ref()?
                .instances
                .iter()
                .find(|it| it.name == name)
                .cloned()
        });
        let editor = ExecEditor::open(instance.as_ref(), window, cx);
        let values = editor.values(cx);
        self.detail_begin(values);
        self.workbench.exec.error = None;
        self.workbench.exec.editor = Some(editor);
        cx.notify();
    }

    pub fn close_exec_editor(&mut self, cx: &mut Context<Self>) {
        self.workbench.exec.editor = None;
        self.workbench.exec.error = None;
        cx.notify();
    }

    /// The editor's current values, for the leave guard.
    pub fn exec_editor_values(&self, cx: &App) -> Vec<String> {
        self.workbench
            .exec
            .editor
            .as_ref()
            .map(|editor| editor.values(cx))
            .unwrap_or_default()
    }

    pub fn save_exec_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.workbench.exec.editor.as_mut() else {
            return;
        };
        let instance = editor.instance(cx);
        let replaces = editor.replaces.clone();
        editor.saving = true;
        self.workbench.exec.error = None;
        self.bus.send(Message::Exec(ExecMessage::SaveInstance {
            instance,
            replaces,
        }));
        cx.notify();
    }

    /// The editor's Delete, once confirmed.
    pub fn delete_exec_instance(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.workbench.exec.editor.as_mut() else {
            return;
        };
        let Some(name) = editor.replaces.clone() else {
            return;
        };
        editor.saving = true;
        self.workbench.settings.detail.confirm_delete = false;
        self.bus
            .send(Message::Exec(ExecMessage::DeleteInstance { name }));
        cx.notify();
    }

    pub fn set_exec_source(&mut self, source: EnvSource, cx: &mut Context<Self>) {
        if let Some(editor) = self.workbench.exec.editor.as_mut() {
            editor.source = source;
        }
        cx.notify();
    }

    pub fn exec_add_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.workbench.exec.editor.as_mut() {
            editor.add_var(window, cx);
        }
        cx.notify();
    }

    pub fn exec_remove_var(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(editor) = self.workbench.exec.editor.as_mut() {
            editor.remove_var(index);
        }
        cx.notify();
    }

    pub fn set_exec_binding(&mut self, channel: Channel, instance: String, cx: &mut Context<Self>) {
        self.workbench.exec.error = None;
        self.bus
            .send(Message::Exec(ExecMessage::SetBinding { channel, instance }));
        cx.notify();
    }
}
