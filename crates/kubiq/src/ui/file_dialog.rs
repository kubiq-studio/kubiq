//! The questions a file gesture asks, and the two the window asks over them.
//!
//! Painted from the window's root rather than from the explorer, because one of them — the
//! untitled buffer's save-as — is the editor's and neither panel should have to know about the
//! other's. Which one is up is `WorkbenchState::file_dialog`, and what is typed into any of them
//! is the window's one `file_name` field.
//!
//! Most of them are kit calls. The hand-rolled bodies are the folder move's — a tick box that
//! stops it asking again for ten minutes — a followed web link's, whose tick box keeps the chosen
//! browser for an hour, and Rename's and
//! Remove's own tick box: whether to carry a path's related files
//! (`kubiq_proto::files::RelatedFile`, resolved host-side by `kubiq-host`'s `files::related`) along
//! with it. `prompt_modal` and `confirm_modal` have no room for a second control, so the two grow
//! the same body those primitives draw and add the row underneath it, in [`modal`] directly,
//! rather than a kit primitive gaining a control only these two ever use.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, Focusable, IntoElement, ParentElement, Styled, Window, div, px, relative,
};
use gpui_component::input::Input;
use kubiq_proto::files::RelatedFile;

use crate::app::AppState;
use crate::state::{FileDialog, UrlTarget};
use crate::theme;
use crate::ui::kit::{
    check_box, choice_pill, confirm_modal, field, ghost_button, label_block, modal, modal_note,
    primary_button, prompt_modal,
};

/// What the tick box both Rename and Remove grow under their own body says — one file's own
/// label, or a count once there is more than one. `verb` is what each question does to it:
/// "rename" or "delete"/"trash".
fn carry_related_label(verb: &str, related: &[RelatedFile]) -> String {
    match related {
        [one] => format!("Also {verb} {} ({})", one.rel_path, one.label),
        many => format!("Also {verb} {} related files", many.len()),
    }
}

