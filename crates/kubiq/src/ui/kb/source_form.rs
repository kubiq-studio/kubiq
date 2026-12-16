//! The knowledge base section's two drill-in pages: "New source" — every question a new source
//! answers, in one place — and the edit page of a source that exists.
//!
//! **Pages of the project settings dialog, drawn in place of the source list.** They are
//! `detail_page`s: a Back with the leave guard, a body and a pinned footer. They were a modal over
//! that dialog; a settings page that manages records drills in instead.
//!
//! **The New agent modal's shape, deliberately.** A first full-width [`Picker`] that everything
//! below it is downstream of, and every row under that drawn **inert** — faint and taking no click
//! — until the first is answered. Hidden rows would make the form's shape jump as it is filled in,
//! which is a form the reader has to re-read after every answer; `crate::ui::new_agent` states the
//! rule and this follows it.
//!
//! **The folder field is answered by Kubiq's own picker, never the platform's.** A source's folder
//! lives on the machine the *host* runs on, which the window's own chooser cannot see past — so
//! the icon beside the field raises the host-backed dialog `crate::app::host_browse` drives. The
//! field itself is read-only: the path is the host's word for it, not something to be typed.

use gpui::{
    AnyElement, App, Context, ElementId, Entity, Focusable, IntoElement, ParentElement, Styled,
    Window, div, px,
};
use gpui_component::IconName;

use kubiq_proto::ids::KbSourceId;
use kubiq_proto::kb::{KbAccess, KbOrigin, KbSourceState, KbStore};

use crate::app::AppState;
use crate::state::kb::{KbKind, KbList, KbPasswordMode, KbSourceForm, KbUrlCheck};
use crate::state::navigator::subsequence;
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    Picker, PickerStyle, Status, Width, check_box, check_label, detail_footer, detail_page, elided,
    form_group, ghost_button, hint_row, inline_confirm, label_hint, setting_row, slab, status_line,
    text_field,
};
use crate::ui::{handler, indexed};

/// How wide every control in the right-hand column is drawn: the settings drill-in's one control
/// column, so the column reads as a column rather than as a ragged edge.
const CONTROL_WIDTH: f32 = theme::SETTINGS_CONTROL_WIDTH;

/// The "New source" page. Its body is [`body`]; the Back, the footer and the leave guard are the
/// drill-in's own.
pub fn page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(form) = app.workbench.kb_source.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let ready = form.is_answerable();

    let banner = app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            "kb-source-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_kb_source_form(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        "kb-source",
        ready,
        "Name the source and finish its setup first.",
        None,
        cx.listener(|this, _, _, cx| this.close_kb_source_form(cx)),
        // `confirm_kb_source` refuses a form that is not answerable, so a click on a drawn-off
        // Save does nothing either way.
        cx.listener(|this, _, _, cx| this.confirm_kb_source(cx)),
    );

    detail_page(
        "kb-source",
        &["Knowledge base", "New source"],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.kb_add_values();
                if this.detail_may_leave(values, cx) {
                    this.close_kb_source_form(cx);
                }
            })
        },
        banner,
        vec![body(app, &form, window, cx)],
        footer,
    )
}

