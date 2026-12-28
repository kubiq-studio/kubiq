//! The two "Spaces" settings sections: which spaces run, which parts of their API they may use, and
//! what the manifest of each one asks for.
//!
//! The application and each project have rules of their own (`HostSettings::spaces`). A project that
//! says nothing follows the application.

use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window, div, px, relative,
};
use gpui_component::{Icon, IconName};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::spaces::{SpaceRules, SpaceSettings};
use kubiq_spaces::manifest::Manifest;
use kubiq_spaces::permissions::{self, PermissionRow, Risk};
use kubiq_spaces::scopes::{self, ScopeInfo};
use kubiq_spaces::work::{Kind, Listed};

use crate::app::AppState;
use crate::ext::settings::{
    SectionCtx, SectionGate, SettingsContainer, SettingsSectionSpec, Tier, register as add,
};
use crate::ext::{Registry, ids};
use crate::state::windows::WindowRegistry;
use crate::state::workbench::ProjectSettingsMode;
use crate::theme::{self, Family, Role};
use crate::ui::indexed;
use crate::ui::kit::{
    self, KubiqIcon, Status, check_box, choice_group, ghost_button_if, icon_button, label_block,
    list_row_marked, mono, section_bar, section_label, section_note, section_page, setting_row,
    state_chip, status_line, type_tag,
};
use crate::ui::spaces::{pick, tone};

pub fn register(reg: &mut Registry<SettingsSectionSpec>) {
    const WORDS: &[&str] = &[
        "spaces",
        "space",
        "typescript",
        "permissions",
        "scopes",
        "manifest",
        "signature",
        "run programs",
        "clipboard",
        "package",
    ];
    add(
        reg,
        SettingsSectionSpec {
            id: ids::SPACES_APP,
            container: SettingsContainer::App,
            group: ids::SETTINGS_APP_SYSTEM,
            label: "Spaces",
            icon: || Icon::new(KubiqIcon::ModeSpaces),
            gate: SectionGate::Always,
            tier: Tier::Stable,
            keywords: WORDS,
            on_show: Some(|app, cx| {
                let front = app.project(cx);
                app.ask_space_list(front, cx)
            }),
            render: app_page,
        },
    );
    add(
        reg,
        SettingsSectionSpec {
            id: ids::PROJECT_SPACES,
            container: SettingsContainer::Project,
            group: ids::SETTINGS_PROJECT_CONTENT,
            label: "Spaces",
            icon: || Icon::new(KubiqIcon::ModeSpaces),
            gate: SectionGate::WithRecord,
            tier: Tier::Stable,
            keywords: WORDS,
            on_show: Some(|app, cx| {
                let dialog = app.workbench.project_settings.as_ref();
                if let Some(ProjectSettingsMode::Edit { project }) = dialog.map(|d| &d.mode) {
                    app.ask_space_list(Some(*project), cx)
                }
            }),
            render: project_page,
        },
    );
}

/// The rules that a page shows: those of the application, or those of one project over them.
#[derive(Clone, Copy)]
struct Layer<'a> {
    rules: &'a SpaceSettings,
    /// The project that owns the page. `None` is the application.
    project: Option<ProjectId>,
}

impl Layer<'_> {
    /// What this layer says itself.
    fn own(&self, get: &dyn Fn(&SpaceRules) -> Option<bool>) -> Option<bool> {
        match self.project {
            None => get(&self.rules.app),
            Some(project) => self.rules.projects.get(&project).and_then(get),
        }
    }

    /// What holds when this layer says nothing.
    fn inherited(&self, get: &dyn Fn(&SpaceRules) -> Option<bool>) -> bool {
        self.project
            .and_then(|_| get(&self.rules.app))
            .unwrap_or(true)
    }

    fn holds(&self, get: &dyn Fn(&SpaceRules) -> Option<bool>) -> bool {
        self.own(get).unwrap_or_else(|| self.inherited(get))
    }
}

/// How one switch is written. `None` follows the next layer.
type Put = Rc<dyn Fn(&mut SpaceRules, Option<bool>)>;

