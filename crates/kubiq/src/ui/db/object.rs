//! The object panel of an advanced PostgreSQL connection: one database, schema, view,
//! materialized view, sequence or function. It is the state of an object tab (`PanelKind::DbItem`,
//! `ui/db/item.rs`) whose subtabs are Structure and DDL.
//!
//! On Structure a view strip — General, Definition (a view or a function), Privileges — sits over
//! the view. DDL is the SQL view. Under the view is the Pending strip of the panel's batch.
//! General edits the name, the owner, the comment and the options the kind has, and lists the
//! read-only facts. Definition edits a view's query or a function's whole `CREATE OR REPLACE`
//! statement. Privileges is a grid of boxes, one row per grantee. SQL is the reverse-engineered
//! DDL.
//!
//! Every edit is a pending change; this file draws, and every gesture is a method of [`AppState`]
//! in `app/db/object.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::text::TextView;

use crate::app::AppState;
use crate::state::db::db_tab_label;
use crate::state::db::object::{
    CreateKind, DbObjectTab, ObjectField, ObjectFlag, ObjectView, SEQUENCE_TYPES, facts,
};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::indexed;
use crate::ui::kit::panel::tab_strip;
use crate::ui::kit::{
    Picker, PickerStyle, Tab, check_box_if, check_label, confirm_modal, elided, field, form_group,
    ghost_button, ghost_button_if, icon_button_if, loading, primary_button_if, section_label,
};
use crate::ui::viewer::note;
use kubiq_db::pg::change::Render;

use super::table::{bar, click, eid, muted, strip};

/// A field's height at `ui_scale = 1.0`.
const ROW_HEIGHT: f32 = 26.0;
/// The General view's widest.
const FORM_MAX: f32 = 640.0;
/// The Pending strip's list at its tallest, before it scrolls.
const PENDING_HEIGHT: f32 = 160.0;
/// A privilege box's column, at `ui_scale = 1.0`.
const PRIV_WIDTH: f32 = 96.0;

/// The widgets one object panel owns, built in `app/db/object.rs` where there is a `Window`.
pub struct ObjectWidgets {
    pub inputs: Vec<(ObjectField, Entity<InputState>)>,
    /// The Definition view's editor, for a view or a function whose definition edits here.
    pub definition: Option<Entity<TextareaState>>,
    pub _subscriptions: Vec<Subscription>,
}

impl ObjectWidgets {
    pub fn of(tab: &DbObjectTab) -> Option<&Self> {
        tab.widgets.as_ref()?.downcast_ref()
    }

    fn input(&self, field: ObjectField) -> Option<&Entity<InputState>> {
        self.inputs
            .iter()
            .find(|(f, _)| *f == field)
            .map(|(_, input)| input)
    }
}

/// The tab: `<object>`, with a dot while changes are pending.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    match app.db(cx).and_then(|db| db.object_tab(key)) {
        Some(tab) => TabInfo {
            label: tab.object.label().into(),
            dot_colour: tab.close_blocked().then(theme::warning),
            ..TabInfo::default()
        },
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
    let Some(tab) = db.object_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let advanced = db
        .connection(tab.conn)
        .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::ObjectProps));
    let can_edit = advanced && !tab.applying();
    let body = match (&tab.props, ObjectWidgets::of(tab)) {
        (Some(Ok(_)), Some(widgets)) => match tab.view {
            ObjectView::General => general(tab, widgets, key, can_edit, cx),
            ObjectView::Definition => definition(tab, widgets, key),
            ObjectView::Privileges => privileges(tab, key, can_edit, cx),
            ObjectView::Sql => sql(tab, key, cx),
        },
        (Some(Err(error)), _) if !tab.loading() => div()
            .flex()
            .flex_col()
            .flex_1()
            .child(strip("db-obj-error", theme::danger(), error.clone()))
            .into_any_element(),
        _ => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .child(loading(
                eid("db-obj-loading", key),
                Some("Loading properties…"),
            ))
            .into_any_element(),
    };
    div()
        .id(ElementId::Name(format!("db-obj:{key}").into()))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .when(tab.view != ObjectView::Sql, |this| {
            this.child(views(tab, key, cx))
        })
        .child(body)
        .children(pending(tab, key, advanced, cx))
        .children(confirm(tab, key, window, cx))
        .into_any_element()
}

