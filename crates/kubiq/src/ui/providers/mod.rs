//! The project providers on screen: the parts every surface draws, and the settings.
//!
//! | File | What it draws |
//! |---|---|
//! | this one | the provider's mark, a category's cue, the link button, and the list section |
//! | `page` | the settings of one project provider |
//! | `dialogs` | *Add project provider* and *Explore* |
//! | `ways` | *Ways to work* |
//!
//! No code in this module names a provider. The words come from
//! [`kubiq_proto::providers::Words`], and what is drawn comes from
//! [`kubiq_proto::providers::Traits`].

mod dialogs;
mod page;
mod ways;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, IntoElement, ParentElement,
    SharedString, Styled, Window, div, px,
};
use gpui_component::{Icon, IconName};
use kubiq_proto::providers::{Category, ProviderRow};
use kubiq_proto::tasksrc::Binding;

use crate::app::AppState;
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier, register,
};
use crate::ext::{Registry, ids};
use crate::state::providers::named;
use crate::state::providers_page::{ProvidersMenu, container_name, to_do, totals_line};
use crate::state::settings::Status;
use crate::theme::{self, Family, Role};
use crate::ui::kit::{
    ListHeader, Picker, PickerStyle, icon_button, list_row_with, loading, mono, primary_button,
    record_list, row_verb, section_bar, section_page, state_chip, status_line, type_tag,
};
use crate::ui::{handler, indexed};

pub use dialogs::{add_dialog, explore_dialog};

// ── Parts for every surface ─────────────────────────────────────────

/// The square of a project provider: its colour. A colour alone says nothing, so a name is always
/// beside it. A draft has a faint square.
pub fn mark_square(binding: &Binding) -> gpui::Div {
    div()
        .flex_none()
        .size(px(8.))
        .rounded(px(2.))
        .bg(if binding.setup.draft {
            theme::text_faint()
        } else {
            theme::project_colour(binding.setup.colour)
        })
}

/// The mark of a project provider: its square and its short name.
pub fn mark(binding: &Binding) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .min_w(px(0.))
        .child(mark_square(binding))
        .child(
            div()
                .truncate()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(SharedString::from(binding.title().to_string())),
        )
}

/// The colour of a category. Use it only through [`category_cue`], which adds a shape and a word.
pub fn category_colour(category: Category) -> gpui::Rgba {
    match category {
        Category::Proposed => theme::text_faint(),
        Category::Active => theme::info(),
        Category::Review => theme::warning(),
        Category::Done => theme::success(),
        Category::Dropped => theme::danger(),
    }
}

/// A state as a shape and a word: a hollow circle before the work, a filled one after it starts,
/// and a bar for what was dropped. `word` is the provider's name of the state.
pub fn category_cue(category: Category, word: &str) -> gpui::Div {
    let colour = category_colour(category);
    let shape = match category {
        Category::Proposed => div()
            .size(px(8.))
            .rounded_full()
            .border_1()
            .border_color(colour),
        Category::Dropped => div().w(px(8.)).h(px(2.)).bg(colour),
        _ => div().size(px(8.)).rounded_full().bg(colour),
    };
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(shape.flex_none())
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Meta))
                .text_color(theme::text_muted())
                .child(SharedString::from(word.to_string())),
        )
}

/// The button that opens something at its provider. The globe means that and nothing else.
pub fn open_at_provider(
    id: impl Into<ElementId>,
    url: String,
    tip: &str,
) -> gpui::Stateful<gpui::Div> {
    icon_button(
        id,
        IconName::Globe,
        tip.to_string(),
        false,
        move |_, _, cx| cx.open_url(&url),
    )
}

// ── Shared by the settings files ────────────────────────────────────

/// A method on the root view as a click handler.
fn click(
    view: &Entity<AppState>,
    f: impl Fn(&mut AppState, &mut Window, &mut Context<AppState>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |_, window, cx| {
        view.update(cx, |this, cx| f(this, window, cx));
    }
}

fn faint(text: &str) -> gpui::Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_faint())
        .child(SharedString::from(text.to_string()))
}

/// A picker of the settings pages. `unset` is what it reads when nothing is picked.
struct Choice<'a> {
    id: String,
    menu: ProvidersMenu,
    unset: &'a str,
    items: Vec<String>,
    selected: Option<usize>,
    search: bool,
}

impl Choice<'_> {
    fn draw(
        self,
        app: &AppState,
        view: &Entity<AppState>,
        on_pick: impl Fn(&mut AppState, usize, &mut Window, &mut Context<AppState>) + 'static,
    ) -> AnyElement {
        let label = self
            .selected
            .and_then(|at| self.items.get(at).cloned())
            .unwrap_or_else(|| self.unset.to_string());
        let open = app.providers_menu_open(&self.menu);
        let menu = self.menu;
        let mut picker = Picker::new(ElementId::Name(self.id.into()), label)
            .items(self.items)
            .style(PickerStyle::Field)
            .above_modal()
            .open(open)
            .on_toggle(handler(view, move |this, _, cx| {
                this.open_providers_menu(menu.clone(), cx)
            }))
            .on_dismiss(handler(view, |this, _, cx| this.close_providers_menu(cx)))
            .on_pick(indexed(view, move |this, at, window, cx| {
                this.close_providers_menu(cx);
                on_pick(this, at, window, cx);
            }));
        if self.search {
            picker = picker.searchable();
        }
        if let Some(at) = self.selected {
            picker = picker.selected(at);
        }
        div()
            .w(px(theme::SETTINGS_CONTROL_WIDTH))
            .flex_none()
            .child(picker)
            .into_any_element()
    }
}