/// The edit page of one source: where it comes from (read-only), its state, the filter, the
/// wiki's password, and the Remove in the footer.
pub fn edit_page(
    app: &AppState,
    source: KbSourceId,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let root = crate::ui::explorer::kb_root(app, cx);
    // Everything the page reads off the source, owned, so the listeners below can borrow `cx`.
    let Some((name, origin, writable, protected, locked, is_git, state)) =
        app.kb(cx).and_then(|kb| kb.source(source)).map(|view| {
            (
                view.name().to_string(),
                view.origin_in(root.as_deref()),
                view.status.source.is_writable(),
                view.is_protected(),
                view.locked().is_some(),
                matches!(view.status.source.origin, KbOrigin::Git { .. }),
                view.status.state.clone(),
            )
        })
    else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let detail = &app.workbench.settings.detail;

    let banner = detail.confirm_back.then(|| {
        inline_confirm(
            "kb-edit-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_kb_edit(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });

    let delete = if detail.confirm_delete {
        inline_confirm(
            "kb-edit-delete-confirm",
            match is_git {
                true => "Remove this source? A cloned repository is deleted from disk.",
                false => "Remove this source?",
            },
            "Remove",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| this.remove_kb_source(source, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    } else {
        ghost_button(
            "kb-edit-delete",
            Some(IconName::Delete),
            "Delete",
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
        )
        .text_color(theme::danger())
        .into_any_element()
    };
    let footer = detail_footer(
        "kb-edit",
        true,
        "",
        Some(delete),
        cx.listener(|this, _, _, cx| this.close_kb_edit(cx)),
        cx.listener(|this, _, window, cx| this.save_kb_edit(window, cx)),
    );

    let mut about = vec![
        setting_row(
            "Origin",
            "Where this source's documents come from.",
            div()
                .flex()
                .w(px(CONTROL_WIDTH))
                .child(elided(
                    "kb-edit-origin",
                    origin,
                    theme::text(),
                    theme::font(Family::Chrome, Role::Body),
                ))
                .into_any_element(),
        ),
        setting_row(
            "Access",
            "Whether documents in this source may be edited through Kubiq.",
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(match writable {
                    true => "Read and write",
                    false => "Read only",
                })
                .into_any_element(),
        ),
    ];
    if let Some((kind, text)) = state_status(&state) {
        about.push(status_line(kind, &text));
    }

    let filter = app.kb_filter_inputs.get(&source).map(|input| {
        setting_row(
            "Filter",
            "Which files the source shows, as space-separated globs. Matched against the file \
             name only. Empty shows everything.",
            text_field("kb-edit-filter", input, Width::Fill, window, cx).into_any_element(),
        )
    });

    let mut groups = vec![form_group("Source", about)];
    groups.extend(filter.map(|row| form_group("Documents", vec![row])));
    if protected {
        groups.push(form_group(
            "Password",
            vec![password_rows(app, source, locked, window, cx)],
        ));
    }

    detail_page(
        "kb-edit",
        &["Knowledge base", &name],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.kb_edit_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_kb_edit(cx);
                }
            })
        },
        banner,
        groups,
        footer,
    )
}

/// What a source's state says on its edit page, in the status group's own kinds. `Ready` says
/// nothing: every source that works would carry it.
fn state_status(state: &KbSourceState) -> Option<(Status, String)> {
    match state {
        KbSourceState::Ready => None,
        KbSourceState::Pending => Some((Status::Pending, "Waiting to be fetched.".into())),
        KbSourceState::Syncing { detail } => Some((Status::Pending, detail.clone())),
        KbSourceState::Failed { error } => Some((Status::Error, error.clone())),
        KbSourceState::Locked { first_use } => Some((
            Status::Warning,
            match first_use {
                true => "Locked: no password has been set yet.".into(),
                false => "Locked: enter its password in the explorer to read it.".into(),
            },
        )),
    }
}

/// The wiki's password. Read state: a "Change password" button. Edit state: the three masked
/// fields in place, sent with the footer's Save, with the host's refusal under them.
fn password_rows(
    app: &AppState,
    source: KbSourceId,
    locked: bool,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let dialog = app
        .kb(cx)
        .and_then(|kb| kb.password.clone())
        .filter(|dialog| dialog.source == source && dialog.mode == KbPasswordMode::Change);
    let Some(dialog) = dialog else {
        return setting_row(
            "Password",
            "Every document is encrypted under it. Changing it re-encrypts them all.",
            crate::ui::kit::ghost_button_if(
                "kb-edit-password",
                None,
                "Change password",
                !locked,
                "Unlock the wiki first.",
                cx.listener(move |this, _, window, cx| {
                    this.open_kb_change_password(source, window, cx)
                }),
            )
            .into_any_element(),
        );
    };
    let mut rows = div().flex().flex_col().gap_2().child(label_hint(
        "kb-edit-password-hint",
        "Change password",
        "Every document is re-encrypted under the new password. The current one is asked for \
         even though the wiki is open. Save sends it.",
    ));
    for field in [&dialog.current, &dialog.new, &dialog.confirm] {
        rows = rows.child(crate::ui::kb::password::field(field, window, cx));
    }
    rows = rows.child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(check_label(
                "kb-edit-password-remember",
                "Remember in keychain",
                dialog.remember,
                true,
                cx.listener(|this, _, _, cx| this.toggle_kb_password_remember(cx)),
            ))
            .child(ghost_button(
                "kb-edit-password-cancel",
                None,
                "Cancel",
                cx.listener(|this, _, _, cx| this.cancel_kb_password(cx)),
            )),
    );
    if dialog.busy {
        rows = rows.child(status_line(
            Status::Pending,
            "Changing the password\u{2026}",
        ));
    }
    if let Some(error) = dialog.error.as_ref() {
        rows = rows.child(status_line(Status::Error, error));
    }
    rows.into_any_element()
}

