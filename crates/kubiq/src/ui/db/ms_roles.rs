//! The Logins and users panel of a SQL Server connection: its list and its detail. The frame,
//! the Pending strip, the add dialogs and the confirm are the Roles panel's
//! ([`super::roles`]).
//!
//! Left: the list, in two groups. **Server**: the logins (type and default database, a
//! disabled login marked) and the server roles (fixed or not, with their member counts).
//! **Database**: the users of the connection's database (their login, an orphaned user marked)
//! and its roles. Each sub-group has its own Add. Right: the selected principal. A login shows
//! its type, default database, enabled state, password policy, a new password and its server
//! roles. A user shows its login (with *Map to login* for an orphan), its default schema and its
//! database roles. A role shows its members, with *Add member*.
//!
//! A user whose login the session cannot see, when it cannot see every login, shows its orphan
//! state as unknown and offers no *Map to login*. On Azure SQL Database the host reads no logins
//! and no server roles, and the Server group says why.
//!
//! Every edit is a pending change; this file draws, and every gesture is a method of
//! [`AppState`] in `app/db/ms_roles.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, ElementId, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::IconName;
use gpui_component::input::Input;
use kubiq_db::mssql::{MsLoginType, MsPrincipals};

use crate::app::AppState;
use crate::state::db::ms_principals::{self as ms, LoginFlag, MemberCell, MsEntry, MsKind};
use crate::state::db::roles::{DbRolesTab, RoleDialogKind};
use crate::theme::{self, Family, Role};
use crate::ui::indexed;
use crate::ui::kit::{
    Picker, PickerStyle, badge, check_box_if, check_label, elided, field, form_group,
    ghost_button_if, icon_button_if, section_label,
};
use crate::ui::viewer::note;

use super::roles::{
    LIST_WIDTH, ROW_HEIGHT, RolesWidgets, help, labelled, scroller, text_box, value_box,
};
use super::table::{bar, click, eid, muted};

/// The list and the detail.
pub(super) fn body(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    p: &MsPrincipals,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_h(px(0.))
        .child(list(tab, widgets, p, key, cx))
        .child(detail(tab, widgets, p, key, advanced, cx))
        .into_any_element()
}

// ── The list ────────────────────────────────────────────────────────

/// A sub-group's heading with its Add.
fn heading(
    title: &'static str,
    tip: &'static str,
    kind: RoleDialogKind,
    enabled: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .flex_none()
        .pl_2()
        .h(px(theme::scaled(ROW_HEIGHT)))
        .bg(theme::surface())
        .child(div().flex_1().child(section_label(title)))
        .child(icon_button_if(
            ElementId::Name(format!("db-ms-add:{key}:{title}").into()),
            IconName::Plus,
            tip,
            enabled,
            click(cx, key, move |this, key, window, cx| {
                this.db_roles_open_dialog(key, kind, window, cx)
            }),
        ))
        .into_any_element()
}

