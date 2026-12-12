//! The skills and MCP servers catalog: two settings sections, each drawn twice — for the
//! application's layer in Settings and for one project's own layer in its dialog — and the four
//! drill-in pages they open in place of their lists (D4): "Add skill" and its repository browser,
//! "Add source", the MCP form and the registry search.
//!
//! One component per section with the layer as a parameter, in the shape of [`crate::ui::tools`]:
//! the rows and the actions are the same, and only which list is behind them differs. A project
//! section adds what it inherits under "From the application", in the same row layout with an
//! "Inherited" chip and no actions — a global is edited where it was written.

use gpui::{
    AnyElement, Context, ElementId, Focusable, IntoElement, ParentElement, SharedString, Styled,
    Window, div, px,
};
use gpui_component::IconName;
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use kubiq_proto::catalog::{
    CatalogMcp, McpKind, McpParamKind, RegistryMcpInfo, RemoteSkillInfo, SkillInfo,
    SkillOriginInfo, SkillSourceInfo, SkillSourceKindInfo,
};
use kubiq_proto::ids::ProjectId;
use kubiq_proto::mcp::{McpAuthStatus, McpSignInStage};

use crate::app::AppState;
use crate::state::catalog::{
    SkillBrowse, kind_label, mcp_ready, mcp_section, mcp_summary, skills_section,
};
use crate::theme;
use crate::theme::{Family, Role};
use crate::ui::kit::{
    ListHeader, RowAction, Status, choice_group, delete_control, detail_banners, detail_footer,
    detail_page, field, ghost_button, inline_confirm, label_block, list_row, list_row_with,
    primary_button, record_list, row_action, row_delete_confirm, section_bar, section_label,
    section_page, settings_search, state_chip, status_line, type_tag,
};

/// The most result rows a browser draws. A source with more says so and asks for a narrower query.
const RESULT_CAP: usize = 200;

// ── Shared furniture ────────────────────────────────────────────────

fn meta(text: impl Into<SharedString>, colour: gpui::Rgba) -> AnyElement {
    div()
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(colour)
        .child(text.into())
        .into_any_element()
}

/// A section's or a page's explanation: at most two sentences.
fn note(text: &str) -> AnyElement {
    div()
        .max_w(px(560.))
        .text_size(theme::font(Family::Chrome, Role::Meta))
        .text_color(theme::text_muted())
        .child(SharedString::from(text.to_string()))
        .into_any_element()
}

/// What the host last refused for `section` (`CatalogState::refused_section`), as the page's
/// banner. Drawn on the list and on its drill-in pages alike.
fn refusal(
    app: &AppState,
    prefix: &str,
    section: crate::state::settings::SettingsSection,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    crate::ui::settings::section_banner(app, &format!("{prefix}-error"), section, cx)
}

/// What a list's filter box says, folded for matching. Empty matches every row.
fn filter_text(input: &gpui::Entity<InputState>, cx: &gpui::App) -> String {
    input.read(cx).value().trim().to_lowercase()
}

fn matches(query: &str, fields: &[Option<&str>]) -> bool {
    query.is_empty()
        || fields
            .iter()
            .flatten()
            .any(|field| field.to_lowercase().contains(query))
}

/// A row's Delete, confirmed in place: the verb, or "Delete <what>? / Delete / Keep" while the
/// row named `key` asks.
fn row_delete(
    app: &AppState,
    key: String,
    what: &'static str,
    on_yes: impl Fn(&mut AppState, &mut Context<AppState>) + 'static,
    cx: &mut Context<AppState>,
) -> AnyElement {
    if app.workbench.settings.row_confirm.as_deref() == Some(key.as_str()) {
        return row_delete_confirm(
            &key,
            what,
            cx.listener(move |this, _, _, cx| {
                this.keep_row(cx);
                on_yes(this, cx)
            }),
            cx.listener(|this, _, _, cx| this.keep_row(cx)),
        );
    }
    row_action(
        ElementId::Name(key.clone().into()),
        RowAction::Delete,
        cx.listener(move |this, _, _, cx| this.ask_row_delete(key.clone(), cx)),
    )
    .tip("Remove")
    .into_any_element()
}

/// The "Discard unsaved changes?" question a drill-in page raises when Back finds changes.
fn discard_banner(
    app: &AppState,
    id: &str,
    on_discard: impl Fn(&mut AppState, &mut Context<AppState>) + 'static,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    app.workbench.settings.detail.confirm_back.then(|| {
        inline_confirm(
            id,
            "Discard unsaved changes?",
            "Discard",
            "Keep editing",
            false,
            cx.listener(move |this, _, _, cx| on_discard(this, cx)),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    })
}

/// A browsing page's footer: one way out, at the right.
fn close_footer(
    id: &str,
    label: &'static str,
    on_close: impl Fn(&mut AppState, &mut Context<AppState>) + 'static,
    cx: &mut Context<AppState>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .child(div().flex_1())
        .child(ghost_button(
            ElementId::Name(id.to_string().into()),
            None,
            label,
            cx.listener(move |this, _, _, cx| on_close(this, cx)),
        ))
        .into_any_element()
}

/// A query box and its Search button.
fn search_row(
    id: &str,
    input: &gpui::Entity<InputState>,
    on_search: impl Fn(&mut AppState, &mut Context<AppState>) + 'static,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            field(theme::border(), focused)
                .h(px(30.))
                .px_2()
                .flex_1()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
        )
        .child(ghost_button(
            ElementId::Name(id.to_string().into()),
            Some(IconName::Search),
            "Search",
            cx.listener(move |this, _, _, cx| on_search(this, cx)),
        ))
        .into_any_element()
}