/// The rows, top to bottom: what it is called, what kind it is, the one thing that kind needs, and
/// what may be written to it.
fn body(
    app: &AppState,
    form: &KbSourceForm,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let live = form.kind.is_some();

    let mut rows = div().flex().flex_col().gap_1().pt_1();

    // 1 ─ what the explorer's top-level row will say. Above the kind rather than below it because
    // it is the one answer every kind has, and because it is seeded from the others: a reader who
    // watches it fill itself in learns what the seeding rule is without being told.
    rows = rows.child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .child(label_hint(
                "kb-source-name-hint",
                "Name",
                "What the knowledge base explorer calls this source. Filled in from the folder or \
                 the repository until you type your own.",
            ))
            .child(text_field(
                "kb-source-name",
                &app.kb_name_input,
                Width::Fill,
                window,
                cx,
            )),
    );

    // 2 ─ the question everything below is downstream of, drawn as a question of its own: its
    // label above it, the control the full width of the body, and a gap under it that says the
    // rest is a consequence of this answer.
    let kind_rows: Vec<(String, Option<KbKind>)> = [KbKind::Folder, KbKind::Git, KbKind::Wiki]
        .into_iter()
        .map(|kind| (kind.label().to_string(), Some(kind)))
        .collect();
    rows = rows.child(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .child(label_hint(
                "kb-source-kind-hint",
                "Kind",
                "A folder is read where it lies; a repository is cloned and refreshed by Kubiq; a \
                 wiki is Kubiq's own, and starts empty.",
            ))
            .child(picker_of(
                app,
                &view,
                form,
                "kb-source-kind",
                "Choose\u{2026}",
                kind_rows,
                form.kind,
                KbList::Kind,
                true,
                window,
                cx,
                |this, kind, window, cx| this.pick_kb_source_kind(kind, window, cx),
            )),
    );

    // 3 ─ the folder, for a folder source. Read-only and browsed rather than typed: the path is
    // the host's word for a place on the host's disk, and a typed one the host cannot resolve is
    // a source that fails after it is saved rather than before.
    if form.kind == Some(KbKind::Folder) {
        let path = form.path.clone();
        let root = crate::ui::explorer::kb_root(app, cx);
        rows = rows.child(hint_row(
            "kb-source-folder-hint",
            "Folder",
            "Chosen on the machine the host runs on \u{2014} not this one, unless they are the \
             same machine.",
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .w(px(CONTROL_WIDTH))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(26.))
                        .px_2()
                        .items_center()
                        .bg(theme::surface())
                        .border_l(px(theme::accent_edge()))
                        .border_color(theme::border())
                        .child(match path {
                            Some(path) => crate::ui::kit::elided_with(
                                "kb-source-folder-path",
                                crate::state::kb::folder_label(root.as_deref(), &path),
                                path,
                                theme::text(),
                                theme::font(Family::Chrome, Role::Label),
                            )
                            .into_any_element(),
                            None => div()
                                .text_size(theme::font(Family::Chrome, Role::Label))
                                .text_color(theme::text_faint())
                                .child("No folder chosen")
                                .into_any_element(),
                        }),
                )
                .child(crate::ui::kit::icon_button(
                    "kb-source-browse",
                    IconName::FolderOpen,
                    "Choose folder",
                    false,
                    cx.listener(|this, _, window, cx| this.browse_kb_source_folder(window, cx)),
                ))
                .into_any_element(),
        ));
    }

    // 4 ─ the three questions a repository asks, in a block of their own: where it is, which
    // branch, and where the checkout is kept. A block is what says they are one answer.
    if form.kind == Some(KbKind::Git) {
        let mut repo = slab(theme::border()).px_2().py_1().gap_1();

        repo = repo.child(hint_row(
            "kb-source-url-hint",
            "Repository URL",
            "Checked before it is saved: Kubiq asks the host for its branches, and an answer of any \
             kind is what says the URL is reachable.",
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .w(px(CONTROL_WIDTH))
                .child(
                    text_field(
                        "kb-source-url",
                        &app.kb_url_input,
                        Width::Grow,
                        window,
                        cx,
                    ),
                )
                .child(ghost_button(
                    "kb-source-check",
                    None,
                    "Check",
                    cx.listener(|this, _, _, cx| this.check_kb_source_url(cx)),
                ))
                .into_any_element(),
        ));

        // What the check came back with, said in the status group's own colours — a count is not
        // a success and an error is not a warning unless the colour says so.
        if let Some((word, colour)) = check_line(&form.check) {
            repo = repo.child(
                div()
                    .pb_1()
                    .child(elided(
                        "kb-source-check-note",
                        word,
                        colour,
                        theme::font(Family::Chrome, Role::Meta),
                    ))
                    .into_any_element(),
            );
        }

        let checked = matches!(form.check, KbUrlCheck::Checked(_));
        let mut branch_rows: Vec<(String, Option<Option<String>>)> =
            vec![("The repository's default".to_string(), Some(None))];
        branch_rows.extend(
            form.branches
                .iter()
                .map(|branch| (branch.clone(), Some(Some(branch.clone())))),
        );
        repo = repo.child(picker_row(
            app,
            &view,
            form,
            "kb-source-branch",
            "Branch",
            "Which branch the checkout follows. Answered by the check above.",
            "The repository's default",
            branch_rows,
            Some(form.branch.clone()),
            KbList::Branch,
            checked,
            window,
            cx,
            |this, branch, _window, cx| this.pick_kb_source_branch(branch, cx),
        ));

        let store_rows: Vec<(String, Option<KbStore>)> = vec![
            ("Cache".to_string(), Some(KbStore::Cache)),
            (
                "Kubiq's project folder".to_string(),
                Some(KbStore::Internal),
            ),
            ("Inside the project".to_string(), Some(KbStore::Project)),
        ];
        repo = repo.child(picker_row(
            app,
            &view,
            form,
            "kb-source-store",
            "Store",
            "Cache is a temporary folder, refetched when the system sweeps it. Kubiq's project \
             folder is inside Kubiq's own, and is the default. Inside the project is a `.kubiq/local/kb` \
             folder in the project itself.",
            "Kubiq's project folder",
            store_rows,
            Some(form.store),
            KbList::Store,
            live,
            window,
            cx,
            |this, store, _window, cx| this.pick_kb_source_store(store, cx),
        ));
        rows = rows.child(repo);
    }

    // 5 ─ what Kubiq may do to it. A picker rather than a checkbox, because it sits in the same
    // column as the rest and "Read only" reads better as a stated answer than as an unticked box.
    // A wiki is fixed on read-write: there is nothing fetched or user-picked under it to protect.
    let wiki = form.kind == Some(KbKind::Wiki);
    let access_rows: Vec<(String, Option<KbAccess>)> = vec![
        ("Read only".to_string(), Some(KbAccess::ReadOnly)),
        ("Read and write".to_string(), Some(KbAccess::ReadWrite)),
    ];
    rows = rows.child(picker_row(
        app,
        &view,
        form,
        "kb-source-access",
        "Access",
        match wiki {
            true => {
                "A wiki is always read-write: it is Kubiq's own, and nothing outside Kubiq \
                     writes to it."
            }
            false => "Whether documents in this source may be edited through Kubiq.",
        },
        "Read only",
        access_rows,
        Some(form.access()),
        KbList::Access,
        live && !wiki,
        window,
        cx,
        |this, access, _window, cx| this.pick_kb_source_access(access, cx),
    ));

    // 6 ─ a wiki only: seal its documents under a password. Chosen here and fixed for the life of
    // the wiki — the host ignores a later change — so the note says what it costs.
    if wiki {
        rows = rows.child(hint_row(
            "kb-source-protected-hint",
            "Password protected",
            "Encrypts every document under a password you choose when the wiki is first opened. It \
             cannot be changed back afterwards, and if the password is forgotten the wiki cannot \
             be recovered.",
            div()
                .flex()
                .flex_none()
                .items_center()
                .w(px(CONTROL_WIDTH))
                .child(check_box(
                    "kb-source-protected",
                    form.protected,
                    cx.listener(|this, _, _, cx| this.toggle_kb_source_protected(cx)),
                ))
                .into_any_element(),
        ));
    }

    rows.into_any_element()
}

