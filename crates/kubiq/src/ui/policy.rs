//! The policy manager: the Settings → Policies section, and the editor, import and clone pages it
//! drills into.
//!
//! The section is a list grouped by origin — the origin decides what may be done with a row, so
//! the group says it once instead of every row saying it. A row's Edit, Clone and the bar's New
//! policy and Import draw a page in place of the list. The editor follows isol8's layer structure
//! in the order isol8 documents it, with the rarely used sections (home, rewrite, rules, macOS,
//! Windows) collapsed until asked for.
//!
//! The editor draws from [`crate::state::policy::PolicyEditor`] and nothing else; a policy that is
//! not local is shown as the TOML the host read, with Clone as the way to change it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{InputState, TextareaState};
use kubiq_proto::policy::{PolicyInfo, PolicyOrigin};

use crate::app::AppState;
use crate::state::policy::{
    ACCESS, ARCHES, FilterRows, MACOS_CAPABILITIES, MATCHING, OSES, PathRow, PolicyEditor, Section,
    Tick, WINDOWS_CAPABILITIES,
};
use crate::state::settings::SettingsSection;
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    ListHeader, MultiPicker, PickerStyle, RowAction, Status, Width, banner, check_box,
    choice_group, choice_pill, delete_control, detail_footer, detail_page, form_group,
    ghost_button, inline_confirm, label_block, list_row, primary_button, primary_button_if,
    record_list, row_action, row_verb, section_bar, section_label, section_page, settings_search,
    status_line, text_area, text_field, type_tag,
};

// ── Shared furniture ────────────────────────────────────────────────

fn meta(text: impl Into<SharedString>, colour: gpui::Rgba) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(colour)
        .child(text.into())
        .into_any_element()
}

fn id(text: String) -> ElementId {
    ElementId::Name(text.into())
}

/// The host's last refusal as the section's banner, dismissible. `None` when nothing was refused.
fn notice_banner(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let notice = app
        .workbench
        .settings
        .notice(SettingsSection(crate::ext::ids::POLICIES))?;
    Some(banner(
        "policy-error",
        notice.kind,
        &notice.text,
        Some(Box::new(
            cx.listener(|this, _, _, cx| this.dismiss_policy_error(cx)),
        )),
    ))
}

/// A label and its note over one control.
fn labelled(label: &str, note: &str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, note))
        .child(control)
        .into_any_element()
}

/// One labelled single-line box.
fn line_box(
    key: &str,
    label: &str,
    note: &str,
    input: &gpui::Entity<InputState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    labelled(
        label,
        note,
        text_field(key.to_string(), input, Width::Fill, window, cx).into_any_element(),
    )
}

/// One labelled multi-line box.
fn area_box(
    key: &str,
    label: &str,
    note: &str,
    input: &gpui::Entity<TextareaState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    labelled(
        label,
        note,
        text_area(key.to_string(), input, window, cx).into_any_element(),
    )
}

/// The footer of a page with no draft to save: Cancel (or Close) at the left of the primary.
fn page_footer(
    key: &str,
    cancel: &str,
    primary: &str,
    ready: bool,
    reason: &str,
    on_cancel: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_primary: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1())
        .children((!ready && !reason.is_empty()).then(|| {
            div()
                .flex_none()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(gpui::SharedString::from(reason.to_string()))
        }))
        .child(ghost_button(
            id(format!("{key}-cancel")),
            None,
            cancel.to_string(),
            on_cancel,
        ))
        .child(primary_button_if(
            id(format!("{key}-primary")),
            None,
            primary.to_string(),
            ready,
            reason.to_string(),
            on_primary,
        ))
        .into_any_element()
}

/// A wrap of pills, one per option, lit where `chosen` holds it.
fn tick_pills(
    prefix: &str,
    options: &[&str],
    chosen: &[String],
    tick: Tick,
    cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(options.iter().map(|option| {
            let value = option.to_string();
            choice_pill(
                id(format!("{prefix}-{option}")),
                *option,
                chosen.iter().any(|it| it == option),
                cx.listener(move |this, _, _, cx| this.policy_tick(tick, value.clone(), cx)),
            )
            .into_any_element()
        }))
        .into_any_element()
}