// ── The list ────────────────────────────────────────────────────────

/// Register the two sections of the project dialog.
pub fn settings_sections(reg: &mut Registry<SettingsSectionSpec>) {
    register(
        reg,
        SettingsSectionSpec {
            id: ids::PROJECT_PROVIDERS,
            container: SettingsContainer::Project,
            group: ids::SETTINGS_PROJECT_CORE,
            label: "Project providers",
            icon: || Icon::new(IconName::Globe),
            gate: SectionGate::WithRecord,
            tier: Tier::Stable,
            keywords: &[
                "project provider",
                "tracker",
                "github",
                "azure devops",
                "jira",
                "issues",
                "work items",
                "pull requests",
                "board",
            ],
            on_show: Some(|app, cx| app.on_show_providers(cx)),
            render: |ctx, window, cx| match ctx.app.providers.page {
                Some(_) => page::provider_page(ctx.app, window, cx),
                None => list(ctx, cx),
            },
        },
    );
    register(
        reg,
        SettingsSectionSpec {
            id: ids::PROJECT_WAYS,
            container: SettingsContainer::Project,
            group: ids::SETTINGS_PROJECT_CORE,
            label: "Ways to work",
            icon: || Icon::new(IconName::RefreshCw),
            gate: SectionGate::WithRecord,
            tier: Tier::Stable,
            keywords: &["live", "local steps", "copy", "sync", "in step", "mission"],
            on_show: Some(|app, cx| app.settle_providers(cx)),
            render: |ctx, window, cx| match ctx.app.tasksrc.copies {
                Some(_) => crate::ui::tasksrc::copies_page(ctx.app, window, cx),
                None => ways::section(ctx.app, cx),
            },
        },
    );
}

fn list(ctx: &SectionCtx<'_>, cx: &mut Context<AppState>) -> AnyElement {
    let app = ctx.app;
    let view = cx.entity();
    let state = &app.providers;
    let add = primary_button(
        "providers-add",
        Some(IconName::Plus),
        "Add project provider",
        click(&view, |this, _, cx| this.open_add_provider(cx)),
    )
    .into_any_element();
    let mut body = vec![
        faint(
            "The remote projects this Kubiq project works with. Each one gives work items, pull \
             requests, or both.",
        )
        .into_any_element(),
    ];
    if state.loaded {
        let rows = state
            .rows
            .iter()
            .map(|row| list_row(app, row, &view))
            .collect();
        body.push(record_list(
            "providers",
            ListHeader::untitled(state.rows.len(), None),
            rows,
            faint("No project providers. Add one to see its work items and its pull requests.")
                .into_any_element(),
        ));
    } else {
        body.push(loading("providers-loading", Some("Reading\u{2026}")).into_any_element());
    }
    section_page(
        "providers",
        section_bar(
            "providers",
            "Project providers",
            state.loaded.then_some(state.rows.len()),
            None,
            None,
            Some(add),
        ),
        body,
    )
}

fn list_row(app: &AppState, row: &ProviderRow, view: &Entity<AppState>) -> AnyElement {
    let binding = &row.binding;
    let id = binding.id;
    let info = app.providers.info(binding);
    let traits = info.map(|info| info.traits.clone()).unwrap_or_default();
    let connection = app
        .connection(binding.connection)
        .map_or("connection not found", |held| held.label.as_str());
    let product = info.map_or(binding.provider.as_str(), |info| info.label);
    let mut detail = vec![named(product, connection)];
    if !binding.container.as_str().is_empty() {
        detail.push(format!(
            "{} {}",
            traits.words.container,
            container_name(binding)
        ));
    }
    let mut chips = Vec::new();
    if binding.setup.draft {
        chips.push(type_tag("Draft"));
    } else {
        if binding.tracks() {
            chips.push(type_tag(&traits.words.items));
        }
        if binding.forges() {
            chips.push(type_tag("Pull requests"));
        }
    }
    let sub = if binding.setup.draft {
        Some(faint(&to_do(binding, &traits)).into_any_element())
    } else if let Some(why) = &row.refused {
        chips.push(state_chip("Refused", theme::danger(), 1.0).into_any_element());
        Some(status_line(Status::Error, &why.to_string()))
    } else {
        app.providers
            .totals
            .get(&id)
            .map(|found| mono(totals_line(found.matches, found.mine), theme::text_muted()))
            .map(IntoElement::into_any_element)
    };
    let open = row_verb(
        ElementId::Name(format!("providers-open-{id}").into()),
        if binding.setup.draft {
            "Continue"
        } else {
            "Edit"
        },
        info.is_some(),
        "This build does not have this provider",
        click(view, move |this, _, cx| this.open_provider(id, cx)),
    );
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(mark_square(binding))
        .child(div().flex_1().min_w(px(0.)).child(list_row_with(
            ElementId::Name(format!("providers-row-{id}").into()),
            binding.title(),
            &detail.join(" \u{b7} "),
            chips,
            vec![open],
            sub,
        )))
        .when(binding.setup.draft, |this| {
            this.text_color(theme::text_muted())
        })
        .into_any_element()
}
