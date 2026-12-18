//! The application settings' "Execution" section: the execution model instances (a list page
//! with a drill-in editor, `D238`) and the default instance of each channel.
//!
//! The host owns the kinds, the instances and the bindings, and lists them in one snapshot
//! (`kubiq_proto::exec`). This page never resolves an instance itself. Registered the way the
//! Cells page is: a contribution to the settings container, with no container module touched.

use gpui::{AnyElement, Context, ElementId, IntoElement, ParentElement, Styled, Window, div, px};
use gpui_component::{Icon, IconName};
use kubiq_proto::exec::{Channel, EnvSource, ExecInstance, ExecSnapshot};

use crate::app::AppState;
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier, register,
};
use crate::ext::{Registry, ids};
use crate::state::MenuId;
use crate::state::exec::ExecEditor;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    ListHeader, Picker, PickerStyle, RowAction, Status, Width, banner, choice_group,
    delete_control, detail_footer, detail_page, form_group, ghost_button, inline_confirm,
    label_block, list_row, loading, primary_button, record_list, row_action, section_bar,
    section_label, section_page, setting_row, text_field, text_field_with, type_tag,
};
use crate::ui::{handler, indexed};

pub fn register_section(reg: &mut Registry<SettingsSectionSpec>) {
    register(
        reg,
        SettingsSectionSpec {
            id: ids::EXECUTION,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_SYSTEM,
            label: "Execution",
            icon: || Icon::new(IconName::SquareTerminal),
            gate: SectionGate::Always,
            tier: Tier::Stable,
            keywords: &[
                "execution",
                "execution model",
                "instances",
                "environment",
                "variables",
                "login shell",
                "channels",
                "run as",
            ],
            on_show: Some(AppState::on_show_exec),
            render: section,
        },
    );
}

fn id(text: impl Into<gpui::SharedString>) -> ElementId {
    ElementId::Name(text.into())
}

fn meta(text: impl Into<gpui::SharedString>, colour: gpui::Rgba) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(colour)
        .child(text.into())
        .into_any_element()
}

fn source_label(source: EnvSource) -> &'static str {
    match source {
        EnvSource::App => "Kubiq environment",
        EnvSource::LoginShell => "Login shell",
    }
}

fn error_banner(app: &AppState, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let error = app.workbench.exec.error.as_ref()?;
    Some(banner(
        "exec-error",
        Status::Error,
        error,
        Some(Box::new(
            cx.listener(|this, _, _, cx| this.dismiss_exec_error(cx)),
        )),
    ))
}

fn section(ctx: &SectionCtx<'_>, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let app = ctx.app;
    match (&app.workbench.exec.editor, &app.workbench.exec.snapshot) {
        (Some(editor), Some(snapshot)) => editor_page(app, snapshot, editor, window, cx),
        _ => list_page(app, cx),
    }
}

// ── The list ────────────────────────────────────────────────────────

fn list_page(app: &AppState, cx: &mut Context<AppState>) -> AnyElement {
    let snapshot = app.workbench.exec.snapshot.as_ref();
    let add = primary_button(
        "exec-add",
        Some(IconName::Plus),
        "Add instance",
        cx.listener(|this, _, window, cx| this.open_exec_editor(None, window, cx)),
    )
    .into_any_element();
    let bar = section_bar("exec", "Execution", None, None, None, snapshot.map(|_| add));
    let mut body = Vec::new();
    body.extend(error_banner(app, cx));
    body.push(meta(
        "How Kubiq starts the processes of each channel. An instance is a kind plus the \
         environment its processes start from.",
        theme::text_muted(),
    ));
    let Some(snapshot) = snapshot else {
        body.push(loading("exec-loading", Some("Loading execution models")).into_any_element());
        return section_page("exec", bar, body);
    };

    let rows = snapshot
        .instances
        .iter()
        .map(|instance| instance_row(snapshot, instance, cx))
        .collect();
    body.push(record_list(
        "exec-instances",
        ListHeader {
            title: "Instances".into(),
            count: snapshot.instances.len(),
            filter: None,
            add: None,
        },
        rows,
        meta("No instances.", theme::text_faint()),
    ));
    body.push(channels(app, snapshot, cx));
    section_page("exec", bar, body)
}