fn origin_label(origin: &PolicyOrigin) -> &'static str {
    match origin {
        PolicyOrigin::Builtin => "Built-in",
        PolicyOrigin::Local => "Local",
        PolicyOrigin::Imported { .. } => "Imported",
        PolicyOrigin::User => "isol8 user",
    }
}

// ── The section ─────────────────────────────────────────────────────

/// Settings → Policies: the list, or the page a gesture on it drilled into.
pub fn section(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let state = &app.workbench.policy;
    if state.clone_as.is_some() {
        return clone_page(app, window, cx);
    }
    if state.import.is_some() {
        return import_page(app, window, cx);
    }
    if state.editor.is_some() {
        return editor_page(app, window, cx);
    }
    list_page(app, window, cx)
}

/// Which origins a list group holds.
type OriginTest = fn(&PolicyOrigin) -> bool;

fn list_page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let state = &app.workbench.policy;
    let query = state
        .list_filter
        .as_ref()
        .map(|input| input.read(cx).value().trim().to_lowercase())
        .unwrap_or_default();
    let filter = state
        .list_filter
        .as_ref()
        .filter(|_| state.policies.len() > crate::ui::kit::RECORD_LIST_FILTER_ABOVE)
        .map(|input| settings_search(input, window, cx));

    // The secondary action (Import…) stands in the bar beside the primary one.
    let bar = section_bar(
        "policy",
        "Policies",
        Some(state.policies.len()),
        None,
        filter,
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    "policy-import",
                    Some(IconName::ArrowDown),
                    "Import\u{2026}",
                    cx.listener(|this, _, window, cx| this.open_policy_import(window, cx)),
                ))
                .child(primary_button(
                    "policy-new",
                    Some(IconName::Plus),
                    "Add policy",
                    cx.listener(|this, _, window, cx| this.open_policy_editor_new(window, cx)),
                ))
                .into_any_element(),
        ),
    );

    let groups: [(&str, OriginTest); 4] = [
        ("Local", |origin| matches!(origin, PolicyOrigin::Local)),
        ("Imported", |origin| {
            matches!(origin, PolicyOrigin::Imported { .. })
        }),
        ("isol8 user", |origin| matches!(origin, PolicyOrigin::User)),
        ("Built-in", |origin| matches!(origin, PolicyOrigin::Builtin)),
    ];
    let mut rows: Vec<AnyElement> = Vec::new();
    for (label, wanted) in groups {
        let members: Vec<&PolicyInfo> = state
            .policies
            .iter()
            .filter(|policy| wanted(&policy.origin))
            .filter(|policy| {
                query.is_empty()
                    || policy.name.to_lowercase().contains(&query)
                    || policy.description.to_lowercase().contains(&query)
            })
            .collect();
        if members.is_empty() {
            continue;
        }
        rows.push(
            div()
                .pt_2()
                .child(section_label(&format!("{label} \u{b7} {}", members.len())))
                .into_any_element(),
        );
        rows.extend(members.into_iter().map(|policy| policy_row(policy, cx)));
    }

    let mut body = Vec::new();
    body.extend(notice_banner(app, cx));
    body.push(meta(
        "The sandbox rules an isolated agent runs under. Defaults apply to every isolated run; \
         the rest are picked per agent definition or per start.",
        theme::text_muted(),
    ));
    body.push(record_list(
        "policy-list",
        ListHeader::untitled(state.policies.len(), None),
        rows,
        meta(
            if state.policies.is_empty() {
                "No policies yet."
            } else {
                "No policy matches the filter."
            },
            theme::text_faint(),
        ),
    ));
    section_page("policy", bar, body)
}