/// What the check came back with, as the line under the URL field: a colour from the status group
/// and the words that colour is about. `Idle` says nothing — a field nobody has checked yet is not
/// a state worth a sentence.
fn check_line(check: &KbUrlCheck) -> Option<(String, gpui::Rgba)> {
    match check {
        KbUrlCheck::Idle => None,
        KbUrlCheck::Checking => Some(("Checking\u{2026}".to_string(), theme::text_faint())),
        KbUrlCheck::Checked(0) => Some((
            "Reached, and it has no branches yet.".to_string(),
            theme::warning(),
        )),
        KbUrlCheck::Checked(1) => Some(("Reached \u{b7} 1 branch".to_string(), theme::success())),
        KbUrlCheck::Checked(count) => {
            Some((format!("Reached \u{b7} {count} branches"), theme::success()))
        }
        KbUrlCheck::Failed(error) => Some((error.clone(), theme::danger())),
    }
}

/// One labelled row holding one dropdown.
///
/// A row with `enabled: false` is drawn faint and wired to nothing, which is what "inert" means
/// here — the list cannot open, so it cannot be picked from either.
#[allow(clippy::too_many_arguments)]
fn picker_row<T: Clone + PartialEq + 'static>(
    app: &AppState,
    view: &Entity<AppState>,
    form: &KbSourceForm,
    id: &'static str,
    label: &str,
    note: &str,
    placeholder: &str,
    rows: Vec<(String, Option<T>)>,
    chosen: Option<T>,
    list: KbList,
    enabled: bool,
    window: &Window,
    cx: &App,
    pick: impl Fn(&mut AppState, T, &mut Window, &mut Context<AppState>) + 'static,
) -> AnyElement {
    let mut picker = picker_of(
        app,
        view,
        form,
        id,
        placeholder,
        rows,
        chosen,
        list,
        enabled,
        window,
        cx,
        pick,
    );
    // An inert list says why on hover: the note beside it is the reason.
    if !enabled {
        picker = picker.tooltip(note.to_string());
    }
    div()
        .child(hint_row(
            ElementId::Name(format!("{id}-hint").into()),
            label,
            note,
            div()
                .flex_none()
                .w(px(CONTROL_WIDTH))
                .child(picker)
                .into_any_element(),
        ))
        .into_any_element()
}

