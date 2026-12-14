//! The principals panel of an advanced connection — a centre tab, one per connection, opened
//! from the explorer's Admin group: "Roles" on PostgreSQL, "Logins and users" on SQL Server. What
//! follows is the PostgreSQL view, and the frame, the Pending strip, the dialogs and the confirm
//! that both engines share. SQL Server's list and detail are [`super::ms_roles`].
//!
//! Left: the role list, with its filter, *Add role* and the *Show built-in roles* box. Each row
//! names the role, says `login · N sessions` or `group · N members`, and marks a superuser
//! (danger) and an expired password (warning). Right: the selected role's detail, in four sections
//! — General (name, attributes, password, expiry, connection limit, comment), Membership (the
//! groups it is a member of, and its members), Parameters (`ALTER ROLE … SET`) and SQL (its
//! reverse-engineered DDL). Under both: the Pending strip of the panel's batch.
//!
//! Every edit is a pending change; this file draws, and every gesture is a method of [`AppState`]
//! in `app/db/roles.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState};
use gpui_component::text::TextView;

use crate::app::AppState;
use crate::state::db::changes::Slot;
use crate::state::db::db_tab_label;
use crate::state::db::roles::{
    self as roles, DbRolesTab, RoleAttr, RoleDialogKind, RoleEntry, RoleForm, RoleSection,
};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::indexed;
use crate::ui::kit::panel::{Tab, tab_strip};
use crate::ui::kit::{
    Picker, PickerStyle, badge, check_box_if, check_label, confirm_modal, elided, field,
    form_group, ghost_button, ghost_button_if, icon_button_if, loading, modal_note, modal_sized,
    primary_button, primary_button_if, section_label,
};
use crate::ui::viewer::note;

use super::table::{bar, click, eid, muted, strip};

/// The role list's width at `ui_scale = 1.0`.
pub(super) const LIST_WIDTH: f32 = 260.0;
/// A field's height at `ui_scale = 1.0`.
pub(super) const ROW_HEIGHT: f32 = 26.0;
/// The detail form's widest.
const FORM_MAX: f32 = 640.0;
/// The Pending strip's list at its tallest, before it scrolls.
const PENDING_HEIGHT: f32 = 160.0;
/// The dialogs' width.
const DIALOG_WIDTH: f32 = 420.0;

/// The widgets one Roles panel owns, built in `app/db/roles.rs` where there is a `Window`.
pub struct RolesWidgets {
    pub filter: Entity<InputState>,
    /// The General fields of the selected role.
    pub detail: Option<RoleInputs>,
    /// SQL Server: the text fields of the selected principal.
    pub ms_detail: Option<MsInputs>,
    /// The text fields of the open dialog, in its order.
    pub dialog: Vec<Entity<InputState>>,
    pub _subscriptions: Vec<Subscription>,
}

/// The General section's text fields, for the role `role`.
pub struct RoleInputs {
    pub role: String,
    pub name: Entity<InputState>,
    /// Masked. Always built empty.
    pub password: Entity<InputState>,
    pub valid_until: Entity<InputState>,
    pub limit: Entity<InputState>,
    pub comment: Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

/// SQL Server: the detail's text fields, for the principal `entry`.
pub struct MsInputs {
    pub entry: (crate::state::db::ms_principals::MsKind, String),
    /// A login's default database, or a user's default schema.
    pub text: Entity<InputState>,
    /// A SQL login's new password. Masked. Always built empty.
    pub password: Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

impl RolesWidgets {
    pub fn of(tab: &DbRolesTab) -> Option<&Self> {
        tab.widgets.as_ref()?.downcast_ref()
    }

    pub fn of_mut(tab: &mut DbRolesTab) -> Option<&mut Self> {
        tab.widgets.as_mut()?.downcast_mut()
    }
}

/// The tab: `Roles · <connection>` (SQL Server: `Logins and users · <connection>`), with a dot
/// while changes are pending.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let Some(db) = app.db(cx) else {
        return TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        };
    };
    match db.roles_tab(key) {
        Some(tab) => {
            let (title, conn) = db
                .connection(tab.conn)
                .map(|c| (principals_title(c.config.kind), c.config.name.clone()))
                .unwrap_or(("Roles", String::new()));
            TabInfo {
                label: format!("{title} \u{b7} {conn}").into(),
                dot_colour: tab.close_blocked().then(theme::warning),
                ..TabInfo::default()
            }
        }
        None => TabInfo {
            label: db_tab_label(key).into(),
            ..TabInfo::default()
        },
    }
}

