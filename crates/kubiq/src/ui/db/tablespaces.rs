//! The Tablespaces panel of an advanced PostgreSQL connection — a centre tab, one per connection,
//! opened from the explorer's Admin group.
//!
//! Left: the tablespace list, with its filter and *New tablespace*. Each row names the tablespace
//! and says its owner and size. Right: the selected tablespace's detail — name, owner, location,
//! size, options, comment, and its DDL. Under both: the Pending strip of the panel's batch.
//!
//! Every edit is a pending change; this file draws, and every gesture is a method of [`AppState`]
//! in `app/db/tablespaces.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState};

use crate::app::AppState;
use crate::state::db::changes::Slot;
use crate::state::db::db_tab_label;
use crate::state::db::tablespaces::{self as spaces, DbTablespacesTab, TablespaceEntry};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::indexed;
use crate::ui::kit::{
    Picker, PickerStyle, badge, confirm_modal, elided, field, form_group, ghost_button,
    ghost_button_if, icon_button_if, loading, modal_note, modal_sized, primary_button,
    primary_button_if, section_label,
};
use crate::ui::viewer::note;

use super::table::{bar, click, eid, muted, strip};

/// The list's width at `ui_scale = 1.0`.
const LIST_WIDTH: f32 = 260.0;
/// A field's height at `ui_scale = 1.0`.
const ROW_HEIGHT: f32 = 26.0;
/// The detail form's widest.
const FORM_MAX: f32 = 640.0;
/// The Pending strip's list at its tallest, before it scrolls.
const PENDING_HEIGHT: f32 = 160.0;
/// The dialog's width.
const DIALOG_WIDTH: f32 = 460.0;

/// The widgets one Tablespaces panel owns, built in `app/db/tablespaces.rs` where there is a
/// `Window`.
pub struct TablespacesWidgets {
    pub filter: Entity<InputState>,
    /// The detail's text fields of the selected tablespace.
    pub detail: Option<SpaceInputs>,
    /// The text fields of the open dialog: name, location, options.
    pub dialog: Vec<Entity<InputState>>,
    pub _subscriptions: Vec<Subscription>,
}

/// The detail's text fields, for the tablespace `space`.
pub struct SpaceInputs {
    pub space: String,
    pub name: Entity<InputState>,
    pub comment: Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

impl TablespacesWidgets {
    pub fn of(tab: &DbTablespacesTab) -> Option<&Self> {
        tab.widgets.as_ref()?.downcast_ref()
    }

    pub fn of_mut(tab: &mut DbTablespacesTab) -> Option<&mut Self> {
        tab.widgets.as_mut()?.downcast_mut()
    }
}

/// The tab: `Tablespaces · <connection>`, with a dot while changes are pending.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let found = app.db(cx).and_then(|db| {
        let tab = db.tablespaces_tab(key)?;
        let conn = db
            .connection(tab.conn)
            .map(|c| c.config.name.clone())
            .unwrap_or_default();
        Some((conn, tab.close_blocked()))
    });
    match found {
        Some((conn, blocked)) => TabInfo {
            label: format!("Tablespaces \u{b7} {conn}").into(),
            dot_colour: blocked.then(theme::warning),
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
    let Some(tab) = db.tablespaces_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let Some(widgets) = TablespacesWidgets::of(tab) else {
        return note("Opening tablespaces…", theme::text_faint());
    };
    let advanced = db
        .connection(tab.conn)
        .is_some_and(|conn| conn.serves(kubiq_proto::db::AdminFeature::Tablespaces));
    let body = match &tab.list {
        Some(Ok(_)) => div()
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
            .child(strip("db-spaces-error", theme::danger(), error.clone()))
            .into_any_element(),
        _ => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .child(loading(
                eid("db-spaces-loading", key),
                Some("Loading tablespaces…"),
            ))
            .into_any_element(),
    };
    div()
        .id(ElementId::Name(format!("db-spaces:{key}").into()))
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(body)
        .children(pending(tab, key, advanced, cx))
        .children(dialog(tab, widgets, key, window, cx))
        .children(confirm(tab, key, window, cx))
        .into_any_element()
}

// ── The list ────────────────────────────────────────────────────────

fn list(
    tab: &DbTablespacesTab,
    widgets: &TablespacesWidgets,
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
            eid("db-spaces-refresh", key),
            IconName::RotateCw,
            "Read the tablespaces again",
            !tab.loading(),
            click(cx, key, |this, key, _, cx| this.db_spaces_reload(key, cx)),
        ))
        .child(icon_button_if(
            eid("db-spaces-add", key),
            IconName::Plus,
            "New tablespace",
            !tab.applying(),
            click(cx, key, |this, key, window, cx| {
                this.db_spaces_open_dialog(key, window, cx)
            }),
        ));
    let listed = tab.listed();
    let empty = listed.is_empty();
    let rows: Vec<AnyElement> = listed
        .into_iter()
        .map(|entry| row(tab, &entry, key, cx))
        .collect();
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
                .id(eid("db-spaces-list", key))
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
                            .child("No tablespace matches."),
                    )
                }),
        )
        .into_any_element()
}