fn origin_badge(origin: &SkillOriginInfo) -> AnyElement {
    match origin {
        SkillOriginInfo::Installed { .. } => type_tag("Installed"),
        SkillOriginInfo::Linked { .. } => type_tag("Linked"),
        SkillOriginInfo::Folder { .. } => type_tag("Folder"),
    }
}

/// The chips of a row the project inherits: "Inherited", and "Replaced" when the project has its
/// own with the same id.
fn inherited_chips(shadowed: bool) -> Vec<AnyElement> {
    let mut chips = vec![type_tag("Inherited")];
    if shadowed {
        chips.push(type_tag("Replaced"));
    }
    chips
}

/// One labelled single-line box.
fn line_field(
    label: &str,
    note: &str,
    input: &gpui::Entity<InputState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, note))
        .child(
            field(theme::border(), focused)
                .h(px(30.))
                .w_full()
                .max_w(px(crate::ui::kit::TEXT_FIELD_MAX))
                .px_2()
                .child(
                    Input::new(input)
                        .appearance(false)
                        .text_size(theme::font(Family::Chrome, Role::Body)),
                ),
        )
        .into_any_element()
}

/// One labelled multi-line box.
fn area_field(
    label: &str,
    note: &str,
    input: &gpui::Entity<TextareaState>,
    window: &Window,
    cx: &gpui::App,
) -> AnyElement {
    let focused = input.read(cx).focus_handle(cx).is_focused(window);
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(label, note))
        .child(
            field(theme::border(), focused).p_2().w_full().child(
                Textarea::new(input)
                    .appearance(false)
                    .bordered(false)
                    .w_full()
                    .text_size(theme::font(Family::Chrome, Role::Body)),
            ),
        )
        .into_any_element()
}

// ── Skills ──────────────────────────────────────────────────────────

/// The Skills section for one layer: `None` is the application's, `Some` a project's. While one
/// of its drill-in pages is open, that page alone.
pub fn skills_page(
    app: &AppState,
    scope: Option<ProjectId>,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    if let Some(page) = skills_detail(app, scope, prefix, window, cx) {
        return page;
    }
    let catalog = &app.workbench.settings.catalog;
    let layer = catalog.layer(scope).cloned().unwrap_or_default();
    let query = filter_text(&app.catalog_inputs.skill_filter, cx);
    let skill_matches = |skill: &SkillInfo| {
        matches(
            &query,
            &[
                Some(skill.id.as_str()),
                skill.name.as_deref(),
                skill.description.as_deref(),
            ],
        )
    };

    // The application page has one list of skills: its count is on the bar. A project page has
    // two groups (its own and the application's), each with a sub-heading and a count.
    let bar = section_bar(
        prefix,
        "Skills",
        scope.is_none().then_some(layer.skills.len()),
        None,
        None,
        Some(
            primary_button(
                ElementId::Name(format!("{prefix}-add").into()),
                Some(IconName::Plus),
                "Add skill",
                cx.listener(move |this, _, _, cx| this.open_skill_browse(scope, cx)),
            )
            .into_any_element(),
        ),
    );

    let mut body = vec![note(match scope {
        None => {
            "A skill is a folder with a SKILL.md that tells an agent when and how to use it. An \
             agent definition or a start picks the skills it carries."
        }
        Some(_) => {
            "Skills for agents in this project. A skill here replaces an application skill with \
             the same id."
        }
    })];
    body.extend(refusal(app, prefix, skills_section(scope), cx));

    // One filter box for the page: over the own list when that list is long, else over the
    // inherited one.
    let globals: &[SkillInfo] = match scope {
        Some(_) => &catalog.global.skills,
        None => &[],
    };
    let own_filters = layer.skills.len() > crate::ui::kit::RECORD_LIST_FILTER_ABOVE;
    let filter_box = |window: &Window, cx: &mut Context<AppState>| {
        Some(settings_search(
            &app.catalog_inputs.skill_filter,
            window,
            cx,
        ))
    };

    let rows: Vec<AnyElement> = layer
        .skills
        .iter()
        .filter(|skill| skill_matches(skill))
        .map(|skill| skill_row(app, prefix, scope, skill, cx))
        .collect();
    body.push(record_list(
        &format!("{prefix}-list"),
        match scope {
            None => ListHeader::untitled(
                layer.skills.len(),
                own_filters.then(|| filter_box(window, cx)).flatten(),
            ),
            Some(_) => ListHeader {
                title: "Project skills".into(),
                count: layer.skills.len(),
                filter: own_filters.then(|| filter_box(window, cx)).flatten(),
                add: None,
            },
        },
        rows,
        meta("No skills.", theme::text_faint()),
    ));

    if !layer.skill_folders.is_empty() {
        let rows = layer
            .skill_folders
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let drop = path.clone();
                let delete = row_delete(
                    app,
                    format!("{prefix}-folder-{i}-remove"),
                    "this folder",
                    move |this, cx| this.remove_skill_folder(scope, drop.clone(), cx),
                    cx,
                );
                list_row(
                    ElementId::Name(format!("{prefix}-folder-{i}").into()),
                    path,
                    "",
                    Vec::new(),
                    vec![delete],
                )
            })
            .collect();
        body.push(record_list(
            &format!("{prefix}-folders"),
            ListHeader {
                title: "Scanned folders".into(),
                count: layer.skill_folders.len(),
                filter: None,
                add: None,
            },
            rows,
            meta("No folders.", theme::text_faint()),
        ));
    }

    match scope {
        None => body.push(sources_block(app, &layer.sources, prefix, cx)),
        Some(_) => {
            let rows = globals
                .iter()
                .filter(|skill| skill_matches(skill))
                .map(|skill| {
                    let shadowed = layer.skills.iter().any(|it| it.id == skill.id);
                    let mut chips = vec![origin_badge(&skill.origin)];
                    chips.extend(inherited_chips(shadowed));
                    list_row(
                        ElementId::Name(format!("{prefix}-inherited-{}", skill.id).into()),
                        &skill.id,
                        &skill_detail(skill),
                        chips,
                        Vec::new(),
                    )
                })
                .collect();
            body.push(record_list(
                &format!("{prefix}-inherited"),
                ListHeader {
                    title: "From the application".into(),
                    count: globals.len(),
                    filter: (!own_filters).then(|| filter_box(window, cx)).flatten(),
                    add: None,
                },
                rows,
                meta("The application has no skills.", theme::text_faint()),
            ));
        }
    }

    section_page(prefix, bar, body)
}