/// The panel body.
pub fn render(
    app: &AppState,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = db.roles_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let Some(widgets) = RolesWidgets::of(tab) else {
        return note("Opening roles…", theme::text_faint());
    };
    let databases = db.tree.databases(tab.conn);
    // A panel whose connection left the advanced mode stays only to show its pending batch.
    let advanced = db
        .connection(tab.conn)
        .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::Principals));
    // Each engine draws its own view of its own principals.
    let body = match &tab.roles {
        Some(Ok(kubiq_db::admin::Principals::Ms(principals))) => {
            super::ms_roles::body(tab, widgets, principals, key, advanced, cx)
        }
        Some(Ok(kubiq_db::admin::Principals::Pg(_))) => div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h(px(0.))
            .child(list(tab, widgets, key, cx))
            .child(detail(tab, widgets, key, advanced, cx))
            .into_any_element(),
        Some(Err(error)) if !tab.loading() => div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .child(strip("db-roles-error", theme::danger(), error.clone()))
            .into_any_element(),
        _ => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .child(loading(
                eid("db-roles-loading", key),
                Some("Loading roles…"),
            ))
            .into_any_element(),
    };
    div()
        .id(ElementId::Name(format!("db-roles:{key}").into()))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(body)
        .children(pending(tab, key, advanced, cx))
        .children(dialog(tab, widgets, &databases, key, window, cx))
        .children(confirm(tab, key, window, cx))
        .into_any_element()
}

/// The principals panel's name on an engine.
fn principals_title(kind: kubiq_proto::db::DbKind) -> &'static str {
    match kind {
        kubiq_proto::db::DbKind::MsSql => "Logins and users",
        kubiq_proto::db::DbKind::Postgres
        | kubiq_proto::db::DbKind::MySql
        | kubiq_proto::db::DbKind::Sqlite => "Roles",
    }
}

// ── The list ────────────────────────────────────────────────────────

pub(super) fn plural(n: i64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn list(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let toolbar = bar()
        .pr_1()
        .child(
            field(theme::border(), false)
                .flex_1()
                .h_full()
                .min_w(px(0.))
                .px_2()
                .child(Input::new(&widgets.filter).appearance(false)),
        )
        .child(icon_button_if(
            eid("db-roles-refresh", key),
            IconName::RotateCw,
            "Read the roles again",
            !tab.loading(),
            click(cx, key, |this, key, _, cx| this.db_roles_reload(key, cx)),
        ))
        .child(icon_button_if(
            eid("db-roles-add", key),
            IconName::Plus,
            "Add role",
            !tab.applying(),
            click(cx, key, |this, key, window, cx| {
                this.db_roles_open_dialog(key, RoleDialogKind::NewRole, window, cx)
            }),
        ));
    let listed = tab.listed();
    let empty = listed.is_empty();
    let rows: Vec<AnyElement> = listed
        .into_iter()
        .map(|entry| row(tab, &entry, key, cx))
        .collect();
    let foot = div()
        .flex_none()
        .px_2()
        .py_1()
        .border_t(px(theme::hairline()))
        .border_color(theme::border())
        .child(check_label(
            eid("db-roles-builtin", key),
            "Show built-in roles",
            tab.show_builtin,
            true,
            click(cx, key, |this, key, _, cx| {
                this.db_roles_toggle_builtin(key, cx)
            }),
        ));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::scaled(LIST_WIDTH)))
        .h_full()
        .border_r(px(theme::hairline()))
        .border_color(theme::border())
        .child(toolbar)
        .child(
            div()
                .id(eid("db-roles-list", key))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .children(rows)
                .when(empty, |this| {
                    this.child(
                        div()
                            .p_3()
                            .text_size(theme::font(Family::Chrome, Role::Label))
                            .text_color(theme::text_faint())
                            .child("No role matches."),
                    )
                }),
        )
        .child(foot)
        .into_any_element()
}