fn row(
    tab: &DbTablespacesTab,
    entry: &TablespaceEntry,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let space = &entry.space;
    let selected = tab.selected.as_deref() == Some(space.name.as_str());
    let dirty = spaces::dirty(&tab.batch, entry);
    let meta = if entry.new {
        "not created yet".to_string()
    } else {
        format!(
            "{} \u{b7} {}",
            spaces::owner_view(&tab.batch, entry),
            spaces::size_text(space.size_bytes)
        )
    };
    let name = space.name.clone();
    div()
        .id(ElementId::Name(
            format!("db-space:{key}:{}", space.name).into(),
        ))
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
                this.db_spaces_select(&key, &name, cx)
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
                        ElementId::Name(format!("db-space-name:{key}:{}", space.name).into()),
                        space.name.clone(),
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
                .when(space.builtin, |this| {
                    this.child(badge("built-in", theme::text_muted()))
                })
                .when(spaces::drop_pending(&tab.batch, entry), |this| {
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

/// A text field, drawn bold on the accent edge while its value is pending.
fn text_box(input: &Entity<InputState>, dirty: bool) -> AnyElement {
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

fn detail(
    tab: &DbTablespacesTab,
    widgets: &TablespacesWidgets,
    key: &str,
    advanced: bool,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let frame = div().flex().flex_col().flex_1().min_w(px(0.)).h_full();
    let Some(entry) = tab.selected_entry() else {
        return frame
            .child(note(
                "No tablespace selected. Pick one, or add one with +.",
                theme::text_faint(),
            ))
            .into_any_element();
    };
    let space = &entry.space;
    let batch = &tab.batch;
    let can_edit = advanced && !tab.applying() && !space.builtin;
    let dropping = spaces::drop_pending(batch, &entry);
    let name = space.name.clone();

    let head = bar()
        .pr_2()
        .gap_2()
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(space.name.clone()),
        )
        .when(entry.new, |this| this.child(badge("new", theme::accent())))
        .when(space.builtin, |this| {
            this.child(badge("built-in", theme::text_muted()))
        })
        .child(div().flex_1())
        .child(ghost_button(
            eid("db-space-ddl-copy", key),
            Some(IconName::Copy),
            "Copy DDL",
            click(cx, key, |this, key, _, cx| this.db_spaces_copy_ddl(key, cx)),
        ))
        .when(!space.builtin, |this| {
            this.child(ghost_button_if(
                eid("db-space-drop", key),
                Some(if dropping {
                    IconName::Undo
                } else {
                    IconName::Delete
                }),
                if dropping {
                    "Keep tablespace"
                } else if entry.new {
                    "Remove new tablespace"
                } else {
                    "Drop tablespace"
                },
                !tab.applying(),
                "The batch is running",
                click(cx, key, |this, key, _, cx| {
                    this.db_spaces_toggle_drop(key, cx)
                }),
            ))
        });

    let inputs = widgets
        .detail
        .as_ref()
        .filter(|inputs| inputs.space == name && can_edit);
    let mut rows: Vec<AnyElement> = Vec::new();
    rows.push(match inputs {
        Some(inputs) if !entry.new => labelled(
            "Name",
            text_box(&inputs.name, batch.has(&Slot::TablespaceName(name.clone()))),
            Vec::new(),
        ),
        _ => labelled(
            "Name",
            value_box(eid("db-space-name", key), spaces::name_view(batch, &entry)),
            Vec::new(),
        ),
    });

    let owner = spaces::owner_view(batch, &entry);
    let owner_dirty = !entry.new && owner != space.owner;
    let roles = tab.roles();
    rows.push(if can_edit && !roles.is_empty() {
        let entity = cx.entity();
        let (toggle, pick, dismiss) = (key.to_string(), key.to_string(), key.to_string());
        let picked = roles.clone();
        let label = if owner.is_empty() {
            "Current role".to_string()
        } else {
            owner.clone()
        };
        let picker = Picker::new(eid("db-space-owner", key), label)
            .style(PickerStyle::Field)
            .items(roles.iter())
            .open(tab.owner_menu)
            .on_toggle(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_spaces_toggle_owner_menu(&toggle, cx)
            }))
            .on_pick(indexed(&entity, move |this, index, _, cx| {
                if let Some(owner) = picked.get(index) {
                    this.db_spaces_set_owner(&pick, owner.clone(), cx);
                }
            }))
            .on_dismiss(crate::ui::handler(&entity, move |this, _, cx| {
                this.db_spaces_close_owner_menu(&dismiss, cx)
            }));
        labelled(
            "Owner",
            div()
                .when(owner_dirty, |this| this.font_weight(FontWeight::BOLD))
                .child(picker)
                .into_any_element(),
            Vec::new(),
        )
    } else {
        labelled(
            "Owner",
            value_box(eid("db-space-owner-value", key), owner),
            Vec::new(),
        )
    });
    rows.push(labelled(
        "Location",
        value_box(
            eid("db-space-location", key),
            if space.location.is_empty() {
                "(the data directory)".to_string()
            } else {
                space.location.clone()
            },
        ),
        vec![help("The location cannot change after CREATE TABLESPACE.")],
    ));
    if !entry.new {
        rows.push(labelled(
            "Size",
            value_box(
                eid("db-space-size", key),
                spaces::size_text(space.size_bytes),
            ),
            Vec::new(),
        ));
    }
    rows.push(labelled(
        "Options",
        value_box(
            eid("db-space-options", key),
            if space.options.is_empty() {
                "none".to_string()
            } else {
                space.options.join(", ")
            },
        ),
        Vec::new(),
    ));
    rows.push(match inputs {
        Some(inputs) if !entry.new => labelled(
            "Comment",
            text_box(
                &inputs.comment,
                batch.has(&Slot::TablespaceComment(name.clone())),
            ),
            Vec::new(),
        ),
        _ => labelled(
            "Comment",
            value_box(
                eid("db-space-comment", key),
                spaces::comment_view(batch, &entry).unwrap_or_default(),
            ),
            if entry.new {
                vec![help("Set the comment after Apply creates the tablespace.")]
            } else {
                Vec::new()
            },
        ),
    });
    let mut notes = vec![help(
        "CREATE TABLESPACE and DROP TABLESPACE cannot run in a transaction. Apply each on its own.",
    )];
    if space.builtin {
        notes.insert(0, help("A built-in tablespace cannot be altered."));
    }
    let body = div()
        .id(eid("db-space-body", key))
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
                .child(form_group("Tablespace", rows))
                .children(notes),
        );
    frame.child(head).child(body).into_any_element()
}