fn list(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    p: &MsPrincipals,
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
            "Read the logins and users again",
            !tab.loading(),
            click(cx, key, |this, key, _, cx| this.db_roles_reload(key, cx)),
        ));
    let listed = tab.ms_listed();
    let can_add = !tab.applying();
    let groups = [
        (
            MsKind::Login,
            "Logins",
            "Add login",
            RoleDialogKind::NewLogin,
        ),
        (
            MsKind::ServerRole,
            "Server roles",
            "Add server role",
            RoleDialogKind::NewServerRole,
        ),
        (MsKind::User, "Users", "Add user", RoleDialogKind::NewUser),
        (
            MsKind::DatabaseRole,
            "Database roles",
            "Add database role",
            RoleDialogKind::NewDatabaseRole,
        ),
    ];
    let mut rows: Vec<AnyElement> = Vec::new();
    for (kind, title, tip, dialog) in groups {
        if kind == MsKind::Login {
            rows.push(group_title("Server".to_string()));
        }
        // Azure SQL Database shows a user database no logins: they are managed in master
        if kind.server() && p.logins_hidden {
            if kind == MsKind::Login {
                rows.push(
                    help(
                        "Logins and server roles not shown: Azure SQL Database manages them in \
                         the master database. Connect to master to edit them.",
                    )
                    .px_2()
                    .into_any_element(),
                );
            }
            continue;
        }
        if kind == MsKind::User {
            rows.push(group_title(format!("Database {}", p.database)));
        }
        rows.push(heading(title, tip, dialog, can_add, key, cx));
        rows.extend(
            listed
                .iter()
                .filter(|e| e.kind == kind)
                .map(|entry| row(tab, entry, key, cx)),
        );
    }
    let foot = div()
        .flex_none()
        .px_2()
        .py_1()
        .border_t(px(theme::hairline()))
        .border_color(theme::border())
        .child(check_label(
            eid("db-roles-builtin", key),
            "Show built-in principals",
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
        .child(crate::ui::kit::scroll_area(
            div()
                .id(eid("db-roles-list", key))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .children(rows),
        ))
        .child(foot)
        .into_any_element()
}

/// The title of the Server or the Database group.
fn group_title(title: String) -> AnyElement {
    div()
        .px_2()
        .pt_2()
        .pb_1()
        .text_size(theme::font(Family::Chrome, Role::Label))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(title)
        .into_any_element()
}

fn row(tab: &DbRolesTab, entry: &MsEntry, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let selected = tab.ms_selected() == Some((entry.kind, entry.name.as_str()));
    let dirty = ms::dirty(tab.batch.ms(), entry);
    let (kind, name) = (entry.kind, entry.name.clone());
    let id = format!("db-ms-row:{key}:{:?}:{}", entry.kind, entry.name);
    div()
        .id(ElementId::Name(id.clone().into()))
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
                this.db_ms_roles_select(&key, kind, &name, cx)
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
                        ElementId::Name(format!("{id}:name").into()),
                        entry.name.clone(),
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
                .when(entry.disabled, |this| {
                    this.child(badge("disabled", theme::warning()))
                })
                .when(entry.orphaned, |this| {
                    this.child(badge("orphaned", theme::warning()))
                })
                .when(ms::drop_pending(tab.batch.ms(), entry), |this| {
                    this.child(badge("drop", theme::danger()))
                }),
        )
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_faint())
                .child(entry.meta.clone()),
        )
        .into_any_element()
}

// ── The detail ──────────────────────────────────────────────────────

fn detail(
    tab: &DbRolesTab,
    widgets: &RolesWidgets,
    p: &MsPrincipals,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let frame = div().flex().flex_col().flex_1().min_w(px(0.)).h_full();
    let Some(entry) = tab.ms_selected_entry() else {
        return frame
            .child(note(
                "No principal selected. Pick one, or add one with +.",
                theme::text_faint(),
            ))
            .into_any_element();
    };
    let can_edit = advanced && !tab.applying() && !entry.builtin;
    let dropping = ms::drop_pending(tab.batch.ms(), &entry);
    let head = bar()
        .pr_2()
        .gap_2()
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(entry.name.clone()),
        )
        .child(badge(entry.kind.noun(), theme::text_muted()))
        .when(entry.new, |this| this.child(badge("new", theme::accent())))
        .when(entry.builtin, |this| {
            this.child(badge("built-in", theme::text_muted()))
        })
        .when(entry.fixed, |this| {
            this.child(badge("fixed", theme::text_muted()))
        })
        .child(div().flex_1())
        .when(!entry.builtin && !entry.fixed, |this| {
            let noun = entry.kind.noun();
            this.child(ghost_button_if(
                eid("db-ms-drop", key),
                Some(if dropping {
                    IconName::Undo
                } else {
                    IconName::Delete
                }),
                if dropping {
                    format!("Keep {noun}")
                } else if entry.new {
                    format!("Remove new {noun}")
                } else {
                    format!("Drop {noun}")
                },
                !tab.applying() && advanced,
                "The batch is running",
                click(cx, key, |this, key, _, cx| {
                    this.db_ms_roles_toggle_drop(key, cx)
                }),
            ))
        });
    let inputs = widgets
        .ms_detail
        .as_ref()
        .filter(|i| i.entry == (entry.kind, entry.name.clone()) && can_edit && !entry.new);
    let body = match entry.kind {
        MsKind::Login => login(tab, p, &entry, inputs, can_edit, key, cx),
        MsKind::User => user(tab, p, &entry, inputs, can_edit, key, cx),
        MsKind::ServerRole | MsKind::DatabaseRole => {
            role(tab, p, &entry, advanced && !tab.applying(), key, cx)
        }
    };
    frame
        .child(head)
        .child(scroller(key, body))
        .into_any_element()
}