/// A skill's second line: its description, else its name, else where it came from.
fn skill_detail(skill: &SkillInfo) -> String {
    skill
        .description
        .clone()
        .filter(|it| !it.is_empty())
        .or_else(|| {
            skill
                .name
                .clone()
                .filter(|name| !name.is_empty() && *name != skill.id)
        })
        .or_else(|| match &skill.origin {
            SkillOriginInfo::Installed { url } => url.clone(),
            SkillOriginInfo::Linked { path } | SkillOriginInfo::Folder { path } => {
                Some(path.clone())
            }
        })
        .unwrap_or_default()
}

fn skill_row(
    app: &AppState,
    prefix: &'static str,
    scope: Option<ProjectId>,
    skill: &SkillInfo,
    cx: &mut Context<AppState>,
) -> AnyElement {
    // A skill found by scanning a folder leaves with the folder, which is its own row.
    let removable = !matches!(skill.origin, SkillOriginInfo::Folder { .. });
    let actions = match removable {
        true => {
            let id = skill.id.clone();
            vec![row_delete(
                app,
                format!("{prefix}-skill-{}-remove", skill.id),
                "this skill",
                move |this, cx| this.remove_skill(scope, id.clone(), cx),
                cx,
            )]
        }
        false => Vec::new(),
    };
    list_row(
        ElementId::Name(format!("{prefix}-skill-{}", skill.id).into()),
        &skill.id,
        &skill_detail(skill),
        vec![origin_badge(&skill.origin)],
        actions,
    )
}

/// The places skills are searched for: label and address, and the way to add or drop one.
fn sources_block(
    app: &AppState,
    sources: &[SkillSourceInfo],
    prefix: &'static str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let rows = sources
        .iter()
        .map(|source| {
            let drop = source.id.clone();
            let delete = row_delete(
                app,
                format!("{prefix}-source-{}-remove", source.id),
                "this source",
                move |this, cx| this.remove_skill_source(drop.clone(), cx),
                cx,
            );
            list_row(
                ElementId::Name(format!("{prefix}-source-{}", source.id).into()),
                source.label.as_deref().unwrap_or(&source.id),
                &source_address(source),
                Vec::new(),
                vec![delete],
            )
        })
        .collect();
    record_list(
        &format!("{prefix}-sources"),
        ListHeader {
            title: "Sources".into(),
            count: sources.len(),
            filter: None,
            add: Some(
                ghost_button(
                    ElementId::Name(format!("{prefix}-add-source").into()),
                    Some(IconName::Plus),
                    "Add source",
                    cx.listener(|this, _, window, cx| this.open_add_source(window, cx)),
                )
                .into_any_element(),
            ),
        },
        rows,
        meta("No sources.", theme::text_faint()),
    )
}

/// `https://\u{2026}/repo \u{b7} path` — where a source is, on one line.
fn source_address(source: &SkillSourceInfo) -> String {
    match &source.kind {
        SkillSourceKindInfo::Git { url, subpath, .. } => match subpath.as_deref() {
            Some(path) if !path.is_empty() => format!("{url} \u{b7} {path}"),
            _ => url.clone(),
        },
        SkillSourceKindInfo::Index { url } => url.clone(),
    }
}

/// The Skills section's open drill-in page for this layer, if one is.
fn skills_detail(
    app: &AppState,
    scope: Option<ProjectId>,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let catalog = &app.workbench.settings.catalog;
    if scope.is_none() && catalog.add_source {
        return Some(add_source_page(app, prefix, window, cx));
    }
    let browse = catalog.browse.as_ref().filter(|it| it.scope == scope)?;
    Some(match browse.listing {
        true => browse_page(app, browse, prefix, window, cx),
        false => add_skill_page(app, scope, prefix, cx),
    })
}

/// "Add skill": the three ways in — one folder, a folder to scan, or a repository.
fn add_skill_page(
    app: &AppState,
    scope: Option<ProjectId>,
    prefix: &'static str,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let choice = |key: &str,
                  title: &str,
                  detail: &str,
                  label: &'static str,
                  icon: IconName,
                  button: crate::ui::kit::OnClick| {
        list_row(
            ElementId::Name(format!("{prefix}-add-{key}-row").into()),
            title,
            detail,
            Vec::new(),
            vec![
                ghost_button(
                    ElementId::Name(format!("{prefix}-add-{key}").into()),
                    Some(icon),
                    label,
                    move |event, window, cx| button(event, window, cx),
                )
                .into_any_element(),
            ],
        )
    };
    let rows = vec![
        choice(
            "folder",
            "Skill folder",
            "One folder with a SKILL.md.",
            "Choose\u{2026}",
            IconName::Folder,
            Box::new(cx.listener(move |this, _, window, cx| {
                this.browse_skill_folder(scope, false, window, cx)
            })),
        ),
        choice(
            "directory",
            "Skills directory",
            "A folder of skill folders. Kubiq scans it.",
            "Choose\u{2026}",
            IconName::Folder,
            Box::new(cx.listener(move |this, _, window, cx| {
                this.browse_skill_folder(scope, true, window, cx)
            })),
        ),
        choice(
            "repository",
            "Repository",
            "Install a skill from a configured source.",
            "Browse\u{2026}",
            IconName::Search,
            Box::new(cx.listener(|this, _, window, cx| this.browse_skill_repositories(window, cx))),
        ),
    ];
    let id = format!("{prefix}-add-skill");
    detail_page(
        &id,
        &["Skills", "Add skill"],
        move |_, _, cx| view.update(cx, |this, cx| this.back_skill_browse(cx)),
        refusal(app, prefix, skills_section(scope), cx),
        vec![
            note("A folder is read where it is. An installed skill is copied into this layer."),
            div().flex().flex_col().children(rows).into_any_element(),
        ],
        close_footer(
            &format!("{id}-cancel"),
            "Cancel",
            |this, cx| this.close_skill_browse(cx),
            cx,
        ),
    )
}