fn row(tab: &DbRolesTab, entry: &RoleEntry, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let role = &entry.role;
    let selected = tab.pg_selected() == Some(role.name.as_str());
    let dirty = roles::role_dirty(tab.batch.pg(), entry);
    let meta = if entry.new {
        "not created yet".to_string()
    } else if role.builtin {
        "built-in".to_string()
    } else if role.login {
        format!("login \u{b7} {}", plural(role.sessions, "session"))
    } else {
        format!(
            "group \u{b7} {}",
            plural(role.members.len() as i64, "member")
        )
    };
    let name = role.name.clone();
    let id = ElementId::Name(format!("db-role:{key}:{}", role.name).into());
    div()
        .id(id.clone())
        .flex()
        .flex_col()
        .flex_none()
        .px_2()
        .py_1()
        .gap_0p5()
        .cursor_pointer()
        .border_l(px(theme::accent_edge()))
        .border_color(if selected {
            theme::accent()
        } else {
            theme::transparent()
        })
        .when(selected, |this| this.bg(theme::selected()))
        .when(!selected, |this| this.hover(|s| s.bg(theme::hover())))
        .on_click({
            let key = key.to_string();
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                this.db_roles_select(&key, &name, cx)
            })
        })
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    elided(
                        ElementId::Name(format!("db-role-name:{key}:{}", role.name).into()),
                        role.name.clone(),
                        if dirty {
                            theme::accent()
                        } else {
                            theme::text()
                        },
                        theme::font(Family::Chrome, Role::Body),
                    )
                    .font_family(theme::MONO_FONT)
                    .when(dirty, |this| this.font_weight(FontWeight::BOLD)),
                )
                .when(role.superuser, |this| {
                    this.child(badge("superuser", theme::danger()))
                })
                .when(role.expired, |this| {
                    this.child(badge("expired", theme::warning()))
                })
                .when(roles::drop_pending(tab.batch.pg(), entry), |this| {
                    this.child(badge("drop", theme::danger()))
                }),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(meta),
        )
        .into_any_element()
}

// ── The detail ──────────────────────────────────────────────────────

fn detail(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let frame = div().flex().flex_col().flex_1().min_w(px(0.)).h_full();
    let Some(entry) = tab.selected_entry() else {
        return frame
            .child(note(
                "No role selected. Pick a role, or add one with +.",
                theme::text_faint(),
            ))
            .into_any_element();
    };
    let role = &entry.role;
    let can_edit = advanced && !tab.applying() && !role.builtin;
    let dropping = roles::drop_pending(tab.batch.pg(), &entry);
    let members = roles::membership_view(tab.batch.pg(), &entry);
    let params = roles::parameters_view(tab.batch.pg(), &entry);

    let head = bar()
        .pr_2()
        .gap_2()
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(role.name.clone()),
        )
        .child(if entry.new {
            badge("new", theme::accent()).into_any_element()
        } else if role.builtin {
            badge("built-in", theme::text_muted()).into_any_element()
        } else if role.login {
            badge("can log in", theme::success()).into_any_element()
        } else {
            badge("group", theme::text_muted()).into_any_element()
        })
        .when(role.superuser, |this| {
            this.child(badge("superuser", theme::danger()))
        })
        .when(role.expired, |this| {
            this.child(badge("password expired", theme::warning()))
        })
        .child(div().flex_1())
        .when(!role.builtin, |this| {
            this.child(ghost_button_if(
                eid("db-role-drop", key),
                Some(if dropping {
                    IconName::Undo
                } else {
                    IconName::Delete
                }),
                if dropping {
                    "Keep role"
                } else if entry.new {
                    "Remove new role"
                } else {
                    "Drop role"
                },
                !tab.applying(),
                "The batch is running",
                click(cx, key, |this, key, _, cx| {
                    this.db_roles_toggle_drop(key, cx)
                }),
            ))
        });

    let labels = [
        "General".to_string(),
        format!("Membership ({})", members.len()),
        format!("Parameters ({})", params.len()),
        "SQL".to_string(),
    ];
    let active = RoleSection::ALL
        .iter()
        .position(|s| *s == tab.section)
        .unwrap_or(0);
    let select = key.to_string();
    let sections = tab_strip(
        "db-role-sections",
        labels.into_iter().map(Tab::new).collect(),
        active,
        indexed(&cx.entity(), move |this, index, _, cx| {
            let section = RoleSection::ALL.get(index).copied().unwrap_or_default();
            this.db_roles_set_section(&select, section, cx);
        }),
        None,
        None,
    );

    let body = if role.builtin && tab.section != RoleSection::Sql {
        scroller(key, builtin(&entry, key, cx))
    } else {
        match tab.section {
            RoleSection::General => scroller(key, general(tab, widgets, &entry, can_edit, key, cx)),
            RoleSection::Membership => {
                scroller(key, membership(tab, &entry, &members, can_edit, key, cx))
            }
            RoleSection::Parameters => scroller(key, parameters(&params, can_edit, key, cx)),
            RoleSection::Sql => sql(&entry, key, cx),
        }
    };
    frame
        .child(head)
        .child(sections)
        .child(body)
        .into_any_element()
}

