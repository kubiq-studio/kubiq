//! The internal browser's two settings pages: the application's (search engine, the common
//! profile) and the project's (history, a private profile). Registered the way task sync is —
//! contributions to the settings container, with neither container module touched.

use gpui::{AnyElement, Context, IntoElement, Window, div};
use gpui_component::{Icon, IconName};

use kubiq_proto::ids::ProjectId;

use crate::app::AppState;
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier, register,
};
use crate::ext::{Registry, ids};
use crate::state::MenuId;
use crate::state::browser::{Profile, SearchEngine};
use crate::state::settings::Status;
use crate::ui::kit::{
    Picker, check_box, ghost_button, ghost_button_if, inline_confirm, section_bar, section_page,
    setting_row,
};
use crate::ui::{handler, indexed};

pub fn settings_sections(reg: &mut Registry<SettingsSectionSpec>) {
    if crate::IN_PAGE {
        return;
    }
    register(
        reg,
        SettingsSectionSpec {
            id: ids::BROWSER_APP,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_INTERFACE,
            label: "Browser",
            icon: || Icon::new(crate::ui::kit::KubiqIcon::SettingsBrowser),
            gate: SectionGate::Always,
            tier: Tier::Stable,
            keywords: &[
                "browser",
                "search engine",
                "duckduckgo",
                "google",
                "cookies",
                "profile",
                "web",
            ],
            on_show: None,
            render: app_page,
        },
    );
    register(
        reg,
        SettingsSectionSpec {
            id: ids::PROJECT_BROWSER,
            container: SettingsContainer::Project,
            group: ids::SETTINGS_PROJECT_CONTENT,
            label: "Browser",
            icon: || Icon::new(crate::ui::kit::KubiqIcon::SettingsBrowser),
            gate: SectionGate::WithRecord,
            tier: Tier::Stable,
            keywords: &[
                "browser",
                "history",
                "private profile",
                "cookies",
                "clear history",
                "web",
            ],
            on_show: None,
            render: project_page,
        },
    );
}