/// What the object tab's subtab row carries at its right for the object `key`: Refresh.
pub fn facet_trailing(app: &AppState, key: &str, cx: &mut Context<AppState>) -> Option<AnyElement> {
    let tab = app.db(cx)?.object_tab(key)?;
    Some(
        icon_button_if(
            eid("db-obj-refresh", key),
            IconName::RotateCw,
            "Read the properties again",
            !tab.loading(),
            click(cx, key, |this, key, _, cx| this.db_object_reload(key, cx)),
        )
        .into_any_element(),
    )
}

/// The view strip of the Structure subtab: every view but SQL, which is the DDL subtab.
fn views(tab: &DbObjectTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let views: Vec<ObjectView> = tab
        .views()
        .into_iter()
        .filter(|view| *view != ObjectView::Sql)
        .collect();
    let tabs = views.iter().map(|view| Tab::new(view.label())).collect();
    let active = views.iter().position(|v| *v == tab.view).unwrap_or(0);
    let select_key = key.to_string();
    tab_strip(
        "db-obj-views",
        tabs,
        active,
        indexed(&cx.entity(), move |this, index, _, cx| {
            if let Some(view) = views.get(index).copied() {
                this.db_object_set_view(&select_key, view, cx);
            }
        }),
        None,
        None,
    )
    .into_any_element()
}

// ── General ─────────────────────────────────────────────────────────

fn help(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(text.into())
}