/// The repository browser: search the sources, install a result into the layer that asked.
fn browse_page(
    app: &AppState,
    browse: &SkillBrowse,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let catalog = &app.workbench.settings.catalog;
    let view = cx.entity();
    let installed: Vec<String> = catalog
        .layer(browse.scope)
        .map(|layer| layer.skills.iter().map(|it| it.id.clone()).collect())
        .unwrap_or_default();

    let mut sources: Vec<(String, Option<String>)> = vec![("All".to_string(), None)];
    sources.extend(catalog.global.sources.iter().map(|source| {
        (
            source.label.clone().unwrap_or_else(|| source.id.clone()),
            Some(source.id.clone()),
        )
    }));
    let selected = sources
        .iter()
        .position(|(_, id)| *id == browse.source)
        .unwrap_or(0);
    let options: Vec<(&str, Option<&str>)> = sources
        .iter()
        .map(|(label, _)| (label.as_str(), None))
        .collect();
    let ids: Vec<Option<String>> = sources.iter().map(|(_, id)| id.clone()).collect();
    let pick = view.clone();
    let id = format!("{prefix}-browse");

    let mut body = vec![
        note(
            "Skills the configured repositories offer. Installing copies one into the layer, so \
             it keeps working when the repository is gone.",
        ),
        search_row(
            &format!("{id}-search"),
            &app.catalog_inputs.skill_search,
            |this, cx| this.search_skills(cx),
            window,
            cx,
        ),
        choice_group(
            ElementId::Name(format!("{id}-source").into()),
            &options,
            selected,
            true,
            move |ix, _, cx| {
                let source = ids.get(ix).cloned().flatten();
                pick.update(cx, |this, cx| this.pick_skill_source(source, cx));
            },
        )
        .into_any_element(),
    ];
    body.extend(
        browse
            .problems
            .iter()
            .map(|problem| status_line(Status::Warning, problem)),
    );
    if browse.loading {
        body.push(status_line(Status::Pending, "Searching\u{2026}"));
    } else if browse.results.is_empty() {
        body.push(meta("No skills found.", theme::text_faint()));
    }
    if !browse.results.is_empty() {
        body.push(
            div()
                .flex()
                .flex_col()
                .children(
                    browse
                        .results
                        .iter()
                        .take(RESULT_CAP)
                        .enumerate()
                        .map(|(i, result)| result_row(&id, i, result, browse, &installed, cx)),
                )
                .into_any_element(),
        );
    }
    if browse.results.len() > RESULT_CAP {
        body.push(meta(
            format!(
                "{} more. Narrow the search to see them.",
                browse.results.len() - RESULT_CAP
            ),
            theme::text_faint(),
        ));
    }

    detail_page(
        &id,
        &["Skills", "Add skill", "Repositories"],
        move |_, _, cx| view.update(cx, |this, cx| this.back_skill_browse(cx)),
        refusal(app, prefix, skills_section(browse.scope), cx),
        body,
        close_footer(
            &format!("{id}-done"),
            "Done",
            |this, cx| this.close_skill_browse(cx),
            cx,
        ),
    )
}

fn result_row(
    id: &str,
    index: usize,
    result: &RemoteSkillInfo,
    browse: &SkillBrowse,
    installed: &[String],
    cx: &mut Context<AppState>,
) -> AnyElement {
    let key = SkillBrowse::key(result);
    let busy = browse.installing.as_deref() == Some(key.as_str());
    let install = result.clone();
    let action = if installed.contains(&result.id) {
        state_chip("Installed", theme::success(), 1.0).into_any_element()
    } else if busy {
        status_line(Status::Pending, "Installing\u{2026}")
    } else {
        ghost_button(
            ElementId::Name(format!("{id}-install-{index}").into()),
            Some(IconName::Plus),
            "Install",
            cx.listener(move |this, _, _, cx| this.install_skill(install.clone(), cx)),
        )
        .into_any_element()
    };
    list_row(
        ElementId::Name(format!("{id}-result-{index}").into()),
        &result.id,
        result.description.as_deref().unwrap_or_default(),
        vec![type_tag(&result.source)],
        vec![action],
    )
}