pub(super) fn scroller(key: &str, body: Div) -> AnyElement {
    div()
        .id(eid("db-role-body", key))
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .p_4()
        .child(body.max_w(px(theme::scaled(FORM_MAX))))
        .into_any_element()
}

pub(super) fn help(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(text.into())
}

/// A labelled field: the label, the control, then any help lines under it.
pub(super) fn labelled(label: &str, control: AnyElement, notes: Vec<Div>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text_muted())
                .child(label.to_string()),
        )
        .child(control)
        .children(notes)
        .into_any_element()
}

/// A text field, drawn bold on the accent edge while its value is pending.
pub(super) fn text_box(input: &Entity<InputState>, dirty: bool) -> AnyElement {
    field(
        if dirty {
            theme::accent()
        } else {
            theme::border()
        },
        false,
    )
    .h(px(theme::scaled(ROW_HEIGHT)))
    .px_2()
    .when(dirty, |this| {
        this.font_weight(FontWeight::BOLD)
            .text_color(theme::accent())
    })
    .child(
        Input::new(input)
            .appearance(false)
            .text_size(theme::font(Family::Chrome, Role::Body)),
    )
    .into_any_element()
}

/// A value that does not edit here, in the field's shape.
pub(super) fn value_box(id: ElementId, value: String) -> AnyElement {
    field(theme::border(), false)
        .h(px(theme::scaled(ROW_HEIGHT)))
        .px_2()
        .child(elided(
            id,
            value,
            theme::text_muted(),
            theme::font(Family::Chrome, Role::Body),
        ))
        .into_any_element()
}

fn builtin(entry: &RoleEntry, key: &str, cx: &mut Context<AppState>) -> Div {
    let members = entry.role.members.iter().map(|member| {
        let name = member.clone();
        ghost_button(
            ElementId::Name(format!("db-role-member:{key}:{member}").into()),
            None,
            member.clone(),
            {
                let key = key.to_string();
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_roles_select(&key, &name, cx)
                })
            },
        )
        .into_any_element()
    });
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(help(
            "A built-in role cannot be altered. Grant it from the member's Membership section.",
        ))
        .child(section_label("Members"))
        .children(members)
}

fn general(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    entry: &RoleEntry,
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> Div {
    let batch = tab.batch.pg();
    let name = entry.role.name.clone();
    let original = if entry.new {
        RoleForm::default()
    } else {
        RoleForm::of(&entry.role)
    };
    let form = roles::form_view(batch, entry);
    let inputs = widgets
        .detail
        .as_ref()
        .filter(|inputs| inputs.role == name && can_edit);

    let mut rows: Vec<AnyElement> = Vec::new();
    rows.push(match inputs {
        Some(inputs) if !entry.new => labelled(
            "Name",
            text_box(&inputs.name, batch.has(&Slot::RoleName(name.clone()))),
            Vec::new(),
        ),
        _ => labelled(
            "Name",
            value_box(eid("db-role-name", key), roles::name_view(batch, entry)),
            Vec::new(),
        ),
    });

    let attrs = RoleAttr::ALL.iter().map(|attr| {
        let attr = *attr;
        let on = form.get(attr);
        let dirty = on != original.get(attr);
        let tab_key = key.to_string();
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(check_box_if(
                ElementId::Name(format!("db-role-attr:{key}:{}", attr.keyword()).into()),
                on,
                can_edit,
                "The role cannot be edited now",
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_roles_toggle_attr(&tab_key, attr, cx)
                }),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .font_family(theme::MONO_FONT)
                            .text_size(theme::font(Family::Chrome, Role::Label))
                            .text_color(if dirty {
                                theme::accent()
                            } else {
                                theme::text()
                            })
                            .when(dirty, |this| this.font_weight(FontWeight::BOLD))
                            .child(attr.keyword()),
                    )
                    .child(help(attr.help())),
            )
            .into_any_element()
    });
    let mut attr_rows: Vec<AnyElement> = attrs.collect();
    if form.superuser && !original.superuser {
        attr_rows.push(
            help("SUPERUSER skips every permission check, row-level security included.")
                .text_color(theme::warning())
                .into_any_element(),
        );
    }
    rows.push(form_group("Attributes", attr_rows));

    let mut login_rows: Vec<AnyElement> = Vec::new();
    match inputs {
        Some(inputs) => {
            login_rows.push(labelled(
                if entry.new {
                    "Password"
                } else {
                    "New password"
                },
                text_box(&inputs.password, roles::password_pending(batch, entry)),
                vec![help(
                    "Sent once to the host as a secret. The SQL preview shows 'xxxxxx'.",
                )],
            ));
            let mut valid_notes = vec![help("Empty means it never expires.")];
            if entry.role.expired {
                valid_notes.insert(
                    0,
                    help("Expired. Password logins fail until the date moves or is cleared.")
                        .text_color(theme::warning()),
                );
            }
            login_rows.push(labelled(
                "Password valid until",
                text_box(
                    &inputs.valid_until,
                    form.valid_until != original.valid_until,
                ),
                valid_notes,
            ));
            let mut limit_notes = vec![help(if entry.role.sessions > 0 {
                format!(
                    "-1 means no limit. {} open now.",
                    plural(entry.role.sessions, "session")
                )
            } else {
                "-1 means no limit.".to_string()
            })];
            if let Some(error) = &tab.limit_error {
                limit_notes.push(help(error.clone()).text_color(theme::danger()));
            }
            login_rows.push(labelled(
                "Connection limit",
                text_box(
                    &inputs.limit,
                    form.connection_limit != original.connection_limit,
                ),
                limit_notes,
            ));
            login_rows.push(labelled(
                "Comment",
                text_box(&inputs.comment, batch.has(&Slot::RoleComment(name.clone()))),
                Vec::new(),
            ));
        }
        None => {
            login_rows.push(labelled(
                "Password valid until",
                value_box(
                    eid("db-role-valid", key),
                    form.valid_until.clone().unwrap_or_else(|| "never".into()),
                ),
                Vec::new(),
            ));
            login_rows.push(labelled(
                "Connection limit",
                value_box(eid("db-role-limit", key), form.connection_limit.to_string()),
                Vec::new(),
            ));
            login_rows.push(labelled(
                "Comment",
                value_box(
                    eid("db-role-comment", key),
                    roles::comment_view(batch, entry).unwrap_or_default(),
                ),
                Vec::new(),
            ));
        }
    }
    if !form.login {
        login_rows.insert(
            0,
            help("Password, expiry and connection limit apply to roles with LOGIN.")
                .into_any_element(),
        );
    }
    rows.push(form_group("Login", login_rows));
    div().flex().flex_col().gap_4().children(rows)
}