/// A labelled field: the label, the control, then any help lines under it.
fn labelled(label: &str, control: AnyElement, notes: Vec<Div>) -> AnyElement {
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

/// A text field, drawn bold on the accent edge while its value is pending and on the danger edge
/// while it holds no number.
fn text_box(input: &Entity<InputState>, dirty: bool, invalid: bool) -> AnyElement {
    let edge = if invalid {
        theme::danger()
    } else if dirty {
        theme::accent()
    } else {
        theme::border()
    };
    field(edge, false)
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
fn value_box(id: ElementId, value: String) -> AnyElement {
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

fn field_label(field: ObjectField) -> &'static str {
    match field {
        ObjectField::Name => "Name",
        ObjectField::Comment => "Comment",
        ObjectField::ConnLimit => "Connection limit",
        ObjectField::Increment => "Increment",
        ObjectField::Min => "Minimum",
        ObjectField::Max => "Maximum",
        ObjectField::Cache => "Cache",
        ObjectField::Value => "Current value",
        ObjectField::Restart => "Restart with",
        ObjectField::OwnedBy => "Owned by",
        ObjectField::Definition => "Definition",
    }
}

fn flag_label(flag: ObjectFlag) -> &'static str {
    match flag {
        ObjectFlag::IsTemplate => "Template database",
        ObjectFlag::AllowConnections => "Allow connections",
        ObjectFlag::Cycle => "Cycle",
        ObjectFlag::SecurityBarrier => "Security barrier",
        ObjectFlag::SecurityInvoker => "Security invoker",
    }
}

fn general(
    tab: &DbObjectTab,
    widgets: &ObjectWidgets,
    key: &str,
    can_edit: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(props) = tab.read() else {
        return div().into_any_element();
    };
    let object = &props.object;
    let text_row = |field: ObjectField| -> AnyElement {
        let notes = match field {
            ObjectField::ConnLimit => vec![help("-1 is no limit.")],
            ObjectField::Value => vec![help(
                "setval: the next value is this one plus the increment.",
            )],
            ObjectField::Restart => vec![help(
                "RESTART WITH: the next nextval returns this value. Empty is no restart.",
            )],
            ObjectField::OwnedBy => vec![help(
                "table.column of the same schema. The sequence is dropped with the column. Empty is NONE.",
            )],
            _ => Vec::new(),
        };
        match widgets.input(field) {
            Some(input) if can_edit => labelled(
                field_label(field),
                text_box(input, tab.field_dirty(field), tab.invalid.contains(&field)),
                notes,
            ),
            _ => labelled(
                field_label(field),
                value_box(
                    ElementId::Name(format!("db-obj-field:{key}:{field:?}").into()),
                    tab.field_value(field),
                ),
                notes,
            ),
        }
    };
    let mut rows = vec![text_row(ObjectField::Name)];

    let owner = tab.owner_view();
    let roles = props.roles.clone();
    rows.push(if can_edit && tab.owner_editable() && !roles.is_empty() {
        let entity = cx.entity();
        let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
        let picked = roles.clone();
        let picker = Picker::new(eid("db-obj-owner", key), owner.clone())
            .style(PickerStyle::Field)
            .items(roles.iter())
            .open(tab.owner_menu)
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_object_toggle_owner_menu(&toggle, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                if let Some(owner) = picked.get(index) {
                    this.db_object_set_owner(&pick, owner.clone(), cx);
                }
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_object_close_menus(&dismiss, cx)
            }));
        labelled(
            "Owner",
            div()
                .when(owner != object.owner(), |this| {
                    this.font_weight(FontWeight::BOLD)
                })
                .child(picker)
                .into_any_element(),
            Vec::new(),
        )
    } else {
        labelled(
            "Owner",
            value_box(eid("db-obj-owner-value", key), owner),
            Vec::new(),
        )
    });
    if let Some(tablespace) = tab.tablespace_view() {
        let original = match object {
            kubiq_db::pg::objects::PgObject::Database(d) => d.tablespace.clone(),
            _ => String::new(),
        };
        rows.push(choice_row(
            ChoiceRow {
                label: "Tablespace",
                id: "db-obj-tablespace",
                value: tablespace,
                original,
                items: props.tablespaces.clone(),
                open: tab.tablespace_menu,
                editable: can_edit,
            },
            key,
            AppState::db_object_toggle_tablespace_menu,
            AppState::db_object_set_tablespace,
            cx,
        ));
    }
    if let kubiq_db::pg::objects::PgObject::Sequence(s) = object {
        rows.push(choice_row(
            ChoiceRow {
                label: "Type",
                id: "db-obj-seq-type",
                value: tab.sequence_type(),
                original: s.data_type.clone(),
                items: SEQUENCE_TYPES.iter().map(|t| t.to_string()).collect(),
                open: tab.type_menu,
                // an identity sequence takes its type from the column
                editable: can_edit && !s.identity,
            },
            key,
            AppState::db_object_toggle_type_menu,
            AppState::db_object_set_sequence_type,
            cx,
        ));
    }
    rows.push(text_row(ObjectField::Comment));
    rows.extend(tab.extra_fields().into_iter().map(text_row));
    for flag in tab.flags() {
        let on = tab.flag(flag);
        rows.push(
            check_label(
                ElementId::Name(format!("db-obj-flag:{key}:{flag:?}").into()),
                flag_label(flag),
                on,
                can_edit,
                {
                    let key = key.to_string();
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_object_toggle_flag(&key, flag, cx)
                    })
                },
            )
            .into_any_element(),
        );
    }

    let fact_rows: Vec<AnyElement> = facts(object)
        .into_iter()
        .map(|(label, value)| {
            labelled(
                label,
                value_box(
                    ElementId::Name(format!("db-obj-fact:{key}:{label}").into()),
                    value,
                ),
                Vec::new(),
            )
        })
        .collect();

    let mut actions: Vec<AnyElement> = Vec::new();
    if tab.materialized() {
        for (concurrently, label) in [(false, "Refresh"), (true, "Refresh concurrently")] {
            let pending = matches!(
                tab.batch.get(&crate::state::db::changes::Slot::Object("refresh".into())),
                Some(kubiq_db::pg::change::PgChange::RefreshMaterializedView { concurrently: c, .. }) if *c == concurrently
            );
            actions.push(
                ghost_button_if(
                    ElementId::Name(format!("db-obj-refresh:{key}:{concurrently}").into()),
                    Some(if pending {
                        IconName::Undo
                    } else {
                        IconName::RotateCw
                    }),
                    label,
                    can_edit,
                    "The advanced mode is off, or the batch is running",
                    {
                        let key = key.to_string();
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.db_object_toggle_refresh(&key, concurrently, cx)
                        })
                    },
                )
                .into_any_element(),
            );
        }
    }
    if tab.droppable() {
        let dropping = tab.drop_pending();
        actions.push(
            ghost_button_if(
                eid("db-obj-drop", key),
                Some(if dropping {
                    IconName::Undo
                } else {
                    IconName::Delete
                }),
                if dropping {
                    format!("Keep {}", tab.object.kind_word())
                } else {
                    format!("Drop {}", tab.object.kind_word())
                },
                can_edit,
                "The advanced mode is off, or the batch is running",
                click(cx, key, |this, key, _, cx| {
                    this.db_object_toggle_drop(key, cx)
                }),
            )
            .into_any_element(),
        );
    }

    let drop_option = tab.drop_option().map(|(label, on)| {
        check_label(eid("db-obj-drop-option", key), label, on, can_edit, {
            let key = key.to_string();
            cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                this.db_object_toggle_drop_option(&key, cx)
            })
        })
        .into_any_element()
    });
    let mut notes: Vec<Div> = Vec::new();
    if matches!(
        tab.object,
        kubiq_db::pg::objects::PgObjectRef::Database { .. }
    ) {
        notes.push(help(
            "A rename, a drop or a tablespace move fails while other sessions use the database. Apply runs from the maintenance database.",
        ));
    }
    if tab.materialized() {
        notes.push(help(
            "REFRESH CONCURRENTLY needs a unique index on the materialized view.",
        ));
    }
    crate::ui::kit::scroll_area(
        div()
            .id(eid("db-obj-general", key))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .max_w(px(theme::scaled(FORM_MAX)))
                    .child(form_group(&capitalised(tab.object.kind_word()), rows))
                    .when(!fact_rows.is_empty(), |this| {
                        this.child(form_group("Details", fact_rows))
                    })
                    .when(!actions.is_empty(), |this| {
                        this.child(div().flex().flex_row().gap_2().children(actions))
                    })
                    .children(drop_option)
                    .children(notes),
            ),
    )
    .into_any_element()
}