/// "Add source": a repository address and, optionally, the path inside it to scan.
fn add_source_page(
    app: &AppState,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let view = cx.entity();
    let ready = !app
        .catalog_inputs
        .source_url
        .read(cx)
        .value()
        .trim()
        .is_empty();
    let id = format!("{prefix}-source");
    let discard = discard_banner(
        app,
        &format!("{id}-discard"),
        |this, cx| this.close_add_source(cx),
        cx,
    );
    // The sources are the application's.
    let banner = detail_banners([discard, refusal(app, prefix, skills_section(None), cx)]);
    let footer = detail_footer(
        &id,
        ready,
        "Enter the source URL first.",
        None,
        cx.listener(|this, _, _, cx| this.close_add_source(cx)),
        cx.listener(|this, _, _, cx| this.save_add_source(cx)),
    );
    detail_page(
        &id,
        &["Skills", "Add source"],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.add_source_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_add_source(cx);
                }
            })
        },
        banner,
        vec![
            note(
                "A git repository Kubiq scans for SKILL.md files. The host fetches it when a \
                 search or an install asks.",
            ),
            line_field(
                "Repository",
                "The clone address.",
                &app.catalog_inputs.source_url,
                window,
                cx,
            ),
            line_field(
                "Path",
                "Only look under this folder of the repository. Empty scans all of it.",
                &app.catalog_inputs.source_subpath,
                window,
                cx,
            ),
        ],
        footer,
    )
}

// ── MCP servers ─────────────────────────────────────────────────────

/// The MCP servers section for one layer: `None` is the application's, `Some` a project's. While
/// one of its drill-in pages is open, that page alone.
pub fn mcp_page(
    app: &AppState,
    scope: Option<ProjectId>,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let catalog = &app.workbench.settings.catalog;
    if catalog
        .registry
        .as_ref()
        .is_some_and(|it| it.scope == scope)
    {
        return registry_page(app, prefix, window, cx);
    }
    if catalog.form.as_ref().is_some_and(|it| it.scope == scope) {
        return mcp_form_page(app, prefix, window, cx);
    }
    let layer = catalog.layer(scope).cloned().unwrap_or_default();
    let query = filter_text(&app.catalog_inputs.mcp_filter, cx);
    let mcp_matches =
        |mcp: &CatalogMcp| matches(&query, &[Some(mcp.id.as_str()), mcp.description.as_deref()]);

    // One list on the application page (its count on the bar), two groups on a project page.
    let bar = section_bar(
        prefix,
        "MCP servers",
        scope.is_none().then_some(layer.mcps.len()),
        None,
        None,
        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(ghost_button(
                    ElementId::Name(format!("{prefix}-registry").into()),
                    Some(IconName::Search),
                    "Search registry\u{2026}",
                    cx.listener(move |this, _, window, cx| {
                        this.open_mcp_registry(scope, window, cx)
                    }),
                ))
                .child(primary_button(
                    ElementId::Name(format!("{prefix}-add").into()),
                    Some(IconName::Plus),
                    "Add MCP server",
                    cx.listener(move |this, _, window, cx| {
                        this.open_mcp_form(scope, None, window, cx)
                    }),
                ))
                .into_any_element(),
        ),
    );

    let mut body = vec![note(match scope {
        None => {
            "Servers an agent can use beside Kubiq\u{2019}s own: a command the harness starts, \
             or a URL. An agent definition or a start picks the servers it carries."
        }
        Some(_) => {
            "MCP servers for agents in this project. A server here replaces an application \
             server with the same id."
        }
    })];
    body.extend(refusal(app, prefix, mcp_section(scope), cx));

    let globals: &[CatalogMcp] = match scope {
        Some(_) => &catalog.global.mcps,
        None => &[],
    };
    let own_filters = layer.mcps.len() > crate::ui::kit::RECORD_LIST_FILTER_ABOVE;
    let filter_box = |window: &Window, cx: &mut Context<AppState>| {
        Some(settings_search(&app.catalog_inputs.mcp_filter, window, cx))
    };

    let rows: Vec<AnyElement> = layer
        .mcps
        .iter()
        .filter(|mcp| mcp_matches(mcp))
        .map(|mcp| mcp_row(app, prefix, scope, mcp, window, cx))
        .collect();
    body.push(record_list(
        &format!("{prefix}-list"),
        match scope {
            None => ListHeader::untitled(
                layer.mcps.len(),
                own_filters.then(|| filter_box(window, cx)).flatten(),
            ),
            Some(_) => ListHeader {
                title: "Project servers".into(),
                count: layer.mcps.len(),
                filter: own_filters.then(|| filter_box(window, cx)).flatten(),
                add: None,
            },
        },
        rows,
        meta("No MCP servers.", theme::text_faint()),
    ));

    if scope.is_some() {
        let rows = globals
            .iter()
            .filter(|mcp| mcp_matches(mcp))
            .map(|mcp| {
                let shadowed = layer.mcps.iter().any(|it| it.id == mcp.id);
                let mut chips = vec![type_tag(kind_label(mcp.kind))];
                chips.extend(inherited_chips(shadowed));
                list_row(
                    ElementId::Name(format!("{prefix}-inherited-{}", mcp.id).into()),
                    &mcp.id,
                    &mcp_summary(mcp),
                    chips,
                    Vec::new(),
                )
            })
            .collect();
        body.push(record_list(
            &format!("{prefix}-inherited"),
            ListHeader {
                title: "From the application".into(),
                count: globals.len(),
                filter: (!own_filters).then(|| filter_box(window, cx)).flatten(),
                add: None,
            },
            rows,
            meta("The application has no MCP servers.", theme::text_faint()),
        ));
    }

    section_page(prefix, bar, body)
}