pub fn render(app: &AppState, window: &mut Window, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let typed = app.file_name.read(cx).value().trim().to_string();

    match app.workbench.file_dialog.clone() {
        None => div().into_any_element(),
        Some(FileDialog::New { parent, dir, ext }) => {
            let where_ = match parent.is_empty() {
                true => "/ (project root)".to_string(),
                false => parent,
            };
            let title = match (dir, ext.as_deref()) {
                (_, Some("excalidraw")) => "New Excalidraw",
                (_, Some("drawio")) => "New draw.io",
                (_, Some(_)) => "New file",
                (true, None) => "New folder",
                (false, None) => "New file",
            };
            prompt_modal(
                "app-file-new",
                title,
                Some(&format!("Parent folder: {where_}")),
                "Name",
                &app.file_name,
                "Create",
                !typed.is_empty(),
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
                cx,
            )
        }
        Some(FileDialog::Rename { path, related }) => {
            let leaf = leaf_of(&path).to_string();
            if related.is_empty() {
                // No answer yet, or the resolver found nothing — the plain question, exactly as
                // it always was.
                prompt_modal(
                    "app-file-rename",
                    "Rename",
                    Some("Anything open on it follows the new name."),
                    "Name",
                    &app.file_name,
                    "Rename",
                    !typed.is_empty() && typed != leaf,
                    crate::ui::handler(&view, |this, window, cx| {
                        this.confirm_file_dialog(window, cx)
                    }),
                    crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                    window,
                    cx,
                )
            } else {
                let focused = app.file_name.read(cx).focus_handle(cx).is_focused(window);
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .pt_3()
                    .child(modal_note("Anything open on it follows the new name."))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(label_block("Name", ""))
                            .child(
                                field(theme::border(), focused)
                                    .h(px(30.))
                                    .px_2()
                                    .child(Input::new(&app.file_name).appearance(false)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(check_box(
                                "app-file-carry-related",
                                app.workbench.carry_related,
                                cx.listener(|this, _, _, cx| this.toggle_carry_related(cx)),
                            ))
                            .child(
                                div()
                                    .w(relative(1.))
                                    .text_size(theme::font(
                                        theme::Family::Chrome,
                                        theme::Role::Body,
                                    ))
                                    .text_color(theme::text_muted())
                                    .child(carry_related_label("rename", &related)),
                            ),
                    )
                    .into_any_element();

                let confirm_enabled = !typed.is_empty() && typed != leaf;
                let confirm = primary_button(
                    "app-file-rename-confirm",
                    None,
                    "Rename",
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                );
                let footer = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ghost_button(
                        "app-file-rename-cancel",
                        None,
                        "Cancel",
                        cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                    ))
                    .child(if confirm_enabled {
                        confirm
                    } else {
                        confirm.opacity(0.5)
                    })
                    .into_any_element();

                modal(
                    "app-file-rename",
                    theme::accent(),
                    "Rename",
                    body,
                    footer,
                    crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                    window,
                )
            }
        }
        Some(FileDialog::RenameTab { .. }) => prompt_modal(
            "app-tab-rename",
            "Rename tab",
            None,
            "Name",
            &app.file_name,
            "Rename",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        Some(FileDialog::SaveAs { .. }) => prompt_modal(
            "app-file-save-as",
            "Save as",
            Some(
                "Where in the project this buffer is written. If a file is already there, you are asked before anything is written over.",
            ),
            "Path",
            &app.file_name,
            "Save",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        // The plan modal's Export, over it: a project-relative path to write the plan to,
        // explicit and one-shot, the way `SaveAs` above already asks the same question for an
        // untitled buffer.
        Some(FileDialog::ExportPlan { .. }) => prompt_modal(
            "app-plan-export",
            "Export plan",
            Some("Where in the project this plan is written, as plain markdown."),
            "Path",
            &app.file_name,
            "Export",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        // An agent's figure, on its way into the project as a file.
        Some(FileDialog::SaveFigure { .. }) => prompt_modal(
            "app-figure-save",
            "Save the figure to the project",
            Some("The path is relative to the project. A file that exists is not replaced."),
            "Path",
            &app.file_name,
            "Save",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        // The image Text tool's click, waiting on its string. Answered into the capture;
        // an empty string leaves the question up rather than annotating nothing.
        Some(FileDialog::ImageText { .. }) => prompt_modal(
            "app-file-image-text",
            "Add text",
            None,
            "Text",
            &app.file_name,
            "Add",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        // The knowledge base's four. The same three kit calls as the project's own, worded for a
        // tree whose paths are relative to a source rather than to the project.
        Some(FileDialog::KbNew { parent, dir, .. }) => {
            let where_ = match parent.is_empty() {
                true => "/ (source root)".to_string(),
                false => parent,
            };
            prompt_modal(
                "app-kb-new",
                match dir {
                    true => "New folder",
                    false => "New file",
                },
                Some(&format!("Parent folder: {where_}")),
                "Name",
                &app.file_name,
                "Create",
                !typed.is_empty(),
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
                cx,
            )
        }
        Some(FileDialog::KbRename { path, .. }) => {
            let leaf = leaf_of(&path).to_string();
            prompt_modal(
                "app-kb-rename",
                "Rename",
                Some("The name on disk, in the source this document belongs to."),
                "Name",
                &app.file_name,
                "Rename",
                !typed.is_empty() && typed != leaf,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
                cx,
            )
        }
        // A query store file or folder. A file's extension stays when the typed name has none.
        Some(FileDialog::QueryRename { path }) => {
            let leaf = leaf_of(&path).to_string();
            let folder = app.db(cx).is_some_and(|db| db.queries.is_folder(&path));
            prompt_modal(
                "app-query-rename",
                if folder {
                    "Rename folder"
                } else {
                    "Rename query"
                },
                Some(if folder {
                    "The folder name in the query store. The queries in it move with it."
                } else {
                    "The file name in the query store. The extension stays if you type none."
                }),
                "Name",
                &app.file_name,
                "Rename",
                typed != leaf && crate::state::db::queries::listed_name(&typed),
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
                cx,
            )
        }
        Some(FileDialog::QueryNewFolder { .. }) => prompt_modal(
            "app-query-new-folder",
            "New folder",
            Some("A folder in the query store."),
            "Name",
            &app.file_name,
            "Create",
            crate::state::db::queries::listed_name(&typed),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        // Renaming the source says so, because nothing on disk moves: the name is Kubiq's own label
        // for where the documents come from, which is why a read-only source can be renamed too.
        Some(FileDialog::KbRenameSource { .. }) => prompt_modal(
            "app-kb-rename-source",
            "Rename source",
            Some("What this source is called in Kubiq. Nothing on disk is renamed."),
            "Name",
            &app.file_name,
            "Rename",
            !typed.is_empty(),
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
            cx,
        ),
        Some(FileDialog::KbRemove { path, dir, .. }) => {
            let contents = match dir {
                true => " Everything inside it goes too.",
                false => "",
            };
            confirm_modal(
                "app-kb-remove",
                "Delete",
                &format!("{path}?{contents}"),
                "Delete permanently",
                true,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::Remove {
            path,
            dir,
            trash,
            related,
        }) => {
            let contents = match dir {
                true => " Everything inside it goes too.",
                false => "",
            };
            let title = if trash { "Move to Trash" } else { "Delete" };
            let confirm_label = if trash {
                "Move to Trash"
            } else {
                "Delete permanently"
            };
            if related.is_empty() {
                confirm_modal(
                    "app-file-remove",
                    title,
                    &format!("{path}?{contents}"),
                    confirm_label,
                    true,
                    crate::ui::handler(&view, |this, window, cx| {
                        this.confirm_file_dialog(window, cx)
                    }),
                    crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                    window,
                )
            } else {
                let verb = if trash { "trash" } else { "delete" };
                let body = div()
                    .pt_3()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(modal_note(&format!("{path}?{contents}")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(check_box(
                                "app-file-carry-related",
                                app.workbench.carry_related,
                                cx.listener(|this, _, _, cx| this.toggle_carry_related(cx)),
                            ))
                            .child(
                                div()
                                    .w(relative(1.))
                                    .text_size(theme::font(
                                        theme::Family::Chrome,
                                        theme::Role::Body,
                                    ))
                                    .text_color(theme::text_muted())
                                    .child(carry_related_label(verb, &related)),
                            ),
                    )
                    .into_any_element();
                let footer = div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(ghost_button(
                        "app-file-remove-cancel",
                        None,
                        "Cancel",
                        cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                    ))
                    .child(primary_button(
                        "app-file-remove-confirm",
                        None,
                        confirm_label,
                        cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                    ))
                    .into_any_element();
                modal(
                    "app-file-remove",
                    theme::danger(),
                    title,
                    body,
                    footer,
                    crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                    window,
                )
            }
        }
        Some(FileDialog::ReloadChanges { key }) => {
            let name = app
                .file(&key, cx)
                .map_or_else(|| key.clone(), |file| file.name.clone());
            confirm_modal(
                "app-file-reload",
                "Unsaved changes",
                &format!(
                    "{name} has changes that were never written. Reload it from disk and discard them?"
                ),
                "Reload",
                true,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::DiscardChanges { key }) => {
            let name = app.file(&key, cx).map_or_else(
                || match crate::state::api::file_from_key(&key) {
                    Some(file) => app
                        .api(cx)
                        .and_then(|api| api.tab(&key))
                        .map_or(file.path, |tab| tab.title()),
                    None => crate::state::db::db_tab_label(&key),
                },
                |file| file.name.clone(),
            );
            let pending = crate::state::db::db_table_from_key(&key).is_some()
                || crate::state::db::db_roles_from_key(&key).is_some()
                || crate::state::db::db_tablespaces_from_key(&key).is_some();
            let what = match pending {
                true => "pending changes that were never applied",
                false => "changes that were never written",
            };
            confirm_modal(
                "app-file-discard",
                "Unsaved changes",
                &format!("{name} has {what}. Close it anyway?"),
                "Discard",
                true,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        // A save that did not happen. Said, rather than left to a dot on the tab — and it says the
        // edits are still here, because the first thing the user wants to know is whether they
        // lost anything.
        Some(FileDialog::SaveFailed { key, reason }) => {
            let file = app.file(&key, cx);
            let name = file.map_or_else(|| key.clone(), |file| file.name.clone());
            // A tab with no buffer holds no edits to keep.
            let tail = if file.is_some_and(|file| file.buffer().is_none()) {
                "Close the tab and open the file again."
            } else {
                "Your edits are still in the tab."
            };
            confirm_modal(
                "app-file-save-failed",
                "Not saved",
                &format!("{name} was not written: {reason}. {tail}"),
                "OK",
                false,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::Failed { title, message }) => confirm_modal(
            "app-file-failed",
            &title,
            &message,
            "OK",
            false,
            crate::ui::handler(&view, |this, window, cx| {
                this.confirm_file_dialog(window, cx)
            }),
            crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
            window,
        ),
        // The one place Kubiq offers to write over a file. Danger-styled, like the delete: the
        // bytes that are there go, and only this click says so.
        Some(FileDialog::OverwriteFile { key }) => {
            let path = app
                .file(&key, cx)
                .map_or_else(|| key.clone(), |file| file.path.clone());
            confirm_modal(
                "app-file-overwrite",
                "File already exists",
                &format!("{path} already holds a file. Write over it?"),
                "Overwrite",
                true,
                crate::ui::handler(&view, |this, window, cx| {
                    this.confirm_file_dialog(window, cx)
                }),
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::CloseWindow { quitting }) => {
            let mut body =
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pt_3()
                    .child(modal_note(match quitting {
                        true => "Quitting takes all of this with it:",
                        false => "Closing this window takes all of it with it:",
                    }));
            for row in app.unsaved_summary(cx) {
                body = body.child(modal_note(&row));
            }
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-close-window-cancel",
                    None,
                    "Cancel",
                    cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                ))
                .child(primary_button(
                    "app-close-window-confirm",
                    None,
                    match quitting {
                        true => "Quit anyway",
                        false => "Close anyway",
                    },
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                ))
                .into_any_element();
            modal(
                "app-close-window",
                theme::danger(),
                match quitting {
                    true => "Quit Kubiq",
                    false => "Close window",
                },
                body.into_any_element(),
                footer,
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::RestartForUpdate) => {
            let mut body = div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_3()
                .child(modal_note("Restarting takes all of this with it:"));
            for row in app.unsaved_summary(cx) {
                body = body.child(modal_note(&row));
            }
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-restart-update-cancel",
                    None,
                    "Cancel",
                    cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                ))
                .child(primary_button(
                    "app-restart-update-confirm",
                    None,
                    "Restart anyway",
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                ))
                .into_any_element();
            modal(
                "app-restart-update",
                theme::danger(),
                "Restart and install",
                body.into_any_element(),
                footer,
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::PasteImage) => {
            let body = div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_3()
                .child(modal_note("The clipboard holds an image."))
                .into_any_element();
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-paste-image-text",
                    None,
                    "New text file",
                    cx.listener(|this, _, _, cx| this.decline_paste_image(cx)),
                ))
                .child(primary_button(
                    "app-paste-image-confirm",
                    None,
                    "Paste image",
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                ))
                .into_any_element();
            // Every dismissal but the primary row takes the text file — the outside click and
            // the header's close as well as Escape, which never reaches a modal of its own.
            modal(
                "app-paste-image",
                theme::accent(),
                "New file",
                body,
                footer,
                crate::ui::handler(&view, |this, _, cx| this.decline_paste_image(cx)),
                window,
            )
        }
        Some(FileDialog::CloseProject { project }) => {
            let name = crate::state::WindowRegistry::read(cx)
                .project(project)
                .map_or_else(|| project.to_string(), |entry| entry.record.name.clone());
            let body = div()
                .flex()
                .flex_col()
                .gap_1()
                .pt_3()
                .child(modal_note("Closing this project takes all of it with it:"))
                .child(modal_note(&format!(
                    "{name} — {}",
                    app.project_holds(project, cx)
                        .sentence()
                        .unwrap_or_else(|| "nothing open".to_string())
                )));
            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-close-project-cancel",
                    None,
                    "Cancel",
                    cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                ))
                .child(primary_button(
                    "app-close-project-confirm",
                    None,
                    "Close anyway",
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                ))
                .into_any_element();
            modal(
                "app-close-project",
                theme::danger(),
                "Close project",
                body.into_any_element(),
                footer,
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::Move { path, into }) => {
            let unasked = app.workbench.move_unasked_until.is_some();
            let target = match into.is_empty() {
                true => "the project's top level".to_string(),
                false => into,
            };
            let body = div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_3()
                .child(modal_note(&format!(
                    "Move {path} into {target}? Everything inside it moves with it."
                )))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(check_box(
                            "app-file-move-unasked",
                            unasked,
                            cx.listener(|this, _, _, cx| this.toggle_move_unasked(cx)),
                        ))
                        .child(
                            div()
                                .w(relative(1.))
                                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                                .text_color(theme::text_muted())
                                .child("Don't ask again for 10 minutes"),
                        ),
                )
                .into_any_element();

            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-file-move-cancel",
                    None,
                    "Cancel",
                    cx.listener(|this, _, _, cx| this.close_file_dialog(cx)),
                ))
                .child(primary_button(
                    "app-file-move-confirm",
                    None,
                    "Move",
                    cx.listener(|this, _, window, cx| this.confirm_file_dialog(window, cx)),
                ))
                .into_any_element();

            modal(
                "app-file-move",
                theme::accent(),
                "Move folder",
                body,
                footer,
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
        Some(FileDialog::Share { rel_path }) => share_dialog(app, &rel_path, window, cx),
        Some(FileDialog::Publish { rel_path }) => publish_dialog(app, &rel_path, window, cx),
        Some(FileDialog::OpenUrl {
            url,
            remember,
            space,
        }) => {
            let body = div()
                .flex()
                .flex_col()
                .gap_3()
                .pt_3()
                .child(modal_note(&url))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(check_box(
                            "app-open-url-remember",
                            remember,
                            cx.listener(|this, _, _, cx| this.toggle_url_remember(cx)),
                        ))
                        .child(
                            div()
                                .w(relative(1.))
                                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                                .text_color(theme::text_muted())
                                .child(match space {
                                    Some((_, site)) => format!("Remember for 1 hour for {site}"),
                                    None => "Remember for 1 hour".to_string(),
                                }),
                        ),
                )
                .into_any_element();

            let footer = div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-open-url-system",
                    None,
                    "Default browser",
                    cx.listener(|this, _, _, cx| this.answer_open_url(UrlTarget::System, cx)),
                ))
                .child(primary_button(
                    "app-open-url-kubiq",
                    None,
                    "Kubiq browser",
                    cx.listener(|this, _, _, cx| this.answer_open_url(UrlTarget::Kubiq, cx)),
                ))
                .into_any_element();

            modal(
                "app-open-url",
                theme::accent(),
                "Open link",
                body,
                footer,
                crate::ui::handler(&view, |this, _, cx| this.close_file_dialog(cx)),
                window,
            )
        }
    }
}

/// One labelled text field of the publish dialog. `live` false greys it and takes no typing.
fn publish_field(
    label: &str,
    input: &gpui::Entity<gpui_component::input::InputState>,
    live: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    let mut edge = field(theme::border(), focused).h(px(30.)).px_2();
    if !live {
        edge = edge.opacity(0.5);
    }
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(label_block(label, ""))
        .child(edge.child(Input::new(input).appearance(false).disabled(!live)))
        .into_any_element()
}

/// The HTTP publish dialog: port, bind, SPA mode, and the three answers. A refusal from the host
/// shows inside it and the dialog stays up.
fn publish_dialog(
    app: &AppState,
    rel_path: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let Some(form) = app.publishes.form.as_ref() else {
        return div().into_any_element();
    };
    let reason = form.error.clone().or_else(|| {
        app.publishes
            .failed
            .as_ref()
            .filter(|(project, rel, _)| *project == form.project && rel == rel_path)
            .map(|(_, _, reason)| format!("Publish failed: {reason}"))
    });
    let folder = match rel_path.is_empty() {
        true => "/ (project root)".to_string(),
        false => rel_path.to_string(),
    };
    let spa = form.spa;
    let in_flight = form.in_flight;
    let confirming = form.confirm.is_some();
    let exposed = !crate::app::publish::is_loopback(form.bind.read(cx).value().as_ref());
    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_3()
        .child(modal_note(&format!("Serve {folder} over HTTP.")))
        .child(publish_field("Port", &form.port, true, window, cx))
        .child(publish_field("Bind address", &form.bind, true, window, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(check_box(
                    "app-publish-spa",
                    spa,
                    cx.listener(|this, _, _, cx| this.toggle_publish_spa(cx)),
                ))
                .child(
                    div()
                        .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                        .text_color(theme::text_muted())
                        .child("SPA mode: serve a fallback file for unknown paths"),
                ),
        )
        .child(publish_field(
            "Fallback file",
            &form.fallback,
            spa,
            window,
            cx,
        ));
    if exposed {
        body = body.child(
            div()
                .w(relative(1.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .text_color(theme::warning())
                .child("Every device on the network can read this folder. There is no password."),
        );
    }
    if exposed && rel_path.is_empty() {
        body = body.child(
            div()
                .w(relative(1.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .text_color(theme::warning())
                .child("This shares the whole project, secrets included."),
        );
    }
    if let Some(reason) = reason {
        body = body.child(
            div()
                .w(relative(1.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .text_color(theme::danger())
                .child(reason),
        );
    }
    if confirming {
        body = body.child(
            div()
                .w(relative(1.))
                .text_size(theme::font(theme::Family::Chrome, theme::Role::Body))
                .text_color(theme::text())
                .child("Publish on this address anyway?"),
        );
    }
    let footer = match confirming {
        true => div()
            .flex()
            .items_center()
            .gap_2()
            .child(ghost_button(
                "app-publish-confirm-back",
                None,
                "Back",
                cx.listener(|this, _, _, cx| this.cancel_publish_confirm(cx)),
            ))
            .child(primary_button(
                "app-publish-confirm-yes",
                None,
                "Publish anyway",
                cx.listener(|this, _, _, cx| this.confirm_publish(cx)),
            ))
            .into_any_element(),
        false => div()
            .flex()
            .items_center()
            .gap_2()
            .child(ghost_button(
                "app-publish-cancel",
                None,
                "Cancel",
                cx.listener(|this, _, _, cx| this.close_publish_dialog(cx)),
            ))
            .child(
                ghost_button(
                    "app-publish-go",
                    None,
                    "Publish",
                    cx.listener(|this, _, _, cx| this.submit_publish(false, cx)),
                )
                .when(in_flight, |this| this.opacity(0.5)),
            )
            .child(
                primary_button(
                    "app-publish-open",
                    None,
                    "Publish and open",
                    cx.listener(|this, _, _, cx| this.submit_publish(true, cx)),
                )
                .when(in_flight, |this| this.opacity(0.5)),
            )
            .into_any_element(),
    };
    modal(
        "app-publish",
        theme::accent(),
        "HTTP publish",
        body.into_any_element(),
        footer,
        crate::ui::handler(&view, |this, _, cx| this.close_publish_dialog(cx)),
        window,
    )
}

/// A row of choice pills under a label.
fn share_choices(label: &str, pills: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(label_block(label, ""))
        .child(div().flex().flex_wrap().gap_1().children(pills))
        .into_any_element()
}

/// The share-via-wormhole dialog: setup until the host has started the share, then live.
fn share_dialog(
    app: &AppState,
    rel_path: &str,
    window: &mut Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    use crate::app::share::{ShareForm, describe_summary, expiry_label};
    use kubiq_proto::share::{DOWNLOADS, EXPIRY_SECS, MAX_BYTES, SharePhase, format_size};

    let view = cx.entity();
    let Some(form) = app.shares.form.as_ref() else {
        return div().into_any_element();
    };
    let name = match rel_path.is_empty() {
        true => "project root",
        false => leaf_of(rel_path),
    };
    let failed = app
        .shares
        .failed
        .as_ref()
        .filter(|(project, rel, _)| *project == form.project && rel == rel_path)
        .map(|(_, _, reason)| format!("Share failed: {reason}"));
    let text_size = theme::font(theme::Family::Chrome, theme::Role::Body);
    let line = |text: String, colour| {
        div()
            .w(relative(1.))
            .text_size(text_size)
            .text_color(colour)
            .child(text)
    };
    let mut body = div().flex().flex_col().gap_3().pt_3();

    let live = app.shares.of_path(form.project, rel_path);
    let footer = if let Some(share) = live {
        body = body.child(modal_note(&format!(
            "Sharing {name} through a Send server."
        )));
        match share
            .url
            .as_ref()
            .filter(|_| share.phase == SharePhase::Ready)
        {
            Some(url) => {
                let (copy, open) = (url.clone(), url.clone());
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w(px(0.)).child(crate::ui::kit::elided(
                            "app-share-url",
                            url.clone(),
                            theme::accent(),
                            theme::font(theme::Family::Chrome, theme::Role::Label),
                        )))
                        .child(crate::ui::kit::icon_button_if(
                            "app-share-copy",
                            match form.copied {
                                true => gpui_component::IconName::Check,
                                false => gpui_component::IconName::Copy,
                            },
                            match form.copied {
                                true => "Copied",
                                false => "Copy link",
                            },
                            true,
                            cx.listener(move |this, _, _, cx| {
                                this.copy_share_link(copy.clone(), cx)
                            }),
                        ))
                        .child(crate::ui::kit::icon_button_if(
                            "app-share-open",
                            gpui_component::IconName::ExternalLink,
                            "Open in browser",
                            true,
                            cx.listener(move |this, _, _, cx| {
                                this.open_share_link(open.clone(), cx)
                            }),
                        )),
                );
                if let Some(at) = share.expires_at {
                    let at = at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M");
                    body = body.child(line(format!("Expires {at}"), theme::text_muted()));
                }
            }
            None => {
                let progress = app.shares.progress_of(share.id);
                let phase = match progress.map(|p| p.phase).unwrap_or(share.phase) {
                    SharePhase::Compressing => "Compressing\u{2026}",
                    _ => "Sending\u{2026}",
                };
                let fraction = progress
                    .filter(|p| p.total_bytes > 0)
                    .map_or(0.0, |p| p.done_bytes as f32 / p.total_bytes as f32);
                body = body
                    .child(line(phase.to_string(), theme::text_muted()))
                    .child(crate::ui::kit::meter(fraction, theme::accent()));
            }
        }
        if let Some(reason) = failed {
            body = body.child(line(reason, theme::danger()));
        }
        let ready = share.url.is_some() && share.phase == SharePhase::Ready;
        let deleting = form.deleting;
        if deleting {
            body = body.child(line("Deleting\u{2026}".to_string(), theme::text_faint()));
        }
        if form.confirm_delete {
            if !deleting {
                body = body.child(line(
                    match ready {
                        true => "Delete this share? The link stops working.".to_string(),
                        false => "Cancel the upload?".to_string(),
                    },
                    theme::text(),
                ));
            }
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    ghost_button(
                        "app-share-delete-back",
                        None,
                        "Back",
                        cx.listener(|this, _, _, cx| this.cancel_share_delete(cx)),
                    )
                    .when(deleting, |this| this.opacity(0.5)),
                )
                .child(
                    primary_button(
                        "app-share-delete-yes",
                        None,
                        match ready {
                            true => "Delete",
                            false => "Cancel upload",
                        },
                        cx.listener(|this, _, _, cx| this.confirm_share_delete(cx)),
                    )
                    .when(deleting, |this| this.opacity(0.5)),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "app-share-delete",
                    None,
                    match ready {
                        true => "Delete",
                        false => "Cancel upload",
                    },
                    cx.listener(|this, _, _, cx| this.ask_share_delete(cx)),
                ))
                .child(primary_button(
                    "app-share-close",
                    None,
                    "Close",
                    cx.listener(|this, _, _, cx| this.close_share_dialog(cx)),
                ))
                .into_any_element()
        }
    } else {
        let summary = app.shares.summary_of(form.project, rel_path);
        let too_big = summary.is_some_and(|summary| summary.bytes > MAX_BYTES);
        body = body.child(match &summary {
            Some(summary) => line(describe_summary(name, summary), theme::text_muted()),
            None => line("Counting\u{2026}".to_string(), theme::text_faint()),
        });
        if summary.is_some_and(|summary| summary.is_dir) {
            body = body.child(
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta))
                    .text_color(theme::text_faint())
                    .child(".git is not included"),
            );
        }
        if rel_path.is_empty() {
            body = body.child(line(
                "This shares the whole project.".to_string(),
                theme::warning(),
            ));
        }
        if too_big {
            body = body.child(line(
                format!("Too large: the limit is {}", format_size(MAX_BYTES)),
                theme::danger(),
            ));
        }
        let downloads = DOWNLOADS
            .iter()
            .map(|&n| {
                choice_pill(
                    gpui::ElementId::Name(format!("app-share-downloads-{n}").into()),
                    n.to_string(),
                    form.downloads == n,
                    cx.listener(move |this, _, _, cx| this.set_share_downloads(n, cx)),
                )
                .into_any_element()
            })
            .collect();
        let expiry = EXPIRY_SECS
            .iter()
            .map(|&secs| {
                choice_pill(
                    gpui::ElementId::Name(format!("app-share-expiry-{secs}").into()),
                    expiry_label(secs),
                    form.expiry_secs == secs,
                    cx.listener(move |this, _, _, cx| this.set_share_expiry(secs, cx)),
                )
                .into_any_element()
            })
            .collect();
        let forced = ShareForm::zip_forced(summary.as_ref());
        body = body
            .child(share_choices("Downloads", downloads))
            .child(share_choices("Expires after", expiry))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(forced, |this| this.opacity(0.5))
                    .child(check_box(
                        "app-share-zip",
                        form.zip || forced,
                        cx.listener(move |this, _, _, cx| {
                            if !forced {
                                this.toggle_share_zip(cx)
                            }
                        }),
                    ))
                    .child(line("Zip before upload".to_string(), theme::text_muted())),
            );
        if let Some(reason) = failed {
            body = body.child(line(reason, theme::danger()));
        }
        let blocked = summary.is_none() || too_big || form.submitted;
        let why = match (&summary, too_big, form.submitted) {
            (_, _, true) => Some("Sending\u{2026}"),
            (None, _, _) => Some("Counting\u{2026}"),
            (_, true, _) => Some("Too large"),
            _ => None,
        };
        if let Some(why) = why {
            body = body.child(
                div()
                    .text_size(theme::font(theme::Family::Chrome, theme::Role::Meta))
                    .text_color(theme::text_faint())
                    .child(why),
            );
        }
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(ghost_button(
                "app-share-cancel",
                None,
                "Cancel",
                cx.listener(|this, _, _, cx| this.close_share_dialog(cx)),
            ))
            .child(
                primary_button(
                    "app-share-go",
                    None,
                    "Share",
                    cx.listener(|this, _, _, cx| this.submit_share(cx)),
                )
                .when(blocked, |this| this.opacity(0.5)),
            )
            .into_any_element()
    };
    modal(
        "app-share",
        theme::accent(),
        "Share via wormhole",
        body.into_any_element(),
        footer,
        crate::ui::handler(&view, |this, _, cx| this.close_share_dialog(cx)),
        window,
    )
}

fn leaf_of(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((_, leaf)) => leaf,
        None => path,
    }
}