/// One closed-choice row of General: a picker when it edits, else the value.
struct ChoiceRow {
    label: &'static str,
    id: &'static str,
    value: String,
    original: String,
    items: Vec<String>,
    open: bool,
    editable: bool,
}

fn choice_row(
    row: ChoiceRow,
    key: &str,
    toggle: fn(&mut AppState, &str, &mut Context<AppState>),
    pick: fn(&mut AppState, &str, String, &mut Context<AppState>),
    cx: &mut Context<AppState>,
) -> AnyElement {
    if !row.editable || row.items.is_empty() {
        return labelled(
            row.label,
            value_box(eid(row.id, key), row.value),
            Vec::new(),
        );
    }
    let entity = cx.entity();
    let (toggle_key, pick_key, dismiss) = (key.to_string(), key.to_string(), key.to_string());
    let picked = row.items.clone();
    let picker = Picker::new(eid(row.id, key), row.value.clone())
        .style(PickerStyle::Field)
        .items(row.items.iter())
        .open(row.open)
        .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
            toggle(this, &toggle_key, cx)
        }))
        .on_pick(indexed(&entity, move |this, index, _, cx| {
            if let Some(value) = picked.get(index) {
                pick(this, &pick_key, value.clone(), cx);
            }
        }))
        .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
            this.db_object_close_menus(&dismiss, cx)
        }));
    labelled(
        row.label,
        div()
            .when(row.value != row.original, |this| {
                this.font_weight(FontWeight::BOLD)
            })
            .child(picker)
            .into_any_element(),
        Vec::new(),
    )
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

// ── Definition ──────────────────────────────────────────────────────