fn app_page(ctx: &SectionCtx<'_>, _: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let app = ctx.app;
    let view = cx.entity();
    let engine = app.browser_engine();
    let pending = app.workbench.settings.row_confirm.as_deref();
    let reset = if pending == Some("app-settings-browser-reset") {
        inline_confirm(
            "app-settings-browser-reset",
            "Erase the common cookies, storage and cache?",
            "Reset",
            "Keep",
            true,
            cx.listener(|this, _, _, cx| {
                this.keep_row(cx);
                this.reset_browser_profile(Profile::Common, cx);
                this.toast(Status::Ok, "Profile reset.", cx);
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )
    } else {
        ghost_button(
            "app-settings-browser-reset",
            None,
            "Reset profile",
            cx.listener(|this, _, _, cx| {
                this.ask_row_delete("app-settings-browser-reset".to_string(), cx)
            }),
        )
        .into_any_element()
    };
    section_page(
        "app-browser",
        section_bar("app-browser", "Browser", None, None, None, None),
        vec![
            setting_row(
                "Search engine",
                "Where the address field sends a search.",
                Picker::new("app-settings-browser-engine", engine.label())
                    .above_modal()
                    .icon(IconName::Search)
                    .items(SearchEngine::ALL.map(|e| e.label()))
                    .selected(
                        SearchEngine::ALL
                            .iter()
                            .position(|e| *e == engine)
                            .unwrap_or(0),
                    )
                    .open(app.workbench.open_menu == Some(MenuId::BrowserEngine))
                    .on_toggle(handler(&view, |this, _, cx| {
                        this.open_menu(MenuId::BrowserEngine, cx)
                    }))
                    .on_dismiss(handler(&view, |this, _, cx| this.close_menu(cx)))
                    .on_pick(indexed(&view, |this, index, _, cx| {
                        this.close_menu(cx);
                        if let Some(engine) = SearchEngine::ALL.get(index) {
                            this.set_browser_engine(*engine, cx);
                        }
                    }))
                    .into_any_element(),
            ),
            setting_row(
                "Persist profile",
                "Keep the common profile on disk. Off, its tabs forget cookies and storage when \
                 they close.",
                check_box(
                    "app-settings-browser-persist",
                    app.workbench.settings.ui.browser_persist,
                    cx.listener(|this, _, _, cx| {
                        let now = this.workbench.settings.ui.browser_persist;
                        this.set_browser_persist_common(!now, cx)
                    }),
                )
                .into_any_element(),
            ),
            setting_row(
                "Common profile",
                "The cookies, storage and cache every project's browser shares unless it has a \
                 private profile. Open tabs keep what they loaded until they are reopened.",
                reset,
            ),
        ],
    )
}

fn project_page(ctx: &SectionCtx<'_>, _: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let bar = section_bar("project-browser", "Browser", None, None, None, None);
    let Some(project) = ctx.project else {
        return section_page("project-browser", bar, Vec::new());
    };
    let private = ctx.app.browser_private(project);
    let pending = ctx.app.workbench.settings.row_confirm.as_deref();
    let reset = if !private {
        ghost_button_if(
            "project-settings-browser-reset",
            None,
            "Reset profile",
            false,
            "Only available while the profile is private",
            |_, _, _| {},
        )
        .into_any_element()
    } else if pending == Some("project-settings-browser-reset") {
        inline_confirm(
            "project-settings-browser-reset",
            "Erase private cookies, storage and cache?",
            "Reset",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| {
                this.keep_row(cx);
                this.reset_browser_profile(Profile::Private(project), cx);
                this.toast(Status::Ok, "Profile reset.", cx);
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )
    } else {
        ghost_button(
            "project-settings-browser-reset",
            None,
            "Reset profile",
            cx.listener(|this, _, _, cx| {
                this.ask_row_delete("project-settings-browser-reset".to_string(), cx)
            }),
        )
        .into_any_element()
    };
    let history = if pending == Some("project-settings-browser-history") {
        inline_confirm(
            "project-settings-browser-history",
            "Clear history?",
            "Clear",
            "Keep",
            true,
            cx.listener(move |this, _, _, cx| {
                this.keep_row(cx);
                this.clear_browser_history(project, cx);
                this.toast(Status::Ok, "History cleared.", cx);
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        )
    } else {
        ghost_button(
            "project-settings-browser-history",
            None,
            "Clear history",
            cx.listener(|this, _, _, cx| {
                this.ask_row_delete("project-settings-browser-history".to_string(), cx)
            }),
        )
        .into_any_element()
    };
    section_page(
        "project-browser",
        bar,
        vec![
            setting_row(
                "History",
                "The pages the address field offers again.",
                history,
            ),
            setting_row(
                "Private profile",
                "Keep this project's cookies, storage and cache apart from the common profile. \
                 Tabs already open keep the profile they were opened on until they are reopened.",
                check_box(
                    "project-settings-browser-private",
                    private,
                    cx.listener(move |this, _, _, cx| {
                        let now = this.browser_private(project);
                        this.set_browser_private(project, !now, cx)
                    }),
                )
                .into_any_element(),
            ),
            persist_row(ctx, private, project, cx),
            setting_row(
                "Private profile data",
                "Clears this project's private cookies, storage and cache. Only available while the \
                 profile is private.",
                reset,
            ),
        ],
    )
}

/// The private profile's "Persist profile" flag: drawn only while the profile is private.
fn persist_row(
    ctx: &SectionCtx<'_>,
    private: bool,
    project: ProjectId,
    cx: &mut Context<AppState>,
) -> AnyElement {
    if !private {
        return div().into_any_element();
    }
    setting_row(
        "Persist profile",
        "Keep the private profile on disk. Off, its tabs forget cookies and storage when they \
         close.",
        check_box(
            "project-settings-browser-persist",
            ctx.app.browser_persist(project),
            cx.listener(move |this, _, _, cx| {
                let now = this.browser_persist(project);
                this.set_browser_persist_private(project, !now, cx)
            }),
        )
        .into_any_element(),
    )
}