fn kind_label(snapshot: &ExecSnapshot, kind: &str) -> String {
    snapshot
        .kinds
        .iter()
        .find(|info| info.kind == kind)
        .map(|info| info.label.clone())
        .unwrap_or_else(|| format!("{kind} (not in this build)"))
}

fn instance_row(
    snapshot: &ExecSnapshot,
    instance: &ExecInstance,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = instance.name.clone();
    let vars = match instance.vars.len() {
        0 => "no variables".to_string(),
        1 => "1 variable".to_string(),
        n => format!("{n} variables"),
    };
    let detail = format!(
        "{} \u{b7} {} \u{b7} {vars}",
        kind_label(snapshot, &instance.kind),
        source_label(instance.source)
    );
    let chips = if instance.is_default() {
        vec![type_tag("Default")]
    } else {
        Vec::new()
    };
    let edit = row_action(
        id(format!("exec-{name}-edit")),
        RowAction::Edit,
        cx.listener(move |this, _, window, cx| {
            this.open_exec_editor(Some(name.clone()), window, cx)
        }),
    )
    .into_any_element();
    list_row(
        id(format!("exec-row-{}", instance.name)),
        &instance.name,
        &detail,
        chips,
        vec![edit],
    )
}

/// The channel table: one instance picker per channel. Agents follow the Isolation setting.
fn channels(app: &AppState, snapshot: &ExecSnapshot, cx: &mut Context<AppState>) -> AnyElement {
    let view = cx.entity();
    let names: Vec<String> = snapshot
        .instances
        .iter()
        .map(|instance| instance.name.clone())
        .collect();
    let mut rows: Vec<AnyElement> = vec![
        div()
            .pt_3()
            .child(section_label("Channels"))
            .into_any_element(),
    ];
    for (index, channel) in Channel::ALL.iter().copied().enumerate() {
        if channel.follows_isolation() {
            let model = if app.workbench.settings.host.isolate_agents {
                "isolated"
            } else {
                "user"
            };
            rows.push(setting_row(
                channel.label(),
                "Follows the Isolation setting.",
                type_tag(model),
            ));
            continue;
        }
        let Some(bound) = snapshot
            .bindings
            .iter()
            .find(|binding| binding.channel == channel)
        else {
            continue;
        };
        // An instance whose kind cannot serve this channel is listed and greyed out.
        let unfit: Vec<usize> = snapshot
            .instances
            .iter()
            .enumerate()
            .filter(|(_, instance)| {
                !snapshot
                    .kinds
                    .iter()
                    .find(|info| info.kind == instance.kind)
                    .is_some_and(|info| {
                        info.unavailable.is_none() && info.capabilities.fits(channel)
                    })
            })
            .map(|(ix, _)| ix)
            .collect();
        let picks = names.clone();
        let picker = Picker::new(id(format!("exec-channel-{index}")), bound.instance.clone())
            .above_modal()
            .style(PickerStyle::Field)
            .items(names.iter())
            .selected(
                names
                    .iter()
                    .position(|name| *name == bound.instance)
                    .unwrap_or(0),
            )
            .disabled(unfit)
            .open(app.workbench.open_menu == Some(MenuId::ExecChannel(index)))
            .on_toggle(handler(&view, move |this, _, cx| {
                this.open_menu(MenuId::ExecChannel(index), cx)
            }))
            .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
            .on_pick(indexed(&view, move |this, pick, _, cx| {
                this.close_menu(cx);
                if let Some(name) = picks.get(pick) {
                    this.set_exec_binding(channel, name.clone(), cx);
                }
            }));
        rows.push(setting_row(
            channel.label(),
            if channel.pty() {
                "Runs on a terminal."
            } else {
                "Runs on pipes."
            },
            div()
                .w(px(theme::SETTINGS_CONTROL_WIDTH))
                .child(picker)
                .into_any_element(),
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(rows)
        .into_any_element()
}

// ── The editor ──────────────────────────────────────────────────────

fn editor_page(
    app: &AppState,
    snapshot: &ExecSnapshot,
    editor: &ExecEditor,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let name = editor.name.read(cx).value().trim().to_string();
    let crumb = match &editor.replaces {
        Some(old) => old.clone(),
        None => "New instance".to_string(),
    };
    let detail = &app.workbench.settings.detail;
    let view = cx.entity();
    let banner = if detail.confirm_back {
        Some(inline_confirm(
            "exec-detail-discard",
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(|this, _, _, cx| this.close_exec_editor(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        ))
    } else {
        error_banner(app, cx)
    };
    let delete = (editor.replaces.is_some() && !editor.is_default()).then(|| {
        delete_control(
            "exec-detail",
            "this instance",
            detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(|this, _, _, cx| this.delete_exec_instance(cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let (ready, reason) = if editor.saving {
        (false, "Saving.")
    } else if name.is_empty() {
        (false, "Name the instance first.")
    } else {
        (true, "")
    };
    let footer = detail_footer(
        "exec-detail",
        ready,
        reason,
        delete,
        cx.listener(|this, _, _, cx| this.close_exec_editor(cx)),
        cx.listener(|this, _, _, cx| this.save_exec_editor(cx)),
    );

    let default = editor.is_default();
    let name_field = text_field_with(
        "exec-detail-name",
        &editor.name,
        Width::Fill,
        window,
        cx,
        move |input| if default { input.disabled(true) } else { input },
    )
    .into_any_element();
    let identity = form_group(
        "Instance",
        vec![
            labelled(
                "Name",
                if default {
                    "The default instance keeps its name."
                } else {
                    "A channel, a project or an item picks the instance by it."
                },
                name_field,
            ),
            labelled("Kind", "How a launch is wrapped.", {
                type_tag(&kind_label(snapshot, &editor.kind))
            }),
        ],
    );
    let selected = match editor.source {
        EnvSource::App => 0,
        EnvSource::LoginShell => 1,
    };
    let source = choice_group(
        "exec-detail-source",
        &[
            (
                "Kubiq environment",
                Some("Kubiq's own environment, with the login shell's PATH."),
            ),
            (
                "Login shell",
                Some("The environment a new terminal window gets, read once per start."),
            ),
        ],
        selected,
        true,
        move |pick, _, cx| {
            let source = if pick == 1 {
                EnvSource::LoginShell
            } else {
                EnvSource::App
            };
            view.update(cx, |this, cx| this.set_exec_source(source, cx));
        },
    )
    .into_any_element();
    let environment = form_group(
        "Environment",
        vec![
            labelled(
                "Source",
                "Where the inherited environment comes from.",
                source,
            ),
            vars_block(editor, window, cx),
        ],
    );

    let view = cx.entity();
    detail_page(
        "exec-detail",
        &["Execution", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.exec_editor_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_exec_editor(cx);
                }
            })
        },
        banner,
        vec![identity, environment],
        footer,
    )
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

/// The instance's variables: name and value rows.
fn vars_block(editor: &ExecEditor, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let rows = editor.vars.iter().enumerate().map(|(index, row)| {
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(text_field(
                id(format!("exec-var-{index}-key")),
                &row.key,
                Width::Fixed(px(160.)),
                window,
                cx,
            ))
            .child(text_field(
                id(format!("exec-var-{index}-value")),
                &row.value,
                Width::Grow,
                window,
                cx,
            ))
            .child(
                row_action(
                    id(format!("exec-var-{index}-remove")),
                    RowAction::Delete,
                    cx.listener(move |this, _, _, cx| this.exec_remove_var(index, cx)),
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
            "Variables",
            "Set for every process of this instance, over the inherited environment.",
        ))
        .children(rows)
        .child(div().child(ghost_button(
            "exec-var-add",
            Some(IconName::Plus),
            "Add variable",
            cx.listener(|this, _, window, cx| this.exec_add_var(window, cx)),
        )))
        .into_any_element()
}