fn membership(
    tab: &DbRolesTab,
    entry: &RoleEntry,
    members: &[roles::MemberRow],
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> Div {
    let entity = cx.entity();
    let rows = members.iter().map(|m| {
        let (group, admin_group) = (m.group.clone(), m.group.clone());
        let (k1, k2) = (key.to_string(), key.to_string());
        let pending = m.added || m.revoked || m.admin_added || m.admin_revoked;
        let colour = if m.revoked || m.admin_revoked {
            theme::danger()
        } else if pending {
            theme::accent()
        } else {
            theme::text()
        };
        // A held admin option is taken back alone, with REVOKE ADMIN OPTION FOR.
        let admin_editable = can_edit && !m.revoked;
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .h(px(theme::scaled(ROW_HEIGHT)))
            .child(
                elided(
                    ElementId::Name(format!("db-role-group:{key}:{}", m.group).into()),
                    m.group.clone(),
                    colour,
                    theme::font(Family::Chrome, Role::Body),
                )
                .font_family(theme::MONO_FONT)
                .when(pending, |this| this.font_weight(FontWeight::BOLD)),
            )
            .when(m.revoked, |this| {
                this.child(badge("revoke", theme::danger()))
            })
            .when(m.admin_revoked, |this| {
                this.child(badge("revoke admin", theme::danger()))
            })
            .child(check_box_if(
                ElementId::Name(format!("db-role-admin:{key}:{}", m.group).into()),
                m.admin,
                admin_editable,
                "The membership cannot be edited now",
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_roles_toggle_member_admin(&k1, &admin_group, cx)
                }),
            ))
            .child(muted("ADMIN"))
            .child(icon_button_if(
                ElementId::Name(format!("db-role-unmember:{key}:{}", m.group).into()),
                if m.revoked {
                    IconName::Undo
                } else {
                    IconName::Close
                },
                if m.revoked {
                    format!("Keep the membership in {}", m.group)
                } else {
                    format!("Remove from {}", m.group)
                },
                can_edit,
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_roles_toggle_member(&k2, &group, cx)
                }),
            ))
            .into_any_element()
    });
    let mut member_of: Vec<AnyElement> = rows.collect();
    if member_of.is_empty() {
        member_of.push(help("Not a member of any role.").into_any_element());
    }
    // The "Add to" choice: every other role it is not a member of yet.
    let taken: Vec<&str> = members.iter().map(|m| m.group.as_str()).collect();
    let candidates: Vec<String> = tab
        .names()
        .into_iter()
        .filter(|n| *n != entry.role.name && !taken.contains(&n.as_str()))
        .collect();
    if can_edit && !candidates.is_empty() {
        let (toggle, pick, dismiss, admin) = (
            key.to_string(),
            key.to_string(),
            key.to_string(),
            key.to_string(),
        );
        let picked = candidates.clone();
        let picker = Picker::new(eid("db-role-add-member", key), "Add to…")
            .style(PickerStyle::Field)
            .items(candidates.iter())
            .open(tab.member_menu)
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_roles_toggle_member_menu(&toggle, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                if let Some(group) = picked.get(index) {
                    this.db_roles_add_member(&pick, group.clone(), cx);
                }
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_roles_close_member_menu(&dismiss, cx)
            }));
        member_of.push(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_3()
                .child(div().w(px(theme::scaled(240.))).child(picker))
                .child(check_label(
                    eid("db-role-add-admin", key),
                    "With admin option",
                    tab.member_admin,
                    true,
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_roles_toggle_new_admin(&admin, cx)
                    }),
                ))
                .into_any_element(),
        );
    }
    member_of.push(help("ADMIN lets this role grant the membership to others.").into_any_element());

    let mut member_rows: Vec<AnyElement> = entry
        .role
        .members
        .iter()
        .map(|member| {
            let name = member.clone();
            let key = key.to_string();
            ghost_button(
                ElementId::Name(format!("db-role-member:{key}:{member}").into()),
                None,
                member.clone(),
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_roles_select(&key, &name, cx)
                }),
            )
            .into_any_element()
        })
        .collect();
    if member_rows.is_empty() {
        member_rows.push(help("No role is a member of this one.").into_any_element());
    } else {
        member_rows
            .push(help("Change a member's options from the member's own role.").into_any_element());
    }
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(form_group("Member of", member_of))
        .when(!entry.new, |this| {
            this.child(form_group(
                &format!("Members of {}", entry.role.name),
                member_rows,
            ))
        })
}