// ── The pending strip, the dialog and the confirm ───────────────────

fn pending(
    tab: &DbTablespacesTab,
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
        .child(ghost_button(
            eid("db-spaces-copy", key),
            Some(IconName::Copy),
            "Copy SQL",
            click(cx, key, |this, key, _, cx| this.db_spaces_copy_sql(key, cx)),
        ))
        .child(ghost_button(
            eid("db-spaces-open", key),
            Some(IconName::ExternalLink),
            "Open in SQL editor",
            click(cx, key, |this, key, _, cx| this.db_spaces_to_sql(key, cx)),
        ))
        .child(ghost_button_if(
            eid("db-spaces-discard", key),
            Some(IconName::Undo),
            "Discard",
            !busy && n > 0,
            "Nothing to discard while the batch runs",
            click(cx, key, |this, key, _, cx| this.db_spaces_discard(key, cx)),
        ))
        .child(primary_button_if(
            eid("db-spaces-apply", key),
            Some(IconName::Check),
            "Apply",
            advanced && !busy && n > 0 && blocked.is_none(),
            match &blocked {
                _ if !advanced => "The advanced mode is off for this connection".to_string(),
                Some(error) => format!("Cannot apply: {error}"),
                None => "The batch is running".to_string(),
            },
            click(cx, key, |this, key, _, cx| this.db_spaces_apply(key, cx)),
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
                ElementId::Name(format!("db-spaces-remove:{key}:{index}").into()),
                IconName::Close,
                "Remove this change",
                !busy,
                {
                    let key = key.to_string();
                    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
                        this.db_spaces_remove(&key, index, cx)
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
                this.child(strip("db-spaces-blocked", theme::warning(), error))
            })
            .when_some(tab.batch_error.clone(), |this, error| {
                this.child(strip("db-spaces-batch-error", theme::danger(), error))
            })
            .child(
                div()
                    .id(eid("db-spaces-pending", key))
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
    tab: &DbTablespacesTab,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    if !tab.confirm_apply {
        return None;
    }
    let targets = tab.batch.destructive_targets().join(", ");
    let (yes, no) = (key.to_string(), key.to_string());
    Some(confirm_modal(
        "db-spaces-confirm",
        "Apply changes",
        &format!(
            "The batch drops: {targets}. A tablespace belongs to the whole server. This cannot be undone from here. Apply?"
        ),
        "Apply",
        true,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_spaces_confirm(&yes, true, cx)
        }),
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_spaces_confirm(&no, false, cx)
        }),
        window,
    ))
}