/// Default, On or Off.
fn three_way(
    id: String,
    layer: Layer,
    get: &dyn Fn(&SpaceRules) -> Option<bool>,
    put: Put,
    cx: &mut Context<AppState>,
) -> AnyElement {
    const WANTS: [Option<bool>; 3] = [None, Some(true), Some(false)];
    let project = layer.project;
    let own = layer.own(get);
    let default = match layer.inherited(get) {
        true => "Default (on)",
        false => "Default (off)",
    };
    choice_group(
        SharedString::from(id.clone()),
        &[(default, None), ("On", None), ("Off", None)],
        WANTS.iter().position(|want| *want == own).unwrap_or(0),
        true,
        indexed(&cx.entity(), move |app: &mut AppState, ix, _, cx| {
            app.change_space_rules(project, |rules| put(rules, WANTS[ix]), cx)
        }),
    )
    .flex_none()
    .debug_selector(move || id)
    .into_any_element()
}

/// On or off for the application, and [`three_way`] for a project. The application writes only an
/// "off", because an absent rule is an "on" there.
fn switch(
    id: String,
    layer: Layer,
    get: &dyn Fn(&SpaceRules) -> Option<bool>,
    put: Put,
    cx: &mut Context<AppState>,
) -> AnyElement {
    if layer.project.is_some() {
        return three_way(id, layer, get, put, cx);
    }
    let on = layer.holds(get);
    check_box(
        SharedString::from(id.clone()),
        on,
        cx.listener(move |app, _, _, cx| {
            app.change_space_rules(None, |rules| put(rules, on.then_some(false)), cx)
        }),
    )
    .debug_selector(move || id)
    .into_any_element()
}

fn app_page(ctx: &SectionCtx<'_>, _: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let layer = Layer {
        rules: &ctx.app.workbench.settings.host.spaces,
        project: None,
    };
    page("app-spaces", ctx.app, layer, cx)
}

fn project_page(ctx: &SectionCtx<'_>, _: &Window, cx: &mut Context<AppState>) -> AnyElement {
    let Some(project) = ctx.project else {
        let bar = section_bar("project-spaces", "Spaces", None, None, None, None);
        return section_page("project-spaces", bar, Vec::new());
    };
    let layer = Layer {
        rules: &ctx.app.workbench.settings.host.spaces,
        project: Some(WindowRegistry::read(cx).project_of(project)),
    };
    page("project-spaces", ctx.app, layer, cx)
}

fn page(id: &str, app: &AppState, layer: Layer, cx: &mut Context<AppState>) -> AnyElement {
    let list = &app.workbench.settings.spaces;
    let project = list.project;
    let refresh = ghost_button_if(
        SharedString::from(format!("{id}-refresh")),
        Some(IconName::RotateCw),
        "Refresh",
        !list.loading,
        "Loading the list",
        cx.listener(move |app, _, _, cx| app.ask_space_list(project, cx)),
    );
    let mut body = vec![section_note(
        "A change applies at once. A running space whose rules change starts again.",
    )];
    if cfg!(not(target_os = "linux")) {
        body.push(status_line(
            Status::Warning,
            "On this system the process of a space is not fully locked in. Run only spaces that you trust.",
        ));
    }
    body.push(setting_row(
        "Run spaces",
        "Off: no space runs, and the running ones stop.",
        switch(
            format!("{id}-run"),
            layer,
            &|rules| rules.enabled,
            Rc::new(|rules, on| rules.set_enabled(None, on)),
            cx,
        ),
    ));
    body.push(section_label("Parts of the API for all spaces").into_any_element());
    body.push(section_note(
        "A part that is off is off for every space. A part that is on still needs the answer of the user.",
    ));
    for info in &scopes::ALL {
        body.push(scope_row(id, info, layer, cx));
    }
    body.push(section_label("The spaces").into_any_element());
    // The library shows the built-in examples under the same switch.
    let examples = app.offers(Tier::Dev);
    // The rules of a project do not count for a space of the application, so its page has none.
    let shown = |space: &Listed| {
        let counts = layer.project.is_none() || !space.is_app();
        counts && (examples || space.kind != Kind::Example)
    };
    match &list.listed {
        None => body.push(
            kit::loading(
                SharedString::from(format!("{id}-loading")),
                Some("Loading spaces"),
            )
            .into_any_element(),
        ),
        Some(Err(why)) => body.push(status_line(
            Status::Error,
            &format!("The list of spaces did not load: {why}"),
        )),
        Some(Ok(spaces)) if !spaces.iter().any(shown) => {
            body.push(section_note("There are no spaces yet."))
        }
        Some(Ok(spaces)) => {
            let open = list.expanded.as_deref();
            let rows = spaces
                .iter()
                .filter(|space| shown(space))
                .map(|space| space_row(id, space, open == Some(space.path.as_str()), layer, cx));
            let rows: Vec<AnyElement> = rows.collect();
            body.push(div().flex().flex_col().children(rows).into_any_element());
        }
    }
    section_page(
        id,
        section_bar(
            id,
            "Spaces",
            None,
            None,
            None,
            Some(refresh.into_any_element()),
        ),
        body,
    )
}