fn parameters(
    params: &[roles::ParamRow],
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> Div {
    let mut rows: Vec<AnyElement> = params
        .iter()
        .map(|p| {
            let name = p.name.clone();
            let database = p.database.clone();
            let scope = p.database.as_deref().unwrap_or("*");
            let tab_key = key.to_string();
            let pending = p.set || p.reset;
            let colour = if p.reset {
                theme::danger()
            } else if p.set {
                theme::accent()
            } else {
                theme::text()
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(theme::scaled(ROW_HEIGHT)))
                .font_family(theme::MONO_FONT)
                .child(
                    elided(
                        ElementId::Name(format!("db-role-param:{key}:{scope}:{}", p.name).into()),
                        format!("{} = {}", p.name, p.value),
                        colour,
                        theme::font(Family::Chrome, Role::Body),
                    )
                    .when(pending, |this| this.font_weight(FontWeight::BOLD)),
                )
                .when_some(p.database.clone(), |this, db| {
                    this.child(badge(&format!("in {db}"), theme::text_muted()))
                })
                .when(p.reset, |this| this.child(badge("reset", theme::danger())))
                .child(icon_button_if(
                    ElementId::Name(format!("db-role-unparam:{key}:{scope}:{}", p.name).into()),
                    if p.reset {
                        IconName::Undo
                    } else {
                        IconName::Close
                    },
                    if p.reset {
                        format!("Keep {}", p.name)
                    } else {
                        format!("Reset {}", p.name)
                    },
                    can_edit,
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_roles_toggle_param(&tab_key, &name, database.clone(), cx)
                    }),
                ))
                .into_any_element()
        })
        .collect();
    if rows.is_empty() {
        rows.push(
            help("No parameter is set for this role. Sessions use the server defaults.")
                .into_any_element(),
        );
    }
    rows.push(
        div()
            .flex()
            .child(ghost_button_if(
                eid("db-role-add-param", key),
                Some(IconName::Plus),
                "Add parameter",
                can_edit,
                "The role cannot be edited now",
                click(cx, key, |this, key, window, cx| {
                    this.db_roles_open_dialog(key, RoleDialogKind::AddParameter, window, cx)
                }),
            ))
            .into_any_element(),
    );
    rows.push(
        help("New sessions pick up a change. Open sessions keep their values.").into_any_element(),
    );
    div().flex().flex_col().gap_2().children(rows)
}

