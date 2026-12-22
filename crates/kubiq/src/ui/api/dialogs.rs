//! The API mode's one question at a time: a new origin for a secret, a protected environment, a
//! name, a delete.

use gpui::{AnyElement, Context, Window};

use crate::app::AppState;
use crate::state::api::{ApiDialog, NameFor};
use crate::ui::handler;
use crate::ui::kit::{confirm_modal, prompt_modal};
use kubiq_proto::api::{CollectionPlace, NewItem};

/// The open dialog of the shown project.
pub fn render(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let dialog = app.api(cx)?.dialog.as_ref()?;
    let view = cx.entity();
    let yes = handler(&view, |this, _, cx| this.confirm_api_dialog(cx));
    let no = handler(&view, |this, _, cx| this.close_api_dialog(cx));
    let ask = |title: &str, message: &str, label: &str, danger: bool| {
        (
            title.to_string(),
            message.to_string(),
            label.to_string(),
            danger,
        )
    };
    let (title, message, label, danger) = match dialog {
        ApiDialog::Origin {
            origin, secrets, ..
        } => ask(
            "Send a secret to a new server",
            &format!(
                "Send {} to {origin}?\n\nKubiq remembers a yes for this environment.",
                secrets.join(", ")
            ),
            "Allow and send",
            false,
        ),
        ApiDialog::Protected {
            spec, method, url, ..
        } => ask(
            "Send to a protected environment",
            &format!(
                "Send {method} to {url}?\n\nThe environment {} is protected, and {method} can \
                 change data.",
                spec.environment.as_deref().unwrap_or("")
            ),
            "Send",
            true,
        ),
        ApiDialog::Delete {
            file,
            label,
            folder,
        } => {
            let internal = app
                .api(cx)
                .and_then(|api| api.source(file.source))
                .is_some_and(|source| source.collection == CollectionPlace::Internal);
            let what = match folder {
                true => format!("The folder {} and every file in it", file.path),
                false => format!("The file {}", file.path),
            };
            ask(
                if *folder {
                    "Delete a folder"
                } else {
                    "Delete a file"
                },
                &match internal {
                    true => {
                        format!("Delete {label}? {what} will be deleted. You cannot get it back.")
                    }
                    false => format!("Delete {label}? {what} will go to the trash."),
                },
                "Delete",
                true,
            )
        }
        ApiDialog::RemoveExample { name, .. } => ask(
            "Remove an example",
            &format!(
                "Remove {name}? Its request and its saved response leave the text. The file \
                 changes when you save."
            ),
            "Remove",
            true,
        ),
        ApiDialog::Name { what, input } => {
            let (title, note, confirm) = match what {
                NameFor::New { item, .. } => (
                    match item {
                        NewItem::Request => "New request",
                        NewItem::Folder => "New folder",
                        NewItem::Environment => "New environment",
                    },
                    None,
                    "Create",
                ),
                NameFor::Rename { .. } => ("Rename", None, "Rename"),
                NameFor::RenameExample { .. } => ("Rename the example", None, "Rename"),
                NameFor::SaveExample { .. } => (
                    "Save as example",
                    Some(
                        "The response is written to the file as shown. If it holds a token or \
                         personal data, the file then holds it too.",
                    ),
                    "Save as example",
                ),
            };
            let ready = !input.read(cx).value().trim().is_empty();
            return Some(prompt_modal(
                "api-name", title, note, "Name", input, confirm, ready, yes, no, window, cx,
            ));
        }
    };
    Some(confirm_modal(
        "api-confirm",
        &title,
        &message,
        &label,
        danger,
        yes,
        no,
        window,
    ))
}