fn definition(tab: &DbObjectTab, widgets: &ObjectWidgets, key: &str) -> AnyElement {
    let dirty = tab.field_dirty(ObjectField::Definition);
    let hint = match &tab.object {
        kubiq_db::pg::objects::PgObjectRef::Function { .. } => {
            "The whole CREATE OR REPLACE statement. Apply runs it as one statement. The arguments and the return type must stay the same."
        }
        _ if tab.materialized() => {
            "The materialized view's query. Apply drops the view and makes it again in one transaction, with its indexes, owner, comment and grants. It refuses while other objects depend on it."
        }
        _ => {
            "The view's query. Apply runs CREATE OR REPLACE VIEW. A column can be added at the end, never removed or renamed."
        }
    };
    let head = bar()
        .pr_2()
        .child(muted(if tab.definition_editable() {
            hint
        } else {
            "Read-only here."
        }))
        .child(div().flex_1())
        .when(dirty, |this| {
            this.child(muted("pending").text_color(theme::accent()))
        });
    let body: AnyElement = match &widgets.definition {
        Some(area) => div()
            .p_2()
            .child(
                field(
                    if dirty {
                        theme::accent()
                    } else {
                        theme::border()
                    },
                    false,
                )
                .p_2()
                .w_full()
                .font_family(theme::MONO_FONT)
                .child(
                    Textarea::new(area)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .text_size(theme::font(Family::Content, Role::Body)),
                ),
            )
            .into_any_element(),
        None => div()
            .p_4()
            .font_family(theme::MONO_FONT)
            .text_size(theme::font(Family::Content, Role::Body))
            .text_color(theme::text_muted())
            .child(SharedString::from(tab.field_value(ObjectField::Definition)))
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(head)
        .child(crate::ui::kit::scroll_area(
            div()
                .id(eid("db-obj-definition", key))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .child(body),
        ))
        .into_any_element()
}

// ── Privileges ──────────────────────────────────────────────────────

fn privileges(
    tab: &DbObjectTab,
    key: &str,
    can_edit: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(props) = tab.read() else {
        return div().into_any_element();
    };
    let set = props.object.privilege_set();
    let cell = || {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(theme::scaled(PRIV_WIDTH)))
            .h_full()
    };
    let line = || {
        div()
            .flex()
            .flex_row()
            .flex_none()
            .items_center()
            .gap_1()
            .px_3()
            .h(px(theme::scaled(ROW_HEIGHT)))
            .border_b(px(theme::hairline()))
            .border_color(theme::border())
    };
    let name_cell = || {
        div()
            .flex()
            .items_center()
            .w(px(theme::scaled(180.)))
            .flex_none()
    };
    let header = line()
        .bg(theme::surface())
        .child(name_cell().child(section_label("Role")))
        .children(set.iter().map(|k| cell().child(section_label(k))))
        .child(cell().child(section_label("Grant option")));
    let rows: Vec<AnyElement> = tab
        .grantees()
        .into_iter()
        .enumerate()
        .map(|(r, grantee)| {
            let wanted = tab.privileges_view(&grantee);
            let held: Vec<String> = props
                .object
                .privileges()
                .iter()
                .filter(|p| p.grantee == grantee)
                .flat_map(|p| p.privileges.clone())
                .collect();
            let boxes = set.iter().enumerate().map(|(i, keyword)| {
                let on = wanted.iter().any(|p| p == keyword);
                let changed = on != held.iter().any(|p| p == keyword);
                let (key, g, k) = (key.to_string(), grantee.clone(), keyword.to_string());
                cell()
                    .when(changed, |this| this.bg(theme::db_row_edited()))
                    .child(check_box_if(
                        ElementId::Name(format!("db-obj-priv:{key}:{r}:{i}").into()),
                        on,
                        can_edit,
                        "The advanced mode is off, or the batch is running",
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.db_object_toggle_privilege(&key, &g, &k, cx)
                        }),
                    ))
            });
            line()
                .when(held.is_empty(), |this| this.bg(theme::db_row_inserted()))
                .child(
                    name_cell().child(
                        elided(
                            ElementId::Name(format!("db-obj-priv-role:{r}").into()),
                            grantee.clone(),
                            theme::text(),
                            theme::font(Family::Chrome, Role::Label),
                        )
                        .font_family(theme::MONO_FONT),
                    ),
                )
                .children(boxes)
                .child({
                    let on = tab.grant_option_view(&grantee);
                    let (key, g) = (key.to_string(), grantee.clone());
                    cell().child(check_box_if(
                        ElementId::Name(format!("db-obj-priv-option:{key}:{r}").into()),
                        on,
                        can_edit && !wanted.is_empty() && !grantee.eq_ignore_ascii_case("public"),
                        "PUBLIC takes no grant option. Else pick a privilege first, or the batch is running",
                        cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                            this.db_object_toggle_grant_option(&key, &g, cx)
                        }),
                    ))
                })
                .into_any_element()
        })
        .collect();
    let choices = tab.grantee_choices();
    let add = (can_edit && !choices.is_empty()).then(|| {
        let entity = cx.entity();
        let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
        let picked = choices.clone();
        Picker::new(eid("db-obj-grantee", key), "Add grantee")
            .style(PickerStyle::Field)
            .items(choices.iter())
            .open(tab.grantee_menu)
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_object_toggle_grantee_menu(&toggle, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                if let Some(grantee) = picked.get(index) {
                    this.db_object_add_grantee(&pick, grantee.clone(), cx);
                }
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_object_close_menus(&dismiss, cx)
            }))
    });
    crate::ui::kit::scroll_area(
        div()
            .id(eid("db-obj-privileges", key))
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .child(header)
            .children(rows)
            .when_some(add, |this, add| {
                this.child(div().p_2().w(px(theme::scaled(240.))).child(add))
            }),
    )
    .into_any_element()
}