fn sql(entry: &RoleEntry, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let ddl = roles::role_ddl(&entry.role);
    let toolbar = bar()
        .child(ghost_button(
            eid("db-role-ddl-copy", key),
            Some(IconName::Copy),
            "Copy",
            click(cx, key, |this, key, _, cx| this.db_roles_copy_ddl(key, cx)),
        ))
        .child(ghost_button(
            eid("db-role-ddl-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| {
                this.db_roles_ddl_to_sql(key, cx)
            }),
        ))
        .child(div().flex_1())
        .child(
            muted(if entry.new {
                "The role as created · passwords are never shown"
            } else {
                "Reverse-engineered · read-only · passwords are never shown"
            })
            .pr_2(),
        );
    let longest = ddl.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    let source = format!("{fence}sql\n{ddl}\n{fence}\n");
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(toolbar)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_hidden()
                .child(
                    TextView::markdown(eid("db-role-ddl", key), source)
                        .text_size(theme::font(Family::Content, Role::Meta))
                        .p_4()
                        .scrollable(true)
                        .selectable(true),
                ),
        )
        .into_any_element()
}

// ── The pending strip, the dialogs and the confirm ──────────────────

fn pending(
    tab: &DbRolesTab,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let batch = tab.pending();
    if batch.is_empty() && tab.batch_error.is_none() {
        return None;
    }
    let busy = tab.applying();
    let n = batch.len();
    let blocked = batch.render_error();
    let header = bar()
        .child(section_label(&format!("Pending ({n})")))
        .child(div().flex_1())
        .when(busy, |this| this.child(muted("Applying…").pr_2()))
        .child(ghost_button(
            eid("db-roles-copy", key),
            Some(IconName::Copy),
            "Copy SQL",
            click(cx, key, |this, key, _, cx| this.db_roles_copy_sql(key, cx)),
        ))
        .child(ghost_button(
            eid("db-roles-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| this.db_roles_to_sql(key, cx)),
        ))
        .child(ghost_button_if(
            eid("db-roles-discard", key),
            Some(IconName::Undo),
            "Discard",
            !busy && n > 0,
            "Nothing to discard while the batch runs",
            click(cx, key, |this, key, _, cx| this.db_roles_discard(key, cx)),
        ))
        .child(primary_button_if(
            eid("db-roles-apply", key),
            Some(IconName::Check),
            "Apply",
            advanced && !busy && n > 0 && blocked.is_none(),
            match &blocked {
                _ if !advanced => "The advanced mode is off for this connection".to_string(),
                Some(error) => format!("Cannot apply: {error}"),
                None => "The batch is running".to_string(),
            },
            click(cx, key, |this, key, _, cx| this.db_roles_apply(key, cx)),
        ));
    let blocks = batch.preview().into_iter().map(|(index, lines)| {
        let (text, error) = match lines {
            Ok(lines) => (lines.join("\n"), false),
            Err(error) => (format!("-- {error}"), true),
        };
        div()
            .flex()
            .flex_row()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_color(if error {
                        theme::danger()
                    } else {
                        theme::text()
                    })
                    .child(SharedString::from(text)),
            )
            .child(icon_button_if(
                ElementId::Name(format!("db-roles-remove:{key}:{index}").into()),
                IconName::Close,
                "Remove this change",
                !busy,
                {
                    let key = key.to_string();
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_roles_remove(&key, index, cx)
                    })
                },
            ))
            .into_any_element()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t(px(theme::hairline()))
            .border_color(theme::border())
            .child(header)
            .when_some(tab.batch_error.clone(), |this, error| {
                this.child(strip("db-roles-batch-error", theme::danger(), error))
            })
            .child(
                div()
                    .id(eid("db-roles-pending", key))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(theme::scaled(PENDING_HEIGHT)))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .bg(theme::surface_raised())
                    .font_family(theme::MONO_FONT)
                    .text_size(theme::font(Family::Content, Role::Body))
                    .children(blocks),
            )
            .into_any_element(),
    )
}

fn confirm(
    tab: &DbRolesTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if !tab.confirm_apply {
        return None;
    }
    let targets = tab.pending().destructive_targets().join(", ");
    let scope = if tab.ms_principals().is_some() {
        "A login belongs to the whole server."
    } else {
        "A role belongs to the whole server."
    };
    let (yes, no) = (key.to_string(), key.to_string());
    Some(confirm_modal(
        "db-roles-confirm",
        "Apply changes",
        &format!(
            "The batch drops or revokes: {targets}. {scope} This cannot be undone from here. Apply?"
        ),
        "Apply",
        true,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_roles_confirm(&yes, true, cx)
        }),
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_roles_confirm(&no, false, cx)
        }),
        window,
    ))
}