fn policy_row(policy: &PolicyInfo, cx: &mut Context<AppState>) -> AnyElement {
    let name = policy.name.clone();
    let editable = policy.origin.editable();
    let default = policy.default;

    // The Default column: a fixed width, so the boxes line up down the list.
    let default_toggle = {
        let (name, toggled) = (name.clone(), name.clone());
        div()
            .id(id(format!("policy-{name}-default-row")))
            .flex()
            .flex_none()
            .w(px(84.))
            .items_center()
            .gap_1p5()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_policy_default(toggled.clone(), !default, cx)
            }))
            .child(check_box(
                id(format!("policy-{name}-default")),
                default,
                |_, _, _| {},
            ))
            .child(meta("Default", theme::text_muted()))
            .into_any_element()
    };

    let edit = {
        let name = name.clone();
        let action = row_action(
            id(format!("policy-{name}-edit")),
            RowAction::Edit,
            cx.listener(move |this, _, _, cx| this.open_policy_editor(name.clone(), cx)),
        );
        match editable {
            true => action,
            false => action.tip("View"),
        }
        .into_any_element()
    };
    let clone = {
        let name = name.clone();
        row_verb(
            id(format!("policy-{name}-clone")),
            "Clone",
            true,
            "",
            cx.listener(move |this, _, window, cx| {
                this.open_policy_clone(name.clone(), window, cx)
            }),
        )
    };

    // The one quick verb (Clone), then Edit.
    list_row(
        id(format!("policy-row-{name}")),
        &name,
        &policy.description,
        vec![default_toggle],
        vec![clone, edit],
    )
}

// ── Clone ───────────────────────────────────────────────────────────

/// "What should the copy be called?"
fn clone_page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(ask) = app.workbench.policy.clone_as.as_ref() else {
        return div().into_any_element();
    };
    let named = !ask.name.read(cx).value().trim().is_empty();
    let body = vec![form_group(
        "Clone",
        vec![
            meta(
                format!(
                    "A local copy of \u{201c}{}\u{201d} you can edit.",
                    ask.source
                ),
                theme::text_muted(),
            ),
            line_box(
                "policy-clone-name",
                "Name",
                "A name with a slash files it in a folder.",
                &ask.name,
                window,
                cx,
            ),
        ],
    )];
    let footer = page_footer(
        "policy-clone",
        "Cancel",
        "Clone",
        named,
        "Name the copy first",
        cx.listener(|this, _, _, cx| this.close_policy_clone(cx)),
        cx.listener(|this, _, _, cx| this.run_policy_clone(cx)),
    );
    let view = cx.entity();
    detail_page(
        "policy-clone",
        &["Policies", &format!("Clone {}", ask.source)],
        move |_, _, cx| view.update(cx, |this, cx| this.close_policy_clone(cx)),
        notice_banner(app, cx),
        body,
        footer,
    )
}

// ── Import ──────────────────────────────────────────────────────────

/// The import page: a repository, an optional ref, and what came of it.
fn import_page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(import) = app.workbench.policy.import.as_ref() else {
        return div().into_any_element();
    };
    let ready = !import.busy && !import.url.read(cx).value().trim().is_empty();

    let mut rows = vec![
        meta(
            "Copies every policy layer in a git repository into Kubiq, read-only, under \
             imported/. Importing it again replaces them.",
            theme::text_muted(),
        ),
        line_box(
            "policy-import-url",
            "Repository",
            "A git clone URL.",
            &import.url,
            window,
            cx,
        ),
        line_box(
            "policy-import-ref",
            "Branch or tag",
            "Optional. Empty uses the default branch.",
            &import.git_ref,
            window,
            cx,
        ),
    ];
    if import.busy {
        rows.push(status_line(Status::Pending, "Importing\u{2026}"));
    }
    if let Some(names) = import.result.as_ref() {
        rows.push(status_line(
            Status::Ok,
            &match names.len() {
                0 => "No policies found in that repository.".to_string(),
                n => format!("Imported {n} policies: {}", names.join(", ")),
            },
        ));
    }
    let footer = page_footer(
        "policy-import",
        if import.result.is_some() {
            "Done"
        } else {
            "Cancel"
        },
        "Import",
        ready,
        if import.busy {
            "Importing."
        } else {
            "Enter the repository."
        },
        cx.listener(|this, _, _, cx| this.close_policy_import(cx)),
        cx.listener(|this, _, _, cx| this.run_policy_import(cx)),
    );
    let view = cx.entity();
    detail_page(
        "policy-import",
        &["Policies", "Import"],
        move |_, _, cx| view.update(cx, |this, cx| this.close_policy_import(cx)),
        notice_banner(app, cx),
        vec![form_group("Import", rows)],
        footer,
    )
}