fn mcp_row(
    app: &AppState,
    prefix: &'static str,
    scope: Option<ProjectId>,
    mcp: &CatalogMcp,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let settings = &app.workbench.settings;
    let auth = settings
        .mcp_auth
        .get(&(scope, mcp.id.clone()))
        .filter(|_| mcp.kind != McpKind::Stdio);
    let busy = settings.mcp_signin.is_some();
    let remote = mcp.kind != McpKind::Stdio;
    // One quick verb per row: Sign in (again, when the sign-in expired) or Sign out.
    let signed = matches!(auth, Some(McpAuthStatus::SignedIn));
    let expired = matches!(auth, Some(McpAuthStatus::Expired));
    let row_id = |what: &str| ElementId::Name(format!("{prefix}-mcp-{}-{what}", mcp.id).into());

    let mut chips = vec![type_tag(kind_label(mcp.kind))];
    // A failure is said once, in the line under the row, so it has no chip.
    if let Some((label, colour)) = auth.and_then(auth_chip) {
        chips.push(state_chip(label, colour, 1.0).into_any_element());
    }

    let mut actions = Vec::new();
    if remote && !signed {
        let id = mcp.id.clone();
        actions.push(
            row_action(
                row_id("sign-in"),
                RowAction::SignIn,
                cx.listener(move |this, _, _, cx| this.start_mcp_sign_in(scope, id.clone(), cx)),
            )
            .tip(if expired { "Sign in again" } else { "Sign in" })
            .enabled(!busy)
            .into_any_element(),
        );
    }
    if remote && signed {
        let out = mcp.id.clone();
        actions.push(
            row_action(
                row_id("sign-out"),
                RowAction::Disconnect,
                cx.listener(move |this, _, _, cx| this.mcp_sign_out(scope, out.clone(), cx)),
            )
            .tip("Sign out")
            .into_any_element(),
        );
    }
    let edit = mcp.clone();
    actions.push(
        row_action(
            row_id("edit"),
            RowAction::Edit,
            cx.listener(move |this, _, window, cx| {
                this.open_mcp_form(scope, Some(edit.clone()), window, cx)
            }),
        )
        .tip("Edit")
        .into_any_element(),
    );

    let sub = sign_in_line(app, scope, mcp, window, cx).or_else(|| match auth {
        Some(McpAuthStatus::Failed(reason)) => Some(status_line(
            Status::Error,
            &format!("Sign-in failed: {reason}"),
        )),
        _ => None,
    });
    list_row_with(
        row_id("row"),
        &mcp.id,
        &mcp_summary(mcp),
        chips,
        actions,
        sub,
    )
}

/// The chip of a sign-in state, colour and wording together. A failure has none: the line
/// under the row says it.
fn auth_chip(state: &McpAuthStatus) -> Option<(&'static str, gpui::Rgba)> {
    match state {
        McpAuthStatus::SignedIn => Some(("Signed in", theme::success())),
        McpAuthStatus::Expired => Some(("Sign-in expired", theme::warning())),
        McpAuthStatus::Missing => Some(("Not signed in", theme::text_faint())),
        McpAuthStatus::Failed(_) => None,
    }
}

/// The running sign-in of this server, under its row: a status line with the stage, the link in
/// case the browser did not open, the paste field for a host on another machine, and Cancel.
/// After a failure it says why and offers Close.
fn sign_in_line(
    app: &AppState,
    scope: Option<ProjectId>,
    mcp: &CatalogMcp,
    window: &Window,
    cx: &mut Context<AppState>,
) -> Option<AnyElement> {
    let signin = app
        .workbench
        .settings
        .mcp_signin
        .as_ref()
        .filter(|signin| signin.scope == scope && signin.server == mcp.id)?;
    // The browser step is over once the code is being traded, so the link and the paste field
    // go with it.
    let waiting = signin.error.is_none()
        && signin.url.is_some()
        && signin.stage != McpSignInStage::Exchanging;
    let (kind, text) = match (&signin.error, waiting) {
        (Some(error), _) => (
            Status::Error,
            format!(
                "Sign-in failed: {}",
                crate::ui::kit::plain_error(error).trim_end_matches('.')
            ),
        ),
        (None, true) => (
            Status::Pending,
            "Finish the sign-in in your browser. The link is here in case the browser did not \
             open."
                .to_string(),
        ),
        (None, false) => (Status::Pending, stage_label(&signin.stage).to_string()),
    };
    let mut lines = vec![status_line(kind, &text)];
    if let Some(url) = signin.url.as_ref().filter(|_| waiting) {
        lines.push(crate::ui::settings::login_link_row(0, url.clone(), cx));
        lines.push(crate::ui::settings::redirect_paste(
            app,
            "app-mcp-signin-redirect",
            window,
            cx,
            AppState::submit_mcp_redirect,
        ));
    }
    lines.push(
        div()
            .flex()
            .child(ghost_button(
                ElementId::Name(format!("mcp-signin-{}-close", mcp.id).into()),
                None,
                if signin.error.is_some() {
                    "Close"
                } else {
                    "Cancel"
                },
                cx.listener(|this, _, window, cx| this.close_mcp_sign_in(window, cx)),
            ))
            .into_any_element(),
    );
    Some(
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(lines)
            .into_any_element(),
    )
}

/// What a sign-in stage says, for the stages that have no browser link yet.
fn stage_label(stage: &McpSignInStage) -> &'static str {
    match stage {
        McpSignInStage::Opening => "Starting the sign-in\u{2026}",
        McpSignInStage::Discovering => "Reading the server\u{2019}s sign-in metadata\u{2026}",
        McpSignInStage::Registering => "Registering\u{2026}",
        McpSignInStage::Exchanging => "Finishing sign-in\u{2026}",
    }
}

