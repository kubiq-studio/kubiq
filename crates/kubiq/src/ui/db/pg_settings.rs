//! The Settings panel of an advanced PostgreSQL connection — a centre tab, one per connection,
//! opened from the explorer's Admin group. **Read-only.**
//!
//! A filter and Refresh on top. Under them, every server setting (`pg_settings`) grouped by
//! category, each category a header that folds. A row says the name, the value with its unit, the
//! context (when a change takes effect), the source, and marks a setting that waits for a restart.
//! The description is the row's second line.
//!
//! Every gesture is a method of [`AppState`] in `app/db/pg_settings.rs`.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Subscription, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState};
use kubiq_db::pg::PgSetting;

use crate::app::AppState;
use crate::state::db::db_tab_label;
use crate::state::db::pg_settings::{DbSettingsTab, value_text};
use crate::theme::{self, Family, Role};
use crate::ui::dock::TabInfo;
use crate::ui::kit::{badge, elided, field, icon_button_if, loading, type_tag};
use crate::ui::viewer::note;

use super::table::{bar, click, eid, muted, strip};

/// The name column's width at `ui_scale = 1.0`.
const NAME_WIDTH: f32 = 260.0;
/// The value column's width at `ui_scale = 1.0`.
const VALUE_WIDTH: f32 = 200.0;

/// The widgets one Settings panel owns, built in `app/db/pg_settings.rs` where there is a
/// `Window`.
pub struct SettingsWidgets {
    pub filter: Entity<InputState>,
    pub _subscriptions: Vec<Subscription>,
}

impl SettingsWidgets {
    pub fn of(tab: &DbSettingsTab) -> Option<&Self> {
        tab.widgets.as_ref()?.downcast_ref()
    }
}

/// The tab: `Settings · <connection>`.
pub fn tab(app: &AppState, key: &str, cx: &App) -> TabInfo {
    let conn = app.db(cx).and_then(|db| {
        let tab = db.settings_tab(key)?;
        db.connection(tab.conn).map(|c| c.config.name.clone())
    });
    TabInfo {
        label: match conn {
            Some(conn) => format!("Settings \u{b7} {conn}").into(),
            None => db_tab_label(key).into(),
        },
        ..TabInfo::default()
    }
}

/// The panel body.
pub fn render(app: &AppState, key: &str, cx: &mut Context<AppState>) -> AnyElement {
    let Some(db) = app.db(cx) else {
        return note("No project", theme::text_faint());
    };
    let Some(tab) = db.settings_tab(key) else {
        return note(db_tab_label(key), theme::text_faint());
    };
    let Some(widgets) = SettingsWidgets::of(tab) else {
        return note("Opening settings…", theme::text_faint());
    };
    let restart = tab.pending_restart();
    let toolbar = bar()
        .pr_1()
        .gap_2()
        .child(
            field(theme::border(), false)
                .w(px(theme::scaled(NAME_WIDTH)))
                .h_full()
                .px_2()
                .child(Input::new(&widgets.filter).appearance(false)),
        )
        .child(icon_button_if(
            eid("db-settings-refresh", key),
            IconName::RotateCw,
            "Read the settings again",
            !tab.loading(),
            click(cx, key, |this, key, _, cx| {
                this.db_pg_settings_reload(key, cx)
            }),
        ))
        .child(div().flex_1())
        .when(restart > 0, |this| {
            this.child(badge(
                &format!("{restart} pending restart"),
                theme::warning(),
            ))
        })
        .child(muted("Read-only").pr_2());
    let body = match &tab.settings {
        Some(Ok(_)) => {
            let groups = tab.grouped();
            let empty = groups.is_empty();
            let mut rows: Vec<AnyElement> = Vec::new();
            for (category, settings) in groups {
                let folded = tab.folded.contains(&category);
                rows.push(header(&category, settings.len(), folded, key, cx));
                if !folded {
                    rows.extend(settings.into_iter().map(|s| row(s, key)));
                }
            }
            div()
                .id(eid("db-settings-list", key))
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
                            .child("No setting matches."),
                    )
                })
                .into_any_element()
        }
        Some(Err(error)) if !tab.loading() => {
            strip("db-settings-error", theme::danger(), error.clone()).into_any_element()
        }
        _ => div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .items_center()
            .justify_center()
            .child(loading(
                eid("db-settings-loading", key),
                Some("Loading settings…"),
            ))
            .into_any_element(),
    };
    div()
        .id(ElementId::Name(format!("db-settings:{key}").into()))
        .flex()
        .flex_col()
        .size_full()
        .min_w(px(0.))
        .min_h(px(0.))
        .bg(theme::pane_bg())
        .child(toolbar)
        .child(body)
        .into_any_element()
}

/// A category's header: a fold arrow, the name and the count.
fn header(
    category: &str,
    count: usize,
    folded: bool,
    key: &str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (tab_key, name) = (key.to_string(), category.to_string());
    div()
        .id(ElementId::Name(
            format!("db-settings-group:{key}:{category}").into(),
        ))
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .cursor_pointer()
        .bg(theme::surface_raised())
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .hover(|s| s.bg(theme::hover()))
        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
            this.db_pg_settings_fold(&tab_key, &name, cx)
        }))
        .child(
            gpui_component::Icon::new(if folded {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(theme::scaled(12.)))
            .text_color(theme::text_muted()),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(theme::font(Family::Chrome, Role::Label))
                .text_color(theme::text())
                .child(category.to_string()),
        )
        .child(muted(&format!("({count})")))
        .into_any_element()
}

/// One setting: the name, the value, the context and the source, then the description.
fn row(setting: &PgSetting, key: &str) -> AnyElement {
    let name = &setting.name;
    div()
        .flex()
        .flex_col()
        .flex_none()
        .px_2()
        .py_1()
        .gap_0p5()
        .border_b(px(theme::hairline()))
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div().flex_none().w(px(theme::scaled(NAME_WIDTH))).child(
                        elided(
                            ElementId::Name(format!("db-setting:{key}:{name}").into()),
                            name.clone(),
                            theme::text(),
                            theme::font(Family::Chrome, Role::Body),
                        )
                        .font_family(theme::MONO_FONT),
                    ),
                )
                .child(
                    div().flex_none().w(px(theme::scaled(VALUE_WIDTH))).child(
                        elided(
                            ElementId::Name(format!("db-setting-value:{key}:{name}").into()),
                            value_text(setting),
                            theme::accent(),
                            theme::font(Family::Chrome, Role::Body),
                        )
                        .font_family(theme::MONO_FONT),
                    ),
                )
                .child(type_tag(&setting.context))
                .child(muted(&setting.source))
                .when(setting.pending_restart, |this| {
                    this.child(badge("pending restart", theme::warning()))
                }),
        )
        .child(elided(
            ElementId::Name(format!("db-setting-desc:{key}:{name}").into()),
            setting.short_desc.clone(),
            theme::text_faint(),
            theme::font(Family::Chrome, Role::Meta),
        ))
        .into_any_element()
}