/// The membership boxes of a login or a user: one per role.
fn memberships(
    cells: &[MemberCell],
    member: &str,
    server: bool,
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> Vec<AnyElement> {
    let mut out: Vec<AnyElement> = cells
        .iter()
        .map(|cell| {
            let (k, role, member) = (key.to_string(), cell.name.clone(), member.to_string());
            div()
                .when(cell.pending, |this| {
                    this.font_weight(FontWeight::BOLD).text_color(if cell.on {
                        theme::accent()
                    } else {
                        theme::danger()
                    })
                })
                .child(check_label(
                    ElementId::Name(format!("db-ms-member:{key}:{}", cell.name).into()),
                    cell.name.clone(),
                    cell.on,
                    can_edit,
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_ms_roles_toggle_member(&k, &role, &member, server, cx)
                    }),
                ))
                .into_any_element()
        })
        .collect();
    if out.is_empty() {
        out.push(help("No role to be a member of.").into_any_element());
    }
    out
}

/// A choice list that names a principal: *Add member* or *Map to login*.
fn chooser(
    tab: &DbRolesTab,
    id: &'static str,
    label: &'static str,
    items: Vec<String>,
    map_login: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let entity = cx.entity();
    let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
    let picked = items.clone();
    let picker = Picker::new(eid(id, key), label)
        .style(PickerStyle::Field)
        .items(items.iter())
        .open(tab.member_menu)
        .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
            this.db_roles_toggle_member_menu(&toggle, cx)
        }))
        .on_pick(indexed(&entity, move |this, index, _, cx| {
            if let Some(name) = picked.get(index) {
                if map_login {
                    this.db_ms_roles_map_login(&pick, name.clone(), cx);
                } else {
                    this.db_ms_roles_add_member(&pick, name.clone(), cx);
                }
            }
        }))
        .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
            this.db_roles_close_member_menu(&dismiss, cx)
        }));
    div()
        .w(px(theme::scaled(240.)))
        .child(picker)
        .into_any_element()
}