// ── SQL ─────────────────────────────────────────────────────────────

fn sql(tab: &DbObjectTab, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let ddl = tab.read().map(|p| p.ddl.clone()).unwrap_or_default();
    let toolbar = bar()
        .child(ghost_button(
            eid("db-obj-ddl-copy", key),
            Some(IconName::Copy),
            "Copy",
            click(cx, key, |this, key, _, cx| this.db_object_copy_ddl(key, cx)),
        ))
        .child(ghost_button(
            eid("db-obj-ddl-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| this.db_object_to_sql(key, cx)),
        ))
        .child(div().flex_1())
        .child(muted("Reverse-engineered · read-only").pr_2());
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
                    TextView::markdown(eid("db-obj-ddl", key), source)
                        .text_size(theme::font(Family::Content, Role::Meta))
                        .p_4()
                        .scrollable(true)
                        .selectable(true),
                ),
        )
        .into_any_element()
}

// ── The pending strip and the confirm ───────────────────────────────

fn pending(
    tab: &DbObjectTab,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if tab.batch.is_empty() && tab.batch_error.is_none() {
        return None;
    }
    let busy = tab.applying();
    let n = tab.batch.len();
    let blocked = tab.batch.render_error();
    let header = bar()
        .child(section_label(&format!("Pending ({n})")))
        .child(div().flex_1())
        .when(busy, |this| this.child(muted("Applying…").pr_2()))
        .when(tab.busy_hint, |this| {
            this.child(ghost_button(
                eid("db-obj-activity", key),
                Some(IconName::ChartPie),
                "Open Activity",
                click(cx, key, |this, key, _, cx| {
                    this.db_object_open_activity(key, cx)
                }),
            ))
        })
        .when(tab.busy_hint && tab.busy_database().is_some(), |this| {
            this.child(ghost_button_if(
                eid("db-obj-terminate", key),
                Some(IconName::Close),
                "Terminate the sessions",
                advanced && !busy && tab.terminate_request.is_none(),
                "The advanced mode is off, or a read is running",
                click(cx, key, |this, key, _, cx| {
                    this.db_object_terminate(key, cx)
                }),
            ))
        })
        .child(ghost_button(
            eid("db-obj-copy", key),
            Some(IconName::Copy),
            "Copy SQL",
            click(cx, key, |this, key, _, cx| this.db_object_copy_sql(key, cx)),
        ))
        .child(ghost_button(
            eid("db-obj-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| this.db_object_to_sql(key, cx)),
        ))
        .child(ghost_button_if(
            eid("db-obj-discard", key),
            Some(IconName::Undo),
            "Discard",
            !busy && n > 0,
            "Nothing to discard while the batch runs",
            click(cx, key, |this, key, _, cx| this.db_object_discard(key, cx)),
        ))
        .child(primary_button_if(
            eid("db-obj-apply", key),
            Some(IconName::Check),
            "Apply",
            advanced && !busy && n > 0 && blocked.is_none(),
            match &blocked {
                _ if !advanced => "The advanced mode is off for this connection".to_string(),
                Some(error) => format!("Cannot apply: {error}"),
                None => "The batch is running".to_string(),
            },
            click(cx, key, |this, key, _, cx| this.db_object_apply(key, cx)),
        ));
    let blocks = tab.batch.preview().into_iter().map(|(index, lines)| {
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
                ElementId::Name(format!("db-obj-remove:{key}:{index}").into()),
                IconName::Close,
                "Remove this change",
                !busy,
                {
                    let key = key.to_string();
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_object_remove(&key, index, cx)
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
            .when_some(blocked.filter(|_| !busy), |this, error| {
                this.child(strip("db-obj-blocked", theme::warning(), error))
            })
            .when_some(tab.batch_error.clone(), |this, error| {
                this.child(strip("db-obj-batch-error", theme::danger(), error))
            })
            .child(crate::ui::kit::scroll_area(
                div()
                    .id(eid("db-obj-pending", key))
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
            ))
            .into_any_element(),
    )
}

fn confirm(
    tab: &DbObjectTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if let Some(targets) = &tab.terminate_targets {
        let database = tab.busy_database().unwrap_or_default();
        let pids: Vec<String> = targets.iter().map(|(pid, _)| pid.to_string()).collect();
        let (yes, no) = (key.to_string(), key.to_string());
        return Some(confirm_modal(
            "db-obj-terminate-confirm",
            "Terminate the sessions",
            &format!(
                "End {} other session{} on {database} (pid {})? Their open transactions roll back.",
                pids.len(),
                if pids.len() == 1 { "" } else { "s" },
                pids.join(", ")
            ),
            "Terminate",
            true,
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.db_object_terminate_confirm(&yes, true, cx)
            }),
            crate::ui::handler(&cx.entity(), move |this, _, cx| {
                this.db_object_terminate_confirm(&no, false, cx)
            }),
            window,
        ));
    }
    if !tab.confirm_apply {
        return None;
    }
    let targets = tab.batch.destructive_targets().join(", ");
    let (yes, no) = (key.to_string(), key.to_string());
    Some(confirm_modal(
        "db-obj-confirm",
        "Apply changes",
        &format!(
            "The batch drops, revokes or overwrites: {targets}. This cannot be undone from here. Apply?"
        ),
        "Apply",
        true,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_object_confirm(&yes, true, cx)
        }),
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_object_confirm(&no, false, cx)
        }),
        window,
    ))
}