/// The dropdown itself, without the row around it — what the kind question draws at the body's
/// full width and what [`picker_row`] draws in the right-hand column.
#[allow(clippy::too_many_arguments)]
fn picker_of<T: Clone + PartialEq + 'static>(
    app: &AppState,
    view: &Entity<AppState>,
    form: &KbSourceForm,
    id: &'static str,
    placeholder: &str,
    rows: Vec<(String, Option<T>)>,
    chosen: Option<T>,
    list: KbList,
    enabled: bool,
    window: &Window,
    cx: &App,
    pick: impl Fn(&mut AppState, T, &mut Window, &mut Context<AppState>) + 'static,
) -> Picker {
    let open = enabled && form.open == Some(list);
    let trigger = rows
        .iter()
        .find(|(_, value)| value.is_some() && *value == chosen)
        .map(|(label, _)| label.clone())
        .unwrap_or_else(|| placeholder.to_string());

    let needle = app.picker_search.read(cx).value().trim().to_lowercase();
    let shown: Vec<(String, Option<T>)> = if open && !needle.is_empty() {
        rows.into_iter()
            .filter(|(label, value)| value.is_some() && subsequence(&needle, label))
            .collect()
    } else {
        rows
    };

    let selected = shown
        .iter()
        .position(|(_, value)| value.is_some() && *value == chosen);
    let values: Vec<Option<T>> = shown.iter().map(|(_, value)| value.clone()).collect();
    let labels: Vec<String> = shown.into_iter().map(|(label, _)| label).collect();

    let mut picker = Picker::new(ElementId::Name(id.into()), trigger)
        .items(labels)
        .open(open)
        .style(PickerStyle::Field)
        .above_modal();
    if let Some(selected) = selected {
        picker = picker.selected(selected);
    }
    if enabled {
        let focused = app
            .picker_search
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);
        picker = picker
            .search(&app.picker_search, focused)
            .on_toggle(handler(view, move |this, window, cx| {
                this.toggle_kb_source_list(list, window, cx)
            }))
            .on_pick(indexed(view, move |this, index, window, cx| {
                if let Some(Some(value)) = values.get(index).cloned() {
                    pick(this, value, window, cx);
                }
            }))
            .on_dismiss(handler(view, |this, _window, cx| {
                this.dismiss_kb_source_list(cx)
            }));
    }
    picker
}