fn dialog(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    databases: &[String],
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let dialog = tab.dialog.as_ref()?;
    let input = |ix: usize, label: &'static str| -> AnyElement {
        let Some(state) = widgets.dialog.get(ix) else {
            return div().into_any_element();
        };
        labelled(
            label,
            field(theme::border(), false)
                .h(px(30.))
                .px_2()
                .child(
                    Input::new(state)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                )
                .into_any_element(),
            Vec::new(),
        )
    };
    let rows: Vec<AnyElement> = match dialog.kind {
        RoleDialogKind::NewRole => vec![form_group(
            "Role",
            vec![
                input(0, "Name"),
                check_label(
                    "db-roles-dialog-login",
                    "LOGIN (can connect)",
                    dialog.flag,
                    true,
                    click(cx, key, |this, key, _, cx| {
                        this.db_roles_dialog_flag(key, cx)
                    }),
                )
                .into_any_element(),
            ],
        )],
        RoleDialogKind::AddParameter => {
            // The database choice: every database first, then the connection's databases.
            let mut items = vec!["All databases".to_string()];
            items.extend(databases.iter().cloned());
            let entity = cx.entity();
            let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
            let picked = databases.to_vec();
            let picker = Picker::new(
                "db-roles-dialog-db",
                dialog.database.clone().unwrap_or_else(|| items[0].clone()),
            )
            .style(PickerStyle::Field)
            .items(items.iter())
            .open(dialog.db_menu)
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_roles_toggle_db_menu(&toggle, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                let database = index.checked_sub(1).and_then(|i| picked.get(i).cloned());
                this.db_roles_pick_db(&pick, database, cx);
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_roles_toggle_db_menu(&dismiss, cx)
            }));
            vec![form_group(
                "Parameter",
                vec![
                    input(0, "Name"),
                    input(1, "Value"),
                    labelled("Database", picker.into_any_element(), Vec::new()),
                ],
            )]
        }
        RoleDialogKind::NewLogin => vec![
            form_group(
                "Login",
                vec![
                    input(0, "Name (a Windows login: DOMAIN\\name)"),
                    check_label(
                        "db-roles-dialog-windows",
                        "From Windows (no password)",
                        dialog.flag,
                        true,
                        click(cx, key, |this, key, _, cx| {
                            this.db_roles_dialog_flag(key, cx)
                        }),
                    )
                    .into_any_element(),
                ],
            ),
            form_group(
                "Options",
                vec![
                    input(1, "Password (a SQL login)"),
                    input(2, "Default database (empty: master)"),
                ],
            ),
        ],
        RoleDialogKind::NewUser => vec![form_group(
            "User",
            vec![
                input(0, "Name"),
                input(1, "Login (empty: without login)"),
                input(2, "Default schema (empty: dbo)"),
            ],
        )],
        RoleDialogKind::NewServerRole => vec![form_group("Server role", vec![input(0, "Name")])],
        RoleDialogKind::NewDatabaseRole => {
            vec![form_group("Database role", vec![input(0, "Name")])]
        }
    };
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_2()
        .children(rows)
        .when_some(dialog.error.clone(), |this, error| {
            this.child(help(error).text_color(theme::danger()))
        })
        .child(modal_note(match dialog.kind {
            RoleDialogKind::NewRole => {
                "The role is pending until Apply. Set its attributes and password in General."
            }
            RoleDialogKind::AddParameter
            | RoleDialogKind::NewServerRole
            | RoleDialogKind::NewDatabaseRole => "The change is pending until Apply.",
            RoleDialogKind::NewLogin => {
                "The login is pending until Apply. The preview never shows the password."
            }
            RoleDialogKind::NewUser => {
                "The user is pending until Apply. Set its roles in the detail."
            }
        }))
        .into_any_element();
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "db-roles-dialog-cancel",
            None,
            "Cancel",
            click(cx, key, |this, key, _, cx| {
                this.db_roles_close_dialog(key, cx)
            }),
        ))
        .child(primary_button(
            "db-roles-dialog-save",
            None,
            "Add to pending",
            click(cx, key, |this, key, _, cx| {
                this.db_roles_dialog_save(key, cx)
            }),
        ))
        .into_any_element();
    let close = key.to_string();
    Some(modal_sized(
        "db-roles-dialog",
        theme::accent(),
        theme::scaled(DIALOG_WIDTH),
        None,
        dialog.kind.title(),
        None,
        body,
        footer,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_roles_close_dialog(&close, cx)
        }),
        window,
    ))
}