fn login(
    tab: &DbRolesTab,
    p: &MsPrincipals,
    entry: &MsEntry,
    inputs: Option<&super::roles::MsInputs>,
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> gpui::Div {
    let roles = ms::login_roles(p, tab.batch.ms(), &entry.name);
    let server_roles = form_group(
        "Server roles",
        memberships(&roles, &entry.name, true, can_edit, key, cx),
    );
    let Some(login) = p.logins.iter().find(|l| l.name == entry.name) else {
        // a pending new login: its options were set when it was added
        return div()
            .flex()
            .flex_col()
            .gap_4()
            .child(help(
                "Not created yet. Apply creates it with the password and default database it was added with.",
            ))
            .child(server_roles);
    };
    let batch = tab.batch.ms();
    let form = ms::login_view(batch, login);
    let was = ms::LoginForm::of(login);
    let sql_login = login.login_type == MsLoginType::Sql;
    let flag = |id: &'static str,
                label: &'static str,
                on: bool,
                changed: bool,
                which: LoginFlag,
                cx: &mut Context<AppState>| {
        let k = key.to_string();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(check_box_if(
                eid(id, key),
                on,
                can_edit,
                "The login cannot be edited now",
                cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                    this.db_ms_roles_toggle_login(&k, which, cx)
                }),
            ))
            .child(
                div()
                    .when(changed, |this| {
                        this.font_weight(FontWeight::BOLD)
                            .text_color(theme::accent())
                    })
                    .child(label),
            )
            .into_any_element()
    };
    let mut general = vec![
        labelled(
            "Type",
            value_box(
                eid("db-ms-login-type", key),
                ms::login_type(login.login_type).to_string(),
            ),
            Vec::new(),
        ),
        labelled(
            "Default database",
            match inputs {
                Some(inputs) => {
                    text_box(&inputs.text, form.default_database != was.default_database)
                }
                None => value_box(
                    eid("db-ms-login-db", key),
                    form.default_database.clone().unwrap_or_default(),
                ),
            },
            Vec::new(),
        ),
        flag(
            "db-ms-login-enabled",
            "Enabled (can connect)",
            form.enabled,
            form.enabled != was.enabled,
            LoginFlag::Enabled,
            cx,
        ),
    ];
    if sql_login {
        general.push(flag(
            "db-ms-login-policy",
            "Enforce the password policy",
            form.check_policy == Some(true),
            form.check_policy != was.check_policy,
            LoginFlag::Policy,
            cx,
        ));
        general.push(flag(
            "db-ms-login-expiration",
            "Enforce password expiration",
            form.check_expiration == Some(true),
            form.check_expiration != was.check_expiration,
            LoginFlag::Expiration,
            cx,
        ));
        if let Some(inputs) = inputs {
            general.push(labelled(
                "New password",
                text_box(&inputs.password, ms::password_pending(batch, &login.name)),
                vec![help(
                    "Leave empty to keep the current password. It is never shown.",
                )],
            ));
        }
    }
    general.push(labelled(
        "Created",
        value_box(eid("db-ms-login-created", key), login.created.clone()),
        Vec::new(),
    ));
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(form_group("Login", general))
        .child(server_roles)
}