/// A label, its note, the names of the API and a control.
fn scope_line(info: &ScopeInfo, under: Option<AnyElement>, control: AnyElement) -> AnyElement {
    div()
        .w(relative(1.))
        .py_2()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x_6()
        .gap_y_2()
        .border_b_1()
        .border_color(theme::border())
        .child(
            div()
                .flex_1()
                .min_w(px(220.))
                .flex()
                .flex_col()
                .gap_0p5()
                .child(label_block(info.label, info.note))
                .child(
                    mono(info.api, theme::text_faint())
                        .text_size(theme::font(Family::Content, Role::Micro)),
                )
                .children(under),
        )
        .child(control)
        .into_any_element()
}

fn scope_row(id: &str, info: &ScopeInfo, layer: Layer, cx: &mut Context<AppState>) -> AnyElement {
    let (key, scope) = (info.id, info.scope);
    let control = switch(
        format!("{id}-scope-{key}"),
        layer,
        &|rules| rules.scopes.get(key).copied(),
        Rc::new(move |rules, on| rules.set_scope(None, scope, on)),
        cx,
    );
    scope_line(info, None, control)
}

fn kind(space: &Listed) -> &'static str {
    match space.kind {
        Kind::Example => "Example",
        Kind::Mine => "Library",
        Kind::Project => "Project",
        Kind::Added => "Added folder",
        Kind::Package => "Package",
    }
}

fn space_row(
    page: &str,
    space: &Listed,
    open: bool,
    layer: Layer,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let id = format!("{page}-space-{}", space.path);
    let icon = space.icon.as_deref().and_then(tone::icon);
    let icon = icon.unwrap_or_else(|| Icon::new(IconName::Frame));
    let mut chips = Vec::new();
    let mut actions = Vec::new();
    if space.error.is_none() {
        if !layer.holds(&|rules| rules.enabled) {
            chips.push(state_chip("Off for all spaces", theme::warning(), 1.0).into_any_element());
        }
        let (of, name) = (space.id.clone(), space.id.clone());
        actions.push(switch(
            format!("{id}-run"),
            layer,
            &move |rules| rules.spaces.get(&of)?.enabled,
            Rc::new(move |rules, on| rules.set_enabled(Some(&name), on)),
            cx,
        ));
    }
    chips.push(type_tag(kind(space)));
    let path = space.path.clone();
    actions.push(
        icon_button(
            SharedString::from(format!("{id}-more")),
            match open {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            },
            match open {
                true => "Hide the manifest",
                false => "Show the manifest",
            },
            false,
            cx.listener(move |app, _, _, cx| {
                let page = &mut app.workbench.settings.spaces;
                page.expanded = (!open).then(|| path.clone());
                cx.notify();
            }),
        )
        .into_any_element(),
    );
    let detail = match (space.id.is_empty(), space.version.is_empty()) {
        (true, _) => space.path.clone(),
        (false, true) => space.id.clone(),
        (false, false) => format!("{} \u{b7} {}", space.id, space.version),
    };
    let error = space
        .error
        .as_ref()
        .map(|why| status_line(Status::Error, why));
    let more = open.then(|| inspector(&id, space, layer, cx));
    let under = (error.is_some() || more.is_some()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(error)
            .children(more)
            .into_any_element()
    });
    list_row_marked(
        SharedString::from(id.clone()),
        Some(icon),
        &space.name,
        &detail,
        chips,
        actions,
        under,
    )
}