/// The MCP form as a drill-in page: Local or Remote, the fields of that kind, and a paste box
/// that fills them. Delete, for a saved server, sits in the footer.
fn mcp_form_page(
    app: &AppState,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let Some(form) = app.workbench.settings.catalog.form.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let inputs = &app.catalog_inputs;
    let ready = app.mcp_form_record(cx).as_ref().is_some_and(mcp_ready) && !form.saving;
    let scope = form.scope;
    let id = format!("{prefix}-form");

    let (kinds, transports) = (view.clone(), view.clone());
    let kind = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(label_block(
            "Kind",
            "Local starts a command on the host\u{2019}s machine. Remote connects to a URL.",
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(choice_group(
                    ElementId::Name(format!("{id}-kind").into()),
                    &[("Local", None), ("Remote", None)],
                    usize::from(form.remote),
                    true,
                    move |ix, _, cx| {
                        let kind = if ix == 0 {
                            McpKind::Stdio
                        } else {
                            McpKind::Http
                        };
                        kinds.update(cx, |this, cx| this.pick_mcp_kind(kind, cx));
                    },
                ))
                .children(form.remote.then(|| {
                    choice_group(
                        ElementId::Name(format!("{id}-transport").into()),
                        &[
                            ("HTTP", Some("Streamable HTTP.")),
                            ("SSE", Some("Server-sent events.")),
                        ],
                        usize::from(form.kind() == McpKind::Sse),
                        true,
                        move |ix, _, cx| {
                            let kind = if ix == 0 { McpKind::Http } else { McpKind::Sse };
                            transports.update(cx, |this, cx| this.pick_mcp_kind(kind, cx));
                        },
                    )
                })),
        )
        .into_any_element();

    // Finding or pasting a server only helps to add one: an edit already has its server.
    let mut body: Vec<AnyElement> = Vec::new();
    if form.previous_id.is_none() {
        body.push(
            div()
                .flex()
                .child(ghost_button(
                    ElementId::Name(format!("{id}-registry").into()),
                    Some(IconName::Search),
                    "Search registry\u{2026}",
                    cx.listener(move |this, _, window, cx| {
                        this.open_mcp_registry(scope, window, cx)
                    }),
                ))
                .into_any_element(),
        );
        body.push(paste_block(app, &form, &id, window, cx));
    }
    body.extend([
        line_field(
            "Id",
            "What a definition or a start picks it by. Letters, digits, dots, dashes and \
             underscores.",
            &inputs.mcp_id,
            window,
            cx,
        ),
        kind,
    ]);
    match form.remote {
        false => {
            body.push(line_field(
                "Command",
                "The program to start: a bare name or a path.",
                &inputs.mcp_command,
                window,
                cx,
            ));
            body.push(area_field(
                "Arguments",
                "One per line.",
                &inputs.mcp_args,
                window,
                cx,
            ));
            body.push(area_field(
                "Environment",
                "One KEY=VALUE per line.",
                &inputs.mcp_env,
                window,
                cx,
            ));
        }
        true => {
            body.push(line_field(
                "URL",
                "The server\u{2019}s endpoint.",
                &inputs.mcp_url,
                window,
                cx,
            ));
            body.push(area_field(
                "Headers",
                "One Name: value per line. A token goes here.",
                &inputs.mcp_headers,
                window,
                cx,
            ));
        }
    }
    body.push(line_field(
        "Description",
        "Optional. What the server is for, shown beside it in the pickers.",
        &inputs.mcp_description,
        window,
        cx,
    ));
    if !form.hints.is_empty() {
        body.push(hints_block(&form));
    }
    if form.saving {
        body.push(status_line(Status::Pending, "Saving\u{2026}"));
    }
    if let Some(error) = form.error.as_deref() {
        body.push(status_line(Status::Error, error));
    }

    let banner = discard_banner(
        app,
        &format!("{id}-discard"),
        |this, cx| this.close_mcp_form(cx),
        cx,
    );
    let delete = form.previous_id.clone().map(|previous| {
        delete_control(
            &id,
            "this server",
            app.workbench.settings.detail.confirm_delete,
            cx.listener(|this, _, _, cx| this.detail_ask_delete(cx)),
            cx.listener(move |this, _, _, cx| {
                this.remove_catalog_mcp(scope, previous.clone(), cx);
                this.close_mcp_form(cx);
            }),
            cx.listener(|this, _, _, cx| this.detail_keep(cx)),
        )
    });
    let footer = detail_footer(
        &id,
        ready,
        "Fill in the required fields first.",
        delete,
        cx.listener(|this, _, _, cx| this.close_mcp_form(cx)),
        cx.listener(|this, _, _, cx| this.save_mcp_form(cx)),
    );
    let crumb = form
        .previous_id
        .clone()
        .unwrap_or_else(|| "Add MCP server".to_string());
    detail_page(
        &id,
        &["MCP servers", &crumb],
        move |_, _, cx| {
            view.update(cx, |this, cx| {
                let values = this.mcp_form_values(cx);
                if this.detail_may_leave(values, cx) {
                    this.close_mcp_form(cx);
                }
            })
        },
        banner,
        body,
        footer,
    )
}

/// The paste box, its button, and the choice a paste of several servers leaves.
fn paste_block(
    app: &AppState,
    form: &crate::state::catalog::McpForm,
    id: &str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let mut block = div().flex().flex_col().gap_2().child(area_field(
        "Paste a configuration",
        "JSON with mcpServers, servers or context_servers, or a Codex TOML table, from another \
         harness. It fills the form below.",
        &app.catalog_inputs.mcp_paste,
        window,
        cx,
    ));
    block = block.child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(ghost_button(
                ElementId::Name(format!("{id}-fill").into()),
                None,
                "Fill from paste",
                cx.listener(|this, _, _, cx| this.parse_mcp_paste(cx)),
            ))
            .children(
                form.parsing
                    .then(|| status_line(Status::Pending, "Reading\u{2026}")),
            ),
    );
    if !form.picks.is_empty() {
        block = block
            .child(meta(
                format!(
                    "{} servers found. Pick one to fill the form.",
                    form.picks.len()
                ),
                theme::text_muted(),
            ))
            .children(form.picks.iter().enumerate().map(|(i, pick)| {
                list_row(
                    ElementId::Name(format!("{id}-pick-{i}-row").into()),
                    &pick.id,
                    &mcp_summary(pick),
                    vec![type_tag(kind_label(pick.kind))],
                    vec![
                        ghost_button(
                            ElementId::Name(format!("{id}-pick-{i}").into()),
                            None,
                            "Use",
                            cx.listener(move |this, _, _, cx| this.use_mcp_pick(i, cx)),
                        )
                        .into_any_element(),
                    ],
                )
            }))
            .child(div().child(ghost_button(
                ElementId::Name(format!("{id}-pick-all").into()),
                Some(IconName::Plus),
                format!("Add all {}", form.picks.len()),
                cx.listener(|this, _, _, cx| this.add_all_mcp_picks(cx)),
            )));
    }
    block.into_any_element()
}