fn dialog(
    tab: &DbTablespacesTab,
    widgets: &TablespacesWidgets,
    key: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let dialog = tab.dialog.as_ref()?;
    let input = |ix: usize, label: &'static str, notes: Vec<Div>| -> AnyElement {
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
            notes,
        )
    };
    let body = div()
        .flex()
        .flex_col()
        .gap_3()
        .pt_2()
        .child(form_group(
            "Tablespace",
            vec![
                input(0, "Name", Vec::new()),
                input(
                    1,
                    "Location",
                    vec![help(
                        "An empty directory on the server, owned by the server's user.",
                    )],
                ),
                input(
                    2,
                    "Options",
                    vec![help("key=value, separated by commas. Optional.")],
                ),
            ],
        ))
        .when_some(dialog.error.clone(), |this, error| {
            this.child(help(error).text_color(theme::danger()))
        })
        .child(modal_note(
            "The tablespace is pending until Apply. CREATE TABLESPACE runs on its own.",
        ))
        .into_any_element();
    let footer = div()
        .flex()
        .items_center()
        .gap_2()
        .child(ghost_button(
            "db-spaces-dialog-cancel",
            None,
            "Cancel",
            click(cx, key, |this, key, _, cx| {
                this.db_spaces_close_dialog(key, cx)
            }),
        ))
        .child(primary_button(
            "db-spaces-dialog-save",
            None,
            "Add to pending",
            click(cx, key, |this, key, _, cx| {
                this.db_spaces_dialog_save(key, cx)
            }),
        ))
        .into_any_element();
    let close = key.to_string();
    Some(modal_sized(
        "db-spaces-dialog",
        theme::accent(),
        theme::scaled(DIALOG_WIDTH),
        None,
        "New tablespace",
        None,
        body,
        footer,
        crate::ui::handler(&cx.entity(), move |this, _, cx| {
            this.db_spaces_close_dialog(&close, cx)
        }),
        window,
    ))
}