fn meta(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// One fact of a manifest. A long value is whole on hover.
fn fact(id: &str, label: &'static str, ix: usize, value: String) -> AnyElement {
    div()
        .flex()
        .gap_3()
        .child(meta(label).w(px(130.)).flex_none())
        .child(kit::elided(
            SharedString::from(format!("{id}-{label}-{ix}")),
            value,
            theme::text(),
            theme::font(Family::Content, Role::Meta),
        ))
        .into_any_element()
}

/// The facts that a manifest states, as `(label, value)`.
fn facts(m: &Manifest) -> Vec<(&'static str, String)> {
    let mut out = vec![("Entry", m.space.entry.clone())];
    out.push(("API", m.space.api.clone().unwrap_or("Not stated".into())));
    out.push((
        "Limits",
        format!(
            "{} MB of memory, {} ms for one step",
            m.limits.memory_mb, m.limits.step_ms
        ),
    ));
    out.extend(m.libs.iter().map(|(name, lib)| {
        let hash = lib.sha256.as_deref().unwrap_or("no hash");
        ("Library", format!("{name}: {}, {hash}", lib.path))
    }));
    let web = m.web.connect.iter().chain(&m.web.resource);
    out.extend(web.map(|origin| ("Web origin", origin.clone())));
    out
}

/// The manifest of a space, for a person who looks at it before the space runs.
fn inspector(id: &str, space: &Listed, layer: Layer, cx: &mut Context<AppState>) -> AnyElement {
    let mut lines = vec![
        ("Path", space.path.clone()),
        ("Source", kind(space).to_string()),
    ];
    if let Some(signer) = &space.signer {
        lines.push(("Signed by", permissions::short(signer)));
    } else if space.kind == Kind::Package {
        lines.push(("Signed by", "Nobody".into()));
    }
    lines.extend(space.manifest.as_deref().map(facts).unwrap_or_default());
    let lines = lines.into_iter().enumerate();
    let lines: Vec<AnyElement> = lines.map(|(ix, (l, v))| fact(id, l, ix, v)).collect();

    let effective = layer.rules.effective(layer.project, &space.id);
    let asks: Vec<AnyElement> = space
        .asks
        .iter()
        .map(|row| ask_line(row, row.scopes.iter().any(|s| effective.off.contains(s))))
        .collect();
    let silent = asks.is_empty() && space.manifest.is_some();

    let mut parts = Vec::new();
    if space.error.is_none() && !space.scopes.is_empty() {
        parts.push(section_label("Parts of the API for this space").into_any_element());
        parts.push(section_note(
            "The rule for all spaces and the rule for this space must both be on. An On here does not turn on a part that is off for all spaces.",
        ));
        for scope in &space.scopes {
            parts.push(space_scope_row(id, &space.id, scope.info(), layer, cx));
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .when(!space.description.is_empty(), |this| {
            this.child(meta(space.description.clone()))
        })
        .child(div().flex().flex_col().gap_1().children(lines))
        .when(!asks.is_empty(), |this| {
            this.child(section_label("Permissions in the manifest"))
                .child(div().flex().flex_col().gap_1().children(asks))
        })
        .when(silent, |this| {
            this.child(section_note("No permission required."))
        })
        .children(parts)
        .into_any_element()
}

fn space_scope_row(
    id: &str,
    space: &str,
    info: &ScopeInfo,
    layer: Layer,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let (key, scope) = (info.id, info.scope);
    let (of, name) = (space.to_string(), space.to_string());
    let own = move |rules: &SpaceRules| rules.spaces.get(&of)?.scopes.get(key).copied();
    let all = layer.holds(&|rules| rules.scopes.get(key).copied());
    let (kind, words) = match (all, layer.holds(&own)) {
        (false, _) => (Status::Warning, "Off for all spaces"),
        (true, false) => (Status::Warning, "Off for this space"),
        (true, true) => (Status::Ok, "On"),
    };
    let control = three_way(
        format!("{id}-scope-{key}"),
        layer,
        &own,
        Rc::new(move |rules, on| rules.set_scope(Some(&name), scope, on)),
        cx,
    );
    scope_line(info, Some(status_line(kind, words)), control)
}

/// One row of a consent card, to read. `off` says that the settings take it off the card.
pub fn ask_line(row: &PermissionRow, off: bool) -> AnyElement {
    let (ink, risk) = match row.risk {
        Risk::High => (theme::danger(), "High risk"),
        Risk::Medium => (theme::warning(), "Medium risk"),
        Risk::Low => (theme::text_muted(), "Low risk"),
    };
    let (ink, text) = match off {
        true => (theme::text_faint(), theme::text_faint()),
        false => (ink, theme::text()),
    };
    let size = theme::font(Family::Chrome, Role::Micro);
    div()
        .px_3()
        .py_1()
        .border_l(px(theme::accent_edge()))
        .border_color(ink)
        .bg(theme::surface())
        .child(
            div()
                .text_size(theme::font(Family::Chrome, Role::Body))
                .text_color(text)
                .child(row.text.clone()),
        )
        .children((row.description.iter()).map(|text| pick::field("Description", text)))
        .child(
            div()
                .flex()
                .gap_2()
                .child(mono(risk, ink).flex_none().text_size(size))
                .when(off, |this| {
                    this.child(
                        mono("Off in the settings", theme::warning())
                            .flex_none()
                            .text_size(size),
                    )
                }),
        )
        .into_any_element()
}