/// What a registry pick still needs a value for: the variables and headers it left empty.
fn hints_block(form: &crate::state::catalog::McpForm) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_label("Needs a value"))
        .children(form.hints.iter().map(|hint| {
            let place = match hint.kind {
                McpParamKind::Env => "environment",
                McpParamKind::Header => "header",
                McpParamKind::Arg => "argument",
            };
            let mut line = format!("{} ({place}", hint.name);
            if hint.required {
                line.push_str(", required");
            }
            if hint.secret {
                line.push_str(", secret");
            }
            line.push(')');
            if let Some(description) = hint.description.as_deref().filter(|it| !it.is_empty()) {
                line.push_str(": ");
                line.push_str(description);
            }
            meta(
                line,
                if hint.required {
                    theme::warning()
                } else {
                    theme::text_muted()
                },
            )
        }))
        .into_any_element()
}

/// The MCP registry search as a drill-in page: a query, the servers it finds, and the ways to run
/// each. A pick fills the form, which opens if it was not already.
fn registry_page(
    app: &AppState,
    prefix: &'static str,
    window: &Window,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let catalog = &app.workbench.settings.catalog;
    let Some(registry) = catalog.registry.clone() else {
        return div().into_any_element();
    };
    let view = cx.entity();
    let id = format!("{prefix}-registry");

    let mut body = vec![
        note(
            "Servers the public MCP registry lists. Pick a way to run one and it fills the form. \
             Nothing is added until you save.",
        ),
        search_row(
            &format!("{id}-search"),
            &app.catalog_inputs.registry_search,
            |this, cx| this.search_mcp_registry(cx),
            window,
            cx,
        ),
    ];
    if let Some(error) = registry.error.as_deref() {
        body.push(status_line(Status::Error, error));
    }
    if registry.results.is_empty() && !registry.loading && registry.error.is_none() {
        body.push(meta("No servers found.", theme::text_faint()));
    }
    if !registry.results.is_empty() {
        body.push(
            div()
                .flex()
                .flex_col()
                .children(
                    registry
                        .results
                        .iter()
                        .enumerate()
                        .map(|(i, server)| registry_row(&id, i, server, cx)),
                )
                .into_any_element(),
        );
    }
    if registry.loading {
        body.push(status_line(Status::Pending, "Searching\u{2026}"));
    } else if registry.next_cursor.is_some() {
        body.push(
            div()
                .child(ghost_button(
                    ElementId::Name(format!("{id}-more").into()),
                    None,
                    "Load more",
                    cx.listener(|this, _, _, cx| this.more_mcp_registry(cx)),
                ))
                .into_any_element(),
        );
    }

    // Raised from the form, the page sits one step under it.
    let form_crumb = catalog
        .form
        .as_ref()
        .filter(|form| form.scope == registry.scope)
        .map(|form| {
            form.previous_id
                .clone()
                .unwrap_or_else(|| "Add MCP server".to_string())
        });
    let mut crumbs = vec!["MCP servers"];
    if let Some(crumb) = form_crumb.as_deref() {
        crumbs.push(crumb);
    }
    crumbs.push("Search registry");
    detail_page(
        &id,
        &crumbs,
        move |_, _, cx| view.update(cx, |this, cx| this.close_mcp_registry(cx)),
        refusal(app, prefix, mcp_section(registry.scope), cx),
        body,
        close_footer(
            &format!("{id}-close"),
            "Close",
            |this, cx| this.close_mcp_registry(cx),
            cx,
        ),
    )
}

fn registry_row(
    id: &str,
    index: usize,
    server: &RegistryMcpInfo,
    cx: &mut Context<AppState>,
) -> AnyElement {
    let title = server.title.clone().unwrap_or_else(|| server.name.clone());
    let options: Vec<AnyElement> = server
        .options
        .iter()
        .enumerate()
        .map(|(o, option)| {
            ghost_button(
                ElementId::Name(format!("{id}-{index}-option-{o}").into()),
                Some(IconName::Plus),
                option.label.clone(),
                cx.listener(move |this, _, window, cx| {
                    this.pick_registry_option(index, o, window, cx)
                }),
            )
            .into_any_element()
        })
        .collect();
    let sub = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(options)
        .children(
            server
                .options
                .is_empty()
                .then(|| meta("No way to run it is listed.", theme::text_faint())),
        )
        .into_any_element();
    list_row_with(
        ElementId::Name(format!("{id}-{index}").into()),
        &title,
        server.description.as_deref().unwrap_or_default(),
        server
            .version
            .iter()
            .map(|version| type_tag(version))
            .collect(),
        Vec::new(),
        Some(sub),
    )
}