// ── The editor ──────────────────────────────────────────────────────

/// The editor page: a form for a local policy, the TOML for any other.
fn editor_page(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(editor) = app.workbench.policy.editor.as_ref() else {
        return div().into_any_element();
    };
    let name = editor.name_text(cx);
    let crumb = if name.is_empty() {
        "New policy".to_string()
    } else {
        name.clone()
    };
    let detail = &app.workbench.settings.detail;
    let view = cx.entity();
    let on_back = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
        view.update(cx, |this, cx| {
            let values = this
                .workbench
                .policy
                .editor
                .as_ref()
                .map(|editor| editor.values(cx))
                .unwrap_or_default();
            if this.detail_may_leave(values, cx) {
                this.close_policy_editor(cx);
            }
        })
    };

    let mut banners = div().flex().flex_col().gap_2();
    if detail.confirm_back {
        banners = banners.child(inline_confirm(
            "policy-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_policy_editor(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        ));
    }
    banners = banners.children(notice_banner(app, cx));
    let banner = (detail.confirm_back
        || app
            .workbench
            .settings
            .notice(SettingsSection(crate::ext::ids::POLICIES))
            .is_some())
    .then(|| banners.into_any_element());

    if editor.readonly() {
        return readonly_page(editor, &crumb, on_back, banner, cx);
    }

    let body = vec![
        form_group(
            "Policy",
            vec![
                line_box(
                    "policy-name",
                    "Name",
                    "Its path in the policy folder. A slash files it in a subfolder.",
                    &editor.name,
                    window,
                    cx,
                ),
                line_box(
                    "policy-description",
                    "Description",
                    "What it is for, shown beside it in the lists.",
                    &editor.description,
                    window,
                    cx,
                ),
                requires_block(app, editor, cx),
            ],
        ),
        form_group(
            "Filter",
            vec![filter_block(
                "policy-filter",
                None,
                &editor.filter,
                window,
                cx,
            )],
        ),
        form_group(
            "Access",
            vec![
                paths_block(
                    "policy-paths",
                    None,
                    "Paths",
                    "Filesystem grants. A path is absolute, ~-prefixed or contains #HOME.",
                    &editor.paths,
                    window,
                    cx,
                ),
                env_block(editor, window, cx),
            ],
        ),
        form_group("More", vec![advanced(editor, window, cx)]),
    ];

    let delete = (editor.replaces.is_some() && editor.origin.deletable()).then(|| {
        delete_control(
            "policy",
            "this policy",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(|this, _, _, cx| this.delete_policy_editor(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        "policy",
        editor.ready(cx),
        "Name the policy first, and wait for a save in progress to finish.",
        delete,
        cx.listener(|this, _, _, cx| this.close_policy_editor(cx)),
        cx.listener(|this, _, _, cx| this.save_policy_editor(cx)),
    );
    detail_page(
        "policy",
        &["Policies", &crumb],
        on_back,
        banner,
        body,
        footer,
    )
}

/// A policy that is not the user's own: its facts, the TOML, and Clone.
fn readonly_page(
    editor: &PolicyEditor,
    crumb: &str,
    on_back: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    banner: Option<AnyElement>,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = editor.name_text(cx);
    let description = editor.description.read(cx).value().to_string();
    let label = origin_label(&editor.origin);
    let source = match &editor.origin {
        PolicyOrigin::Imported { source } => Some(source.clone()),
        _ => None,
    };

    let facts = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(meta(
            "Read-only. Clone it to make a local copy you can change.",
            theme::text_muted(),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_size(theme::font(Family::Chrome, Role::Body))
                        .text_color(theme::text())
                        .child(SharedString::from(name.clone())),
                )
                .child(type_tag(label)),
        )
        .when(!description.is_empty(), |this| {
            this.child(meta(description.clone(), theme::text_muted()))
        })
        .when_some(source, |this, source| {
            this.child(meta(format!("From {source}"), theme::text_faint()))
        })
        .into_any_element();
    let toml = div()
        .id("policy-toml")
        .p_2()
        .bg(theme::surface())
        .child(
            div()
                .font_family(theme::MONO_FONT)
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .whitespace_normal()
                .child(SharedString::from(editor.toml.clone())),
        )
        .into_any_element();

    let footer = page_footer(
        "policy-view",
        "Close",
        "Clone",
        true,
        "",
        cx.listener(|this, _, _, cx| this.close_policy_editor(cx)),
        cx.listener(move |this, _, window, cx| this.open_policy_clone(name.clone(), window, cx)),
    );
    detail_page(
        "policy",
        &["Policies", crumb],
        on_back,
        banner,
        vec![form_group("Policy", vec![facts, toml])],
        footer,
    )
}

/// `requires`: the policies this one builds on, picked from the known names.
fn requires_block(app: &AppState, editor: &PolicyEditor, cx: &mut Context<AppState>) -> AnyElement {
    let own = editor.name_text(cx);
    let names: Vec<String> = app
        .workbench
        .policy
        .policies
        .iter()
        .map(|policy| policy.name.clone())
        .filter(|name| *name != own)
        .collect();
    let selected: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, name)| editor.requires.contains(name))
        .map(|(ix, _)| ix)
        .collect();
    let view = cx.entity();
    let picker = MultiPicker::new("policy-requires", "None")
        .above_modal()
        .style(PickerStyle::Field)
        .items(names.iter())
        .selected(selected)
        .open(editor.requires_open)
        .on_toggle(crate::ui::handler(&view, |this, _, cx| {
            this.toggle_policy_requires_menu(cx)
        }))
        .on_dismiss(crate::ui::handler(&view, |this, _, cx| {
            if this
                .workbench
                .policy
                .editor
                .as_ref()
                .is_some_and(|editor| editor.requires_open)
            {
                this.toggle_policy_requires_menu(cx);
            }
        }))
        .on_pick(crate::ui::indexed(&view, move |this, index, _, cx| {
            if let Some(name) = names.get(index) {
                this.policy_tick(Tick::Requires, name.clone(), cx);
            }
        }));
    labelled(
        "Requires",
        "Policies applied before this one.",
        div()
            .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
            .child(picker)
            .into_any_element(),
    )
}

/// An `os`/`arch`/`executables` gate, for the layer (`rule: None`) or one conditional rule.
fn filter_block(
    prefix: &str,
    rule: Option<usize>,
    filter: &FilterRows,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(
            "Applies when",
            "Only where all of these hold. Nothing ticked is no constraint.",
        ))
        .child(tick_pills(
            &format!("{prefix}-os"),
            &OSES,
            &filter.os,
            Tick::Os(rule),
            cx,
        ))
        .child(tick_pills(
            &format!("{prefix}-arch"),
            &ARCHES,
            &filter.arch,
            Tick::Arch(rule),
            cx,
        ))
        .child(area_box(
            &format!("{prefix}-executables"),
            "Executables",
            "One command name per line. This makes the policy selectable by the command it wraps.",
            &filter.executables,
            window,
            cx,
        ))
        .into_any_element()
}

/// Grant rows: the path and its remove verb, then the access and match choices — and Add.
fn paths_block(
    prefix: &str,
    rule: Option<usize>,
    title: &str,
    note: &str,
    paths: &[PathRow],
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let rows = paths.iter().enumerate().map(|(index, row)| {
        let access = choice_group(
            id(format!("{prefix}-{index}-access")),
            &[
                ("ro", Some("Read only")),
                ("rw", Some("Read and write")),
                ("none", Some("No access")),
                ("metadata", Some("File metadata only")),
            ],
            ACCESS.iter().position(|it| *it == row.access).unwrap_or(0),
            true,
            {
                let view = view.clone();
                move |choice, _, cx| {
                    view.update(cx, |this, cx| {
                        this.policy_set_path_choice(rule, index, false, choice, cx)
                    })
                }
            },
        );
        let matching = choice_group(
            id(format!("{prefix}-{index}-match")),
            &[
                ("subpath", Some("The path and everything under it")),
                ("literal", Some("Exactly this path")),
                ("prefix", Some("Any path that starts with this")),
                ("regex", Some("Paths matching this expression")),
            ],
            MATCHING
                .iter()
                .position(|it| *it == row.matching)
                .unwrap_or(0),
            true,
            {
                let view = view.clone();
                move |choice, _, cx| {
                    view.update(cx, |this, cx| {
                        this.policy_set_path_choice(rule, index, true, choice, cx)
                    })
                }
            },
        );
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(text_field(
                        id(format!("{prefix}-{index}-path")),
                        &row.path,
                        Width::Grow,
                        window,
                        cx,
                    ))
                    .child(
                        row_action(
                            id(format!("{prefix}-{index}-remove")),
                            RowAction::Delete,
                            cx.listener(move |this, _, _, cx| {
                                this.policy_remove_path(rule, index, cx)
                            }),
                        )
                        .tip("Remove"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(access)
                    .child(matching),
            )
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(title, note))
        .children(rows)
        .child(div().child(ghost_button(
            id(format!("{prefix}-add")),
            Some(IconName::Plus),
            "Add path",
            cx.listener(move |this, _, window, cx| this.policy_add_path(rule, window, cx)),
        )))
        .into_any_element()
}

/// Environment defaults: name and value rows.
fn env_block(editor: &PolicyEditor, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let rows = editor.env.iter().enumerate().map(|(index, row)| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(text_field(
                id(format!("policy-env-{index}-key")),
                &row.key,
                Width::Fixed(px(160.)),
                window,
                cx,
            ))
            .child(text_field(
                id(format!("policy-env-{index}-value")),
                &row.value,
                Width::Grow,
                window,
                cx,
            ))
            .child(
                row_action(
                    id(format!("policy-env-{index}-remove")),
                    RowAction::Delete,
                    cx.listener(move |this, _, _, cx| this.policy_remove_env(index, cx)),
                )
                .tip("Remove"),
            )
            .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(
            "Environment",
            "Variables set for the agent unless it already has them.",
        ))
        .children(rows)
        .child(div().child(ghost_button(
            "policy-env-add",
            Some(IconName::Plus),
            "Add variable",
            cx.listener(|this, _, window, cx| this.policy_add_env(window, cx)),
        )))
        .into_any_element()
}

/// The collapsed sections: home, rewrite, rules, macOS, Windows.
fn advanced(editor: &PolicyEditor, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let head = |section: Section, title: &str, cx: &mut Context<AppState>| -> AnyElement {
        let open = editor.is_open(section);
        div()
            .pt_2()
            .child(ghost_button(
                id(format!("policy-section-{section:?}")),
                Some(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                }),
                title.to_string(),
                cx.listener(move |this, _, _, cx| this.policy_toggle_section(section, cx)),
            ))
            .into_any_element()
    };

    let mut out = div().flex().flex_col().gap_2();

    out = out.child(head(Section::Home, "Home replacement", cx));
    if editor.is_open(Section::Home) {
        out = out
            .child(check_line(
                "policy-home-enabled",
                "Replace the agent\u{2019}s home",
                editor.home_enabled,
                cx.listener(|this, _, _, cx| this.policy_toggle_home(false, cx)),
            ))
            .child(check_line(
                "policy-home-scratch",
                "Use a throwaway home",
                editor.home_scratch,
                cx.listener(|this, _, _, cx| this.policy_toggle_home(true, cx)),
            ))
            .child(line_box(
                "policy-home-path",
                "Home path",
                "Optional \u{2014} a fixed replacement home.",
                &editor.home_path,
                window,
                cx,
            ))
            .child(area_box(
                "policy-home-seed",
                "Seed",
                "Real-home entries copied read-only into the replacement, one per line.",
                &editor.home_seed,
                window,
                cx,
            ));
    }

    out = out.child(head(Section::Rewrite, "Rewrite", cx));
    if editor.is_open(Section::Rewrite) {
        out = out.child(area_box(
            "policy-ensure-args",
            "Ensure arguments",
            "Inserted after the command when absent, one per line.",
            &editor.ensure_args,
            window,
            cx,
        ));
    }

    out = out.child(head(
        Section::Rules,
        &format!("Conditional rules \u{b7} {}", editor.rules.len()),
        cx,
    ));
    if editor.is_open(Section::Rules) {
        for (index, rule) in editor.rules.iter().enumerate() {
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_2()
                    .bg(theme::surface())
                    .border_l(px(theme::accent_edge()))
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(section_label(&format!("Rule {}", index + 1)))
                            .child(
                                row_action(
                                    id(format!("policy-rule-{index}-remove")),
                                    RowAction::Delete,
                                    cx.listener(move |this, _, _, cx| {
                                        this.policy_remove_rule(index, cx)
                                    }),
                                )
                                .tip("Remove rule"),
                            ),
                    )
                    .child(filter_block(
                        &format!("policy-rule-{index}-filter"),
                        Some(index),
                        &rule.filter,
                        window,
                        cx,
                    ))
                    .child(paths_block(
                        &format!("policy-rule-{index}-paths"),
                        Some(index),
                        "Grants",
                        "Added when the filter holds.",
                        &rule.paths,
                        window,
                        cx,
                    )),
            );
        }
        out = out.child(div().child(ghost_button(
            "policy-rule-add",
            Some(IconName::Plus),
            "Add rule",
            cx.listener(|this, _, window, cx| this.policy_add_rule(window, cx)),
        )));
    }

    out = out.child(head(Section::Macos, "macOS", cx));
    if editor.is_open(Section::Macos) {
        out = out
            .child(label_block(
                "Capabilities",
                "Seatbelt operation classes with no Linux equivalent.",
            ))
            .child(tick_pills(
                "policy-macos",
                &MACOS_CAPABILITIES,
                &editor.macos_capabilities,
                Tick::MacosCapability,
                cx,
            ))
            .child(area_box(
                "policy-macos-raw",
                "Raw SBPL",
                "Appended verbatim to the sandbox profile.",
                &editor.macos_raw,
                window,
                cx,
            ));
    }

    out = out.child(head(Section::Windows, "Windows", cx));
    if editor.is_open(Section::Windows) {
        out = out
            .child(label_block(
                "Capabilities",
                "Reserved. Kubiq parses it and does not apply it at spawn yet.",
            ))
            .child(tick_pills(
                "policy-windows",
                &WINDOWS_CAPABILITIES,
                &editor.windows_capabilities,
                Tick::WindowsCapability,
                cx,
            ));
    }

    out.into_any_element()
}

/// A check box and its words, the whole line clickable.
fn check_line(
    key: &'static str,
    label: &str,
    checked: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(key)
        .flex()
        .items_center()
        .gap_2()
        .cursor_pointer()
        .on_click(on_click)
        .child(check_box(id(format!("{key}-box")), checked, |_, _, _| {}))
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(theme::text())
                .child(SharedString::from(label.to_string())),
        )
        .into_any_element()
}