fn user(
    tab: &DbRolesTab,
    p: &MsPrincipals,
    entry: &MsEntry,
    inputs: Option<&super::roles::MsInputs>,
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> gpui::Div {
    let roles = ms::user_roles(p, tab.batch.ms(), &entry.name);
    let database_roles = form_group(
        "Database roles",
        memberships(&roles, &entry.name, false, can_edit, key, cx),
    );
    let Some(user) = p.users.iter().find(|u| u.name == entry.name) else {
        return div()
            .flex()
            .flex_col()
            .gap_4()
            .child(help(
                "Not created yet. Apply creates it with the login and default schema it was added with.",
            ))
            .child(database_roles);
    };
    let (schema, login) = ms::user_view(tab.batch.ms(), user);
    let remapped = login != user.login;
    // the orphan state is known only when the session sees every login
    let orphaned = user.orphan_known && user.orphaned;
    let unknown = ms::orphan_unknown(user);
    let mut login_rows = vec![
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(value_box(
                eid("db-ms-user-login", key),
                login.clone().unwrap_or_else(|| {
                    if unknown {
                        "Login not visible".into()
                    } else {
                        "Without login".into()
                    }
                }),
            )))
            .when(orphaned && !remapped, |this| {
                this.child(badge("orphaned", theme::warning()))
            })
            .when(unknown && !remapped, |this| {
                this.child(badge("orphan state unknown", theme::text_muted()))
            })
            .when(remapped, |this| this.child(badge("remap", theme::accent())))
            .into_any_element(),
    ];
    if unknown {
        login_rows.push(help(
            "Orphan state unknown: the session cannot see every login (VIEW ANY DEFINITION or ALTER ANY LOGIN, never on Azure SQL Database). The user's login may exist and be hidden.",
        ).into_any_element());
    }
    if orphaned {
        login_rows.push(help(
            "The user's SID has no login on this server, as after a restore on another server. Map it to a login to fix it.",
        ).into_any_element());
    }
    if can_edit && !unknown && (orphaned || user.login.is_some()) {
        let logins: Vec<String> = p
            .logins
            .iter()
            .filter(|l| !l.builtin && Some(&l.name) != login.as_ref())
            .map(|l| l.name.clone())
            .collect();
        if !logins.is_empty() {
            login_rows.push(chooser(
                tab,
                "db-ms-map-login",
                "Map to login\u{2026}",
                logins,
                true,
                key,
                cx,
            ));
        }
    }
    let general = vec![
        labelled(
            "Login",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(login_rows)
                .into_any_element(),
            Vec::new(),
        ),
        labelled(
            "Default schema",
            match inputs {
                Some(inputs) => text_box(&inputs.text, schema != user.default_schema),
                None => value_box(
                    eid("db-ms-user-schema", key),
                    schema.clone().unwrap_or_default(),
                ),
            },
            Vec::new(),
        ),
        labelled(
            "Created",
            value_box(eid("db-ms-user-created", key), user.created.clone()),
            Vec::new(),
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap_4()
        .child(form_group("User", general))
        .child(database_roles)
}

fn role(
    tab: &DbRolesTab,
    p: &MsPrincipals,
    entry: &MsEntry,
    can_edit: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> gpui::Div {
    let server = entry.kind == MsKind::ServerRole;
    let can_edit = can_edit && !entry.builtin;
    let members = ms::role_members(p, tab.batch.ms(), entry.kind, &entry.name);
    let mut rows: Vec<AnyElement> = members
        .iter()
        .map(|m| {
            let (k, role, member) = (key.to_string(), entry.name.clone(), m.name.clone());
            let colour = match (m.pending, m.on) {
                (true, true) => theme::accent(),
                (true, false) => theme::danger(),
                _ => theme::text(),
            };
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(theme::scaled(ROW_HEIGHT)))
                .child(
                    elided(
                        ElementId::Name(format!("db-ms-role-member:{key}:{}", m.name).into()),
                        m.name.clone(),
                        colour,
                        theme::font(Family::Chrome, Role::Body),
                    )
                    .font_family(theme::MONO_FONT)
                    .when(m.pending, |this| this.font_weight(FontWeight::BOLD)),
                )
                .when(m.pending && !m.on, |this| {
                    this.child(badge("drop", theme::danger()))
                })
                .child(icon_button_if(
                    ElementId::Name(format!("db-ms-unmember:{key}:{}", m.name).into()),
                    if m.pending {
                        IconName::Undo
                    } else {
                        IconName::Close
                    },
                    if m.pending {
                        format!("Take back the change of {}", m.name)
                    } else {
                        format!("Remove {} from {}", m.name, entry.name)
                    },
                    can_edit,
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_ms_roles_toggle_member(&k, &role, &member, server, cx)
                    }),
                ))
                .into_any_element()
        })
        .collect();
    if rows.is_empty() {
        rows.push(help("No member.").into_any_element());
    }
    // the candidates: logins for a server role, users and other roles for a database role
    let taken: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
    let candidates: Vec<String> = tab
        .ms_entries()
        .into_iter()
        .filter(|e| {
            if server {
                e.kind == MsKind::Login
            } else {
                matches!(e.kind, MsKind::User | MsKind::DatabaseRole)
            }
        })
        .filter(|e| e.name != entry.name && !taken.contains(&e.name.as_str()))
        .filter(|e| !e.builtin || e.kind == MsKind::User)
        .map(|e| e.name)
        .collect();
    if can_edit && !candidates.is_empty() {
        rows.push(chooser(
            tab,
            "db-ms-add-member",
            "Add member\u{2026}",
            candidates,
            false,
            key,
            cx,
        ));
    }
    let mut out = div().flex().flex_col().gap_4();
    if !server
        && let Some(owner) = p
            .database_roles
            .iter()
            .find(|r| r.name == entry.name)
            .and_then(|r| r.owner.clone())
    {
        out = out.child(form_group(
            "Role",
            vec![labelled(
                "Owner",
                value_box(eid("db-ms-role-owner", key), owner),
                Vec::new(),
            )],
        ));
    }
    if entry.builtin {
        out = out.child(help("A built-in role is listed, not edited here."));
    }
    out.child(form_group(&format!("Members of {}", entry.name), rows))
        .child(muted(if server {
            "A member gets the role's server permissions."
        } else {
            "A member gets the role's database permissions."
        }))
}