// ── New database, New schema ────────────────────────────────────────

/// The name question of *New database…* or *New schema…*. The note shows the statement, then
/// the failure of the last try.
pub fn create_prompt(app: &AppState, window: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(prompt) = app.db(cx).and_then(|db| db.create.as_ref()) else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let name = prompt.input.read(cx).value().to_string();
    let plan = prompt.plan(&name);
    let (title, place) = match prompt.kind {
        CreateKind::Database => (
            "New database",
            "The database is a copy of template1.".to_string(),
        ),
        CreateKind::Schema => (
            "New schema",
            format!(
                "The schema goes in {}. You are its owner.",
                prompt
                    .database
                    .as_deref()
                    .unwrap_or("the connection's database")
            ),
        ),
    };
    let statement = plan
        .as_ref()
        .map(
            |(change, _, _)| match kubiq_db::pg::change::render(change, Render::Preview) {
                Ok(lines) => lines.join(";\n") + ";",
                Err(error) => error,
            },
        )
        .unwrap_or_default();
    let mut note = place;
    if !statement.is_empty() {
        note.push_str("\n\n");
        note.push_str(&statement);
    }
    if let Some(error) = &prompt.error {
        note.push_str("\n\n");
        note.push_str(error);
    }
    crate::ui::kit::prompt_modal(
        "db-create",
        title,
        Some(&note),
        "Name",
        &prompt.input,
        if prompt.request.is_some() {
            "Creating…"
        } else {
            "Create"
        },
        plan.is_some() && prompt.request.is_none(),
        crate::ui::handler(&view, |this, _, cx| this.confirm_db_create(cx)),
        crate::ui::handler(&view, |this, _, cx| this.close_db_create(cx)),
        window,
        cx,
    )
}
