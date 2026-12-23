//! The edits of the preview: the title, the text, the labels and a new step.

use super::*;

use kubiq_proto::ids::BindingId;
use kubiq_proto::providers::{
    Action, ItemRef, ItemView, ItemWrite, NewItem, Owners, ProvidersRequest, Steps,
};

use crate::state::items::ItemsAsk;
use crate::state::items_edit::{Base, EditPart, Editing, TextStyle, Typed, editable};
use crate::state::providers::Ask;
use crate::state::settings::Status as Tone;

/// What a write of a custom field sent.
fn field_sent(key: &str, value: &str) -> String {
    format!("{key}\n{value}")
}

impl AppState {
    /// Put the title or the text of an item in its field.
    pub fn edit_item(
        &mut self,
        item: ItemRef,
        part: EditPart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(view), Some(inputs)) = (self.items.known.get(&item), &self.items.inputs) else {
            return;
        };
        let revision = view.item.revision.clone();
        let (was, style) = match part {
            EditPart::Title => {
                let (field, title) = (inputs.edit_title.clone(), view.item.title.clone());
                field.update(cx, |state, cx| {
                    state.set_value(title.clone(), window, cx);
                    state.focus(window, cx);
                });
                (title, TextStyle::Markdown)
            }
            EditPart::Body => {
                let was = view.item.body.clone();
                let Some((text, style)) = editable(&was, view.item.facts.format) else {
                    return;
                };
                inputs.edit_body.clone().update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                    state.focus(window, cx);
                });
                (was, style)
            }
        };
        self.items.editing = Some(Editing {
            item,
            part,
            was,
            style,
            revision,
            text: String::new(),
        });
        cx.notify();
    }

    pub fn stop_item_edit(&mut self, cx: &mut Context<Self>) {
        self.items.editing = None;
        cx.notify();
    }

    /// Send the edit. Its field stays until the provider took it, so a refusal keeps the text.
    /// `base` is what the preview showed at the click, and the edit replaces only that.
    pub fn save_item_edit(&mut self, base: Base, cx: &mut Context<Self>) {
        let (Some(held), Some(inputs)) = (&mut self.items.editing, &self.items.inputs) else {
            return;
        };
        held.revision = base.revision;
        let held = held.clone();
        let write = match held.part {
            EditPart::Title => {
                let title = inputs.edit_title.read(cx).value().trim().to_string();
                if title.is_empty() {
                    return;
                }
                (title != base.value).then_some(ItemWrite::Title(title))
            }
            EditPart::Body => {
                let typed = inputs.edit_body.read(cx).value().to_string();
                held.body(&typed, &base.value).map(ItemWrite::Body)
            }
        };
        match write {
            Some(write) => self.write_item(held.item, write, cx),
            None => self.stop_item_edit(cx),
        }
    }

    /// Send the custom field that is edited. Its editor stays until the provider took the value.
    pub fn save_item_field(&mut self, cx: &mut Context<Self>) {
        let (Some((at, key)), Some(inputs)) = (self.items.field.clone(), &self.items.inputs) else {
            return;
        };
        let value = inputs.value.read(cx).value().trim().to_string();
        self.write_item(at, ItemWrite::Field { key, value }, cx);
    }

    // ── what is typed ───────────────────────────────────────────────

    /// The text of the field of an edit.
    fn edit_text(&self, part: EditPart, cx: &App) -> String {
        let Some(inputs) = &self.items.inputs else {
            return String::new();
        };
        match part {
            EditPart::Title => inputs.edit_title.read(cx).value().to_string(),
            EditPart::Body => inputs.edit_body.read(cx).value().to_string(),
        }
    }

    /// Keep what is typed under the item on screen, for when it comes back.
    pub(super) fn keep_typed(&mut self, cx: &App) {
        // Fields that wait for their text have the one of another item.
        if self.items.refill {
            return;
        }
        let (Some(at), Some(inputs)) = (self.items.picked.clone(), &self.items.inputs) else {
            return;
        };
        let typed = Typed {
            comment: inputs.comment.read(cx).value().to_string(),
            step: inputs.step.read(cx).value().to_string(),
            edit: self.items.editing.clone().map(|held| Editing {
                text: self.edit_text(held.part, cx),
                ..held
            }),
        };
        if typed == Typed::default() {
            self.items.typed.remove(&at);
        } else {
            self.items.typed.insert(at, typed);
        }
    }

    /// Put the texts of the item on screen in the fields. A field that has its text already keeps
    /// its cursor.
    pub(super) fn refill_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inputs) = &self.items.inputs else {
            return;
        };
        if std::mem::take(&mut self.items.clear_search) {
            let search = inputs.search.clone();
            search.update(cx, |state, cx| state.set_value("", window, cx));
        }
        if !std::mem::take(&mut self.items.refill) {
            return;
        }
        let picked = self.items.picked.as_ref();
        let typed = picked
            .and_then(|at| self.items.typed.get(at))
            .cloned()
            .unwrap_or_default();
        let (comment, step) = (inputs.comment.clone(), inputs.step.clone());
        let (title, body) = (inputs.edit_title.clone(), inputs.edit_body.clone());
        if *comment.read(cx).value() != *typed.comment {
            comment.update(cx, |state, cx| state.set_value(typed.comment, window, cx));
        }
        if *step.read(cx).value() != *typed.step {
            step.update(cx, |state, cx| state.set_value(typed.step, window, cx));
        }
        match typed.edit {
            Some(edit) if edit.part == EditPart::Title => {
                if *title.read(cx).value() != *edit.text {
                    title.update(cx, |state, cx| state.set_value(edit.text, window, cx));
                }
            }
            Some(edit) if *body.read(cx).value() != *edit.text => {
                body.update(cx, |state, cx| state.set_value(edit.text, window, cx));
            }
            _ => {}
        }
    }

    /// Remember the text of a write, to know at its answer what was typed after it.
    pub(super) fn note_sent(&mut self, at: &ItemRef, write: &ItemWrite, cx: &App) {
        let text = match write {
            ItemWrite::Comment(text) => text.clone(),
            ItemWrite::CreateStep { title } => title.clone(),
            ItemWrite::Title(_) => self.edit_text(EditPart::Title, cx),
            ItemWrite::Body(_) => self.edit_text(EditPart::Body, cx),
            ItemWrite::Field { key, value } => field_sent(key, value),
            _ => return,
        };
        self.items.unsure.remove(&(at.clone(), write.action()));
        self.items.sent.insert((at.clone(), write.action()), text);
    }

    /// A write arrived. Its text leaves the field only now, so a refusal keeps it.
    pub(super) fn wrote(&mut self, at: &ItemRef, action: Action, cx: &mut Context<Self>) {
        let Some(sent) = self.items.sent.remove(&(at.clone(), action)) else {
            return;
        };
        if action == Action::Field {
            // Another field, or another text, can be in the editor by now.
            let open = self.items.field.as_ref().filter(|(held, _)| held == at);
            if let (Some((_, key)), Some(inputs)) = (open, &self.items.inputs)
                && field_sent(key, inputs.value.read(cx).value().trim()) == sent
            {
                self.items.field = None;
                self.close_menu(cx);
            }
            return;
        }
        let shown = self.items.picked.as_ref() == Some(at);
        if shown {
            self.keep_typed(cx);
        }
        let Some(now) = self.items.known.get(at).map(|view| view.item.clone()) else {
            return;
        };
        if let Some(typed) = self.items.typed.get_mut(at) {
            let text = match action {
                Action::Title => &now.title,
                _ => &now.body,
            };
            typed.arrived(action, &sent, text, &now.revision);
            if shown {
                self.items.editing = typed.edit.clone();
                self.items.refill = true;
            }
        }
        cx.notify();
    }

    /// Put a label on the item, or take it off.
    pub fn toggle_label(&mut self, at: ItemRef, label: &str, cx: &mut Context<Self>) {
        let Some(view) = self.items.known.get(&at) else {
            return;
        };
        let mut labels = view.item.labels.clone();
        match labels.iter().position(|held| held == label) {
            Some(held) => {
                labels.remove(held);
            }
            None => labels.push(label.to_string()),
        }
        self.write_item(at, ItemWrite::Labels(labels), cx);
    }

    // ── steps ───────────────────────────────────────────────────────

    pub(super) fn steps_are_items(&self, provider: BindingId) -> bool {
        self.binding(provider)
            .and_then(|held| self.providers.info(held))
            .is_some_and(|info| info.traits.steps == Steps::Items)
    }

    pub fn add_step(&mut self, at: ItemRef, cx: &mut Context<Self>) {
        let title = self
            .items
            .inputs
            .as_ref()
            .map(|inputs| inputs.step.read(cx).value().trim().to_string())
            .unwrap_or_default();
        if !title.is_empty() && !self.item_saving(&at) {
            self.write_item(at, ItemWrite::CreateStep { title }, cx);
        }
    }

    /// A step that is an item of its own: a new item below this one.
    pub(super) fn create_step(&mut self, at: ItemRef, title: String, confirmed: Option<Owners>) {
        let new = NewItem {
            title,
            parent: Some(at.item.clone()),
            ..NewItem::default()
        };
        let provider = at.provider;
        self.ask_providers(Ask::Items(ItemsAsk::CreateStep(at)), |ask| {
            ProvidersRequest::Create {
                ask,
                provider,
                new: Box::new(new),
                confirmed: confirmed.is_some(),
                owners: confirmed,
            }
        });
    }

    /// The step is at the provider. The preview stays on its parent, which is read again.
    pub(super) fn step_created(&mut self, at: ItemRef, view: ItemView, cx: &mut Context<Self>) {
        let key = self.item_key(&view);
        let label = self.provider_label(at.provider);
        self.items.learn(view);
        self.toast(Tone::Ok, &format!("{key} created in {label}"), cx);
        self.wrote(&at, Action::CreateStep, cx);
        self.ask_item(at);
        cx.notify();
    }
}
